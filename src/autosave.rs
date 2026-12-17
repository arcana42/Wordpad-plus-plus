//! Local recovery only. A window owns one draft and never writes its original
//! document until the user explicitly saves. Each checkpoint replaces the
//! preceding one atomically, after the new data has reached disk.
use super::*;
use files::Result;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::SystemTime,
};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

pub const TIMER: usize = 5;
const MAX: u64 = 64 * 1024 * 1024;
const INTERVAL: u32 = 3000;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Stamp {
    time: u64,
    size: u64,
}
fn stamp(path: Option<&Path>) -> Stamp {
    let Some(meta) = path.and_then(|p| p.metadata().ok()) else {
        return Stamp::default();
    };
    Stamp {
        time: meta.last_write_time(),
        size: meta.file_size(),
    }
}

// Lock a companion file because replacing the draft itself changes its file
// identity. Windows releases the lease even when the process crashes.
struct Slot {
    path: PathBuf,
    _lease: File,
}
impl Slot {
    fn claim(path: PathBuf) -> std::io::Result<Self> {
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(0x04000000) // FILE_FLAG_DELETE_ON_CLOSE
            .open(path.with_extension("lock"))?;
        Ok(Self {
            path,
            _lease: lease,
        })
    }
    fn new(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir).map_err(error)?;
        let tmp = tempfile::NamedTempFile::new_in(dir).map_err(error)?;
        let path = tmp.path().with_extension("draft");
        if path.exists() {
            return Err("A draft with this name already exists.".into());
        }
        Self::claim(path).map_err(error)
    }
}

struct Snapshot {
    path: Option<PathBuf>,
    stamp: Stamp,
    selection: edit::Range,
    data: Content,
    source: Option<Arc<preserve::Source>>,
    /// A OneNote notebook or Obsidian vault, kept whole with its tabs.
    pub notebook: Option<Vec<crate::onenote::Section>>,
}
struct Restored {
    original: Option<PathBuf>,
    stamp: Stamp,
    selection: edit::Range,
    ext: String,
    content: Content,
    package: Option<Vec<u8>>,
    /// The notebook, for a draft of a notebook.
    pub notebook: Option<Vec<crate::onenote::Section>>,
}
impl Snapshot {
    fn write(self, target: &Path) -> Result<()> {
        let mut original = self.stamp;
        let (ext, bytes) = match self.data {
            _ if self.notebook.is_some() => {
                ("onepkg", crate::onenote_write::draft_package_bytes(self.notebook.as_deref().unwrap_or_default())?)
            }
            Content::Rich(bytes) => ("rtf", bytes),
            Content::Document(doc) => {
                let ext = if self.path.as_deref().is_some_and(|p| extension(p) == "docx") {
                    "docx"
                } else {
                    "odt"
                };
                let bytes = if let Some(data) = self
                    .source
                    .as_ref()
                    .filter(|s| s.ext == ext)
                    .and_then(|s| s.save(&doc))
                {
                    data
                } else {
                    // A conversion may omit unsupported parts. Recover a separate
                    // copy so a later Ctrl+S cannot overwrite the original.
                    if self.source.is_some() {
                        original = Stamp::default()
                    }
                    if ext == "docx" {
                        docx::encode(&doc)?
                    } else {
                        odt::encode(&doc)?
                    }
                };
                files::validate_package(&bytes, ext, false)?;
                (ext, bytes)
            }
            Content::Plain(_) => return Err("A draft needs formatted content.".into()),
        };
        if bytes.len() as u64 > MAX {
            return Err("The recovery copy exceeds 64 MiB.".into());
        }
        let mut tmp = tempfile::NamedTempFile::new_in(target.parent().unwrap()).map_err(error)?;
        let mut zip = ZipWriter::new(&mut tmp);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("session-v1", opts).map_err(error)?;
        let mut meta = Vec::new();
        meta.extend(original.time.to_le_bytes());
        meta.extend(original.size.to_le_bytes());
        meta.extend(self.selection.start.to_le_bytes());
        meta.extend(self.selection.end.to_le_bytes());
        if let Some(p) = self.path {
            meta.extend(p.as_os_str().encode_wide().flat_map(u16::to_le_bytes));
        }
        zip.write_all(&meta).map_err(error)?;
        zip.start_file(
            format!("draft.{ext}"),
            if ext == "rtf" {
                SimpleFileOptions::default()
            } else {
                opts
            },
        )
        .map_err(error)?;
        zip.write_all(&bytes).map_err(error)?;
        zip.finish().map_err(error)?;
        tmp.as_file().sync_all().map_err(error)?;
        tmp.persist(target).map_err(error)?;
        Ok(())
    }
}

fn read_slot(slot: &Slot, requested: Option<&Path>) -> Result<Option<Restored>> {
    let mut zip = ZipArchive::new(File::open(&slot.path).map_err(error)?).map_err(error)?;
    let mut meta = Vec::new();
    zip.by_name("session-v1")
        .map_err(error)?
        .take(65561)
        .read_to_end(&mut meta)
        .map_err(error)?;
    if meta.len() < 24 || meta.len() > 65560 || meta.len() % 2 != 0 {
        return Err("Invalid recovery header.".into());
    }
    let stamp = Stamp {
        time: u64::from_le_bytes(meta[0..8].try_into().unwrap()),
        size: u64::from_le_bytes(meta[8..16].try_into().unwrap()),
    };
    let selection = edit::Range {
        start: i32::from_le_bytes(meta[16..20].try_into().unwrap()).max(0),
        end: i32::from_le_bytes(meta[20..24].try_into().unwrap()).max(0),
    };
    let units: Vec<_> = meta[24..]
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    let original =
        (!units.is_empty()).then(|| PathBuf::from(std::ffi::OsString::from_wide(&units)));
    if requested.is_some() && requested != original.as_deref() {
        return Ok(None);
    }
    let mut part = zip.by_index(1).map_err(error)?;
    let ext = match part.name() {
        "draft.rtf" => "rtf",
        "draft.docx" => "docx",
        "draft.odt" => "odt",
        "draft.onepkg" => "onepkg",
        _ => return Err("Unsupported recovery format.".into()),
    };
    let mut bytes = Vec::new();
    (&mut part)
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() as u64 > MAX {
        return Err("Recovery copy is too large.".into());
    }
    if ext == "onepkg" {
        let dir = slot.path.parent().ok_or("Invalid recovery folder.")?;
        let notebook = crate::onenote::import_package_bytes(&bytes, dir)?;
        return Ok(Some(Restored {
            original,
            stamp,
            selection,
            ext: ext.into(),
            content: Content::Plain(String::new()),
            package: None,
            notebook: Some(notebook),
        }));
    }
    let (content, package) = files::decode(bytes, ext)?;
    Ok(Some(Restored {
        original,
        stamp,
        selection,
        ext: ext.into(),
        content,
        package,
        notebook: None,
    }))
}

pub struct AutoSave {
    dir: Option<PathBuf>,
    pub recovered: RefCell<Option<PathBuf>>,
    pub enabled: Cell<bool>,
    slot: RefCell<Option<Slot>>,
    stamp: Cell<Stamp>,
    pending: Cell<bool>,
    worker: RefCell<Option<JoinHandle<Result<()>>>>,
    pub failed: Cell<bool>,
}
impl AutoSave {
    pub fn new() -> Self {
        Self::at(if cfg!(test) {
            None
        } else {
            size_file().map(|p| p.with_file_name("Drafts"))
        })
    }
    pub(super) fn at(dir: Option<PathBuf>) -> Self {
        let enabled = dir
            .as_ref()
            .is_some_and(|d| !matches!(fs::read(d.join("setting")).as_deref(), Ok(b"off")));
        Self {
            dir,
            recovered: RefCell::default(),
            enabled: Cell::new(enabled),
            slot: RefCell::default(),
            stamp: Cell::default(),
            pending: Cell::default(),
            worker: RefCell::default(),
            failed: Cell::default(),
        }
    }
    fn join(&self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| "Draft writer stopped unexpectedly.")??;
        }
        Ok(())
    }
    fn clear(&self) -> Result<()> {
        self.pending.set(false);
        let _ = self.join();
        if let Some(slot) = self.slot.take() {
            if let Err(err) = fs::remove_file(&slot.path) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    self.slot.replace(Some(slot));
                    return Err(error(err));
                }
            }
        }
        self.failed.set(false);
        Ok(())
    }
    fn set_enabled(&self, on: bool) -> Result<()> {
        let dir = self
            .dir
            .as_ref()
            .ok_or("Local app storage is unavailable.")?;
        fs::create_dir_all(dir).map_err(error)?;
        if !on {
            self.clear()?
        }
        files::write_bytes(&dir.join("setting"), if on { b"on" } else { b"off" })?;
        self.enabled.set(on);
        Ok(())
    }
    fn available(&self, requested: Option<&Path>) -> Result<Option<(Slot, Restored)>> {
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        if !self.enabled.get() || !dir.exists() {
            return Ok(None);
        }
        let mut paths: Vec<_> = fs::read_dir(dir)
            .map_err(error)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|p| extension(p) == "draft")
            .collect();
        paths.sort_by_cached_key(|p| {
            std::cmp::Reverse(
                p.metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH),
            )
        });
        let mut failure = None;
        for path in paths {
            let Ok(slot) = Slot::claim(path) else {
                continue;
            };
            match read_slot(&slot, requested) {
                Ok(Some(draft)) => return Ok(Some((slot, draft))),
                Ok(None) => {}
                Err(e) => failure = Some(e),
            }
        }
        if let Some(e) = failure {
            if requested.is_none() {
                return Err(e);
            }
        }
        Ok(None)
    }
}
impl Drop for AutoSave {
    fn drop(&mut self) {
        let _ = self.join();
    }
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
                selection: edit::Range::default(),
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
            selection,
            data,
            source: self.source.borrow().clone(),
            notebook: None,
        })
    }
    unsafe fn checkpoint(&self, closing: bool) -> Result<()> {
        let state = &self.autosave;
        if !state.enabled.get() {
            return Err("Auto save is off.".into());
        }
        if !closing
            && (self.job.borrow().is_some()
                || state
                    .worker
                    .borrow()
                    .as_ref()
                    .is_some_and(|w| !w.is_finished()))
        {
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
        if state.slot.borrow().is_none() {
            let dir = state.dir.as_ref().ok_or("Local storage is unavailable.")?;
            state.slot.replace(Some(Slot::new(dir)?));
        }
        let path = state.slot.borrow().as_ref().unwrap().path.clone();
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
        e.msg(WM_USER + 55, 0, ptr(&draft.selection));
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
