//! Auto save for Windows: checkpoints on a timer and restoring drafts. The
//! drafts themselves are shared with the GTK frontend (`drafts`).
use super::*;
pub(crate) use crate::drafts::*;
use files::Result;
use std::path::Path;

pub const TIMER: usize = 5;
const INTERVAL: u32 = 3000;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl App {
    pub unsafe fn schedule_draft(&self) {
        if self.autosave.enabled.get() && !self.autosave.pending.replace(true) {
            SetTimer(self.hwnd, TIMER, INTERVAL, None);
        }
    }
    pub unsafe fn reset_draft(&self, path: Option<&Path>) {
        KillTimer(self.hwnd, TIMER);
        self.autosave.stamp.set(stamp(path));
        self.autosave.recovered.take();
        if let Err(err) = self.autosave.clear() {
            self.message(
                &format!("The previous recovery file could not be removed.\n\n{err}"),
                MB_ICONWARNING,
            );
        }
    }
    pub unsafe fn toggle_autosave(&self) {
        let on = !self.autosave.enabled.get();
        if let Err(err) = self.autosave.set_enabled(on) {
            self.message(
                &format!("Could not change Auto save.\n\n{err}"),
                MB_ICONWARNING,
            );
        } else if on && self.dirty() {
            self.schedule_draft()
        } else if !on {
            KillTimer(self.hwnd, TIMER);
        }
        self.update();
    }
    unsafe fn snapshot(&self) -> Result<Snapshot> {
        let path = self
            .path
            .borrow()
            .as_deref()
            .map(std::path::absolute)
            .transpose()
            .map_err(error)?;
        let ext = path.as_deref().map(extension).unwrap_or_default();
        // A notebook is kept whole, with its sections and pages.
        if self.in_notebook() {
            return Ok(Snapshot {
                path: path.or_else(|| self.autosave.recovered.borrow().clone()),
                stamp: self.autosave.stamp.get(),
                selection: (0, 0),
                data: Content::Plain(String::new()),
                source: None,
                notebook: Some(self.capture_sections()?),
                password: self.password.borrow().clone(),
            });
        }
        let e = self.edit.get();
        let mut selection = edit::Range::default();
        e.msg(WM_USER + 52, 0, mut_ptr(&mut selection));
        // RTF keeps typing styles and Windows objects. Use an Office package
        // for documents with native layout outside the Rich Edit control.
        let office = {
            let objects = self.objects.borrow();
            matches!(ext.as_str(), "docx" | "odt")
                || self.in_notebook()
                || objects.margins.is_some()
                || objects.columns.is_some()
                || !objects.entries.is_empty()
                || objects.paper.is_some()
        };
        let data = if office {
            self.capture(if ext == "docx" { "docx" } else { "odt" })?
        } else {
            e.export(false)?
        };
        Ok(Snapshot {
            path: path.or_else(|| self.autosave.recovered.borrow().clone()),
            stamp: self.autosave.stamp.get(),
            selection: (selection.start, selection.end),
            data,
            source: self.source.borrow().clone(),
            notebook: None,
            password: self.password.borrow().clone(),
        })
    }
    pub(crate) unsafe fn checkpoint(&self, closing: bool) -> Result<()> {
        let state = &self.autosave;
        if !state.enabled.get() {
            return Err("Auto save is off.".into());
        }
        if !closing && (self.job.borrow().is_some() || state.busy()) {
            return Ok(());
        }
        let previous = state.join();
        if !closing && !state.pending.get() {
            KillTimer(self.hwnd, TIMER);
            return previous;
        }
        if !self.dirty() {
            KillTimer(self.hwnd, TIMER);
            return state.clear();
        }
        state.pending.set(false);
        state.keep(self.snapshot()?, closing)
    }
    pub unsafe fn draft_tick(&self) {
        if !self.autosave.enabled.get() {
            KillTimer(self.hwnd, TIMER);
            return;
        }
        if self.checkpoint(false).is_err() {
            self.autosave.pending.set(true);
            self.autosave.failed.set(true);
            SetTimer(self.hwnd, TIMER, 15000, None);
            self.update();
        } else if self.autosave.worker.borrow().is_none() && self.autosave.failed.replace(false) {
            self.update();
        }
    }
    pub unsafe fn keep_on_close(&self) -> bool {
        if !self.autosave.enabled.get() {
            return false;
        }
        match self.checkpoint(true) {
            Ok(()) => true,
            Err(err) => {
                self.message(&format!("Auto save could not keep the latest changes. Save the document before closing.\n\n{err}"),MB_ICONWARNING);
                false
            }
        }
    }
    unsafe fn restore(&self, requested: Option<&Path>) -> Result<bool> {
        let Some((slot, mut draft)) = self.autosave.available(requested)? else {
            return Ok(false);
        };
        // The draft of an encrypted document opens with its password. If
        // that is canceled the draft stays, and nothing opens.
        let mut password = None;
        let mut why = crate::crypt::LOCKED.to_owned();
        while draft.locked.is_some() {
            let name = draft.original.clone().unwrap_or_else(|| "Untitled document".into());
            let Some(p) = self.unlock_password(&name, &why) else {
                return Ok(requested.is_some());
            };
            match draft.unlock(&slot, &p) {
                Err(err) if err == crate::crypt::WRONG => why = err,
                other => other?,
            }
            password = Some(p);
        }
        // A notebook comes back with its tabs. If its files changed since, it
        // is a recovered copy, and saving it asks where.
        if let Some(mut sections) = draft.notebook {
            // Which pages changed isn't in the draft.
            sections.iter_mut().flat_map(|s| &mut s.pages).for_each(|p| p.origin.clean = false);
            let original = draft.original.as_deref().filter(|p| {
                onenote::is_path(p) && draft.stamp != Stamp::default() && stamp(Some(p)) == draft.stamp
                    && onenote_write::fits(p, &sections)
            });
            let original = original.map(Path::to_path_buf);
            self.install_notebook(original.clone(), sections, None, (0, 0));
            if !self.in_notebook() {
                return Err("Unable to load the saved session.".into());
            }
            self.password.replace(password);
            self.autosave.slot.replace(Some(slot));
            // The password may have changed too: save every section.
            self.rekeyed.set(true);
            self.edit.get().msg(EM_SETMODIFY, 1, 0);
            self.autosave.recovered.replace(draft.original.filter(|_| original.is_none()));
            self.update();
            return Ok(true);
        }
        let unchanged = draft.stamp.time != 0 && stamp(draft.original.as_deref()) == draft.stamp;
        let path = if unchanged {
            draft.original.clone()
        } else {
            None
        };
        let previous = self.edit.get().0;
        let mut package = draft.package;
        let same_type = path.as_deref().is_some_and(|p| extension(p) == draft.ext);
        self.install(
            path,
            draft.content,
            if same_type { package.take() } else { None },
        );
        let e = self.edit.get();
        if e.0 == previous {
            return Err("Unable to load the saved session.".into());
        }
        self.password.replace(password);
        if let Some(bytes) = package {
            let baseline = match self.capture(&draft.ext) {
                Ok(Content::Document(d)) => Some(d),
                _ => None,
            };
            self.source.replace(Some(Arc::new(preserve::Source {
                ext: draft.ext,
                bytes,
                baseline,
            })));
        }
        self.autosave.slot.replace(Some(slot));
        let (start, end) = draft.selection;
        e.msg(WM_USER + 55, 0, ptr(&edit::Range { start, end }));
        e.msg(EM_SCROLLCARET, 0, 0);
        e.msg(EM_SETMODIFY, 1, 0);
        self.autosave
            .recovered
            .replace(draft.original.filter(|_| !unchanged));
        self.update();
        Ok(true)
    }
    pub unsafe fn resume_draft(&self, requested: Option<&Path>) -> bool {
        let absolute = match requested.map(std::path::absolute).transpose() {
            Ok(path) => path,
            Err(_) => return false,
        };
        match self.restore(absolute.as_deref()) {
            Ok(restored) => restored,
            Err(err) => {
                self.message(&format!("Could not restore the previous draft. Its recovery file was kept.\n\n{err}"),MB_ICONWARNING);
                false
            }
        }
    }
}
