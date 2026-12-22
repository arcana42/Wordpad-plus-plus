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
                stamp: Stamp::default(),
                selection: (0, 0),
                data: Content::Plain(String::new()),
                source: None,
                notebook: Some(self.capture_sections()?),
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
        let snapshot = self.snapshot()?;
        let path = state.ensure_slot()?;
        if closing {
            snapshot.write(&path)
        } else {
            let worker = std::thread::Builder::new()
                .name("draft".into())
                .spawn(move || snapshot.write(&path))
                .map_err(error)?;
            state.worker.replace(Some(worker));
            Ok(())
        }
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
        let Some((slot, draft)) = self.autosave.available(requested)? else {
            return Ok(false);
        };
        // A notebook comes back with its tabs, as a recovered copy: saving
        // it asks where.
        if let Some(sections) = draft.notebook {
            self.install_notebook(None, sections, None, (0, 0));
            if !self.in_notebook() {
                return Err("Unable to load the saved session.".into());
            }
            self.autosave.slot.replace(Some(slot));
            self.edit.get().msg(EM_SETMODIFY, 1, 0);
            self.autosave.recovered.replace(draft.original);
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
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untitled_restore_isolated_and_toggle() {
        let tmp = tempfile::tempdir().unwrap();
        let session = || AutoSave::at(Some(tmp.path().to_path_buf()));
        unsafe {
            scroll::with_test_editor(|app| {
                app.autosave = session();
                let e = app.edit.get();
                e.msg(EM_REPLACESEL, 1, wide("My café — 東京").as_ptr() as _);
                e.msg(EM_SETSEL, 3, 7);
                app.command(BOLD);
                assert!(app.autosave.pending.get());
                app.draft_tick();
                app.autosave.join().unwrap();
                assert!(
                    session().available(None).unwrap().is_none(),
                    "an active draft must stay locked"
                );
                assert!(e.dirty());
                assert!(app.keep_on_close());
            });
            scroll::with_test_editor(|app| {
                app.autosave = session();
                assert!(app.restore(None).unwrap());
                let e = app.edit.get();
                assert!(e.dirty());
                assert_eq!(window_text(e.0), "My café — 東京");
                assert!(e.format().active(edit::BOLD));
                let mut selection = edit::Range::default();
                e.msg(WM_USER + 52, 0, mut_ptr(&mut selection));
                assert_eq!((selection.start, selection.end), (3, 7));
                app.command(AUTO_SAVE);
                assert!(!session().enabled.get());
                assert!(!app.keep_on_close());
                assert!(e.dirty());
                app.command(AUTO_SAVE);
                assert!(session().enabled.get());
                assert!(session().available(None).unwrap().is_none());
                app.draft_tick();
                app.reset_draft(None);
                assert!(session().available(None).unwrap().is_none());
            });
        }
    }

    #[test]
    fn auto_save_keeps_changes_without_asking() {
        let tmp = tempfile::tempdir().unwrap();
        let session = || AutoSave::at(Some(tmp.path().join("sessions")));
        let path = tmp.path().join("Notes.odt");
        unsafe {
            scroll::with_test_editor(|app| {
                app.autosave = session();
                assert!(app.autosave.enabled.get());
                let wait = |app: &App| {
                    for _ in 0..500 {
                        app.finish();
                        if app.job.borrow().is_none() {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    panic!("worker did not complete");
                };
                // A document with a file is saved to it; New doesn't ask.
                app.install(Some(path.clone()), Content::Plain(String::new()), None);
                let e = app.edit.get();
                e.msg(EM_REPLACESEL, 1, wide("Kept by Auto save").as_ptr() as _);
                assert!(e.dirty());
                app.request(Action::New);
                wait(app);
                let Content::Document(doc) = files::open(&path).unwrap().0 else { panic!() };
                assert!(format!("{doc:?}").contains("Kept by Auto save"));
                assert!(app.path.borrow().is_none() && !app.dirty());
                assert_eq!(crate::history::list(&path).len(), 1);
                // An untitled document keeps its recovery copy for next time.
                let e = app.edit.get();
                e.msg(EM_REPLACESEL, 1, wide("Untitled work").as_ptr() as _);
                app.request(Action::New);
                assert_eq!(window_text(app.edit.get().0), "");
                let (_, draft) = session().available(None).unwrap().expect("the draft waits for the next start");
                let Content::Rich(rtf) = draft.content else { panic!() };
                assert!(String::from_utf8_lossy(&rtf).contains("Untitled work"));
                // An earlier version open in place of the file isn't written over it.
                app.install(Some(path.clone()), Content::Plain("old".into()), None);
                app.version.replace(Some("Dec 20, 9:41 PM".into()));
                assert!(!app.saves_quietly());
                app.version.take();
                assert!(app.saves_quietly());
            });
        }
    }

    #[test]
    fn named_office_recovery_preserves_original() {
        let tmp = tempfile::tempdir().unwrap();
        let session = || AutoSave::at(Some(tmp.path().join("sessions")));
        unsafe {
            for ext in ["docx", "odt"] {
                let path = tmp.path().join(format!("Example.{ext}"));
                files::save(&path, Content::Document(structure::sample())).unwrap();
                let original = files::read(&path).unwrap();
                scroll::with_test_editor(|app| {
                    app.autosave = session();
                    let (data, package) = files::open(&path).unwrap();
                    app.install(Some(path.clone()), data, package);
                    let e = app.edit.get();
                    e.msg(EM_SETSEL, 0, 0);
                    e.msg(EM_REPLACESEL, 1, wide("Changed ").as_ptr() as _);
                    app.schedule_draft();
                    app.checkpoint(false).unwrap();
                    app.autosave.join().unwrap();
                    assert!(app.autosave.slot.borrow().as_ref().unwrap().path.exists());
                });
                assert_eq!(files::read(&path).unwrap(), original);
                assert!(session()
                    .available(Some(&tmp.path().join("Different.odt")))
                    .unwrap()
                    .is_none());
                scroll::with_test_editor(|app| {
                    app.autosave = session();
                    assert!(app.restore(Some(&path)).unwrap());
                    assert!(app.edit.get().dirty());
                    assert!(window_text(app.edit.get().0).starts_with("Changed "));
                    let Content::Document(doc) = app.capture(ext).unwrap() else {
                        panic!()
                    };
                    assert!(doc.iter().any(|b| matches!(b, odt::Block::Table(_))));
                    app.reset_draft(None);
                });
                assert_eq!(files::read(&path).unwrap(), original);
                assert!(session().available(None).unwrap().is_none());
            }
        }
    }

    #[test]
    fn drafts_keep_one_windows_data_separate_from_another() {
        let tmp = tempfile::tempdir().unwrap();
        let session = || AutoSave::at(Some(tmp.path().join("sessions")));
        let mut slots = Vec::new();
        unsafe {
            for text in ["Alpha", "Beta"] {
                scroll::with_test_editor(|app| {
                    app.autosave = session();
                    app.edit
                        .get()
                        .msg(EM_REPLACESEL, 1, wide(text).as_ptr() as _);
                    app.checkpoint(true).unwrap();
                    slots.push(app.autosave.slot.take().unwrap());
                });
            }
            assert_ne!(slots[0].path, slots[1].path);
            assert!(session().available(None).unwrap().is_none());
            for text in ["Beta", "Alpha"] {
                drop(slots.pop());
                scroll::with_test_editor(|app| {
                    app.autosave = session();
                    assert!(app.restore(None).unwrap());
                    assert_eq!(window_text(app.edit.get().0), text);
                    app.reset_draft(None);
                });
            }
        }
    }
    #[test]
    fn changed_file_recovers_as_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let session = || AutoSave::at(Some(tmp.path().join("sessions")));
        let path = tmp.path().join("example.txt");
        std::fs::write(&path, "Original").unwrap();
        unsafe {
            scroll::with_test_editor(|app| {
                app.autosave = session();
                app.install(Some(path.clone()), Content::Plain("Original".into()), None);
                app.edit
                    .get()
                    .msg(EM_REPLACESEL, 1, wide("New ").as_ptr() as _);
                app.checkpoint(true).unwrap();
            });
            std::fs::write(&path, "Externally changed").unwrap();
            scroll::with_test_editor(|app| {
                app.autosave = session();
                assert!(app.restore(None).unwrap());
                assert!(app.path.borrow().is_none());
                assert!(app.name().contains("example.txt"));
                assert_eq!(window_text(app.edit.get().0), "New Original");
                assert_eq!(
                    std::fs::read_to_string(&path).unwrap(),
                    "Externally changed"
                );
            });
        }
    }
}
