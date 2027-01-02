//! Auto save's recovery drafts, shared by Windows and the GTK frontend.
//! Local recovery only: a window owns one draft and never writes its original
//! document until the user explicitly saves. Each checkpoint replaces the
//! preceding one atomically, after the new data has reached disk.
use crate::{
    crypt::Password,
    docx,
    files::{self, extension, Content, Result},
    odt, preserve,
};
use std::{
    cell::{Cell, RefCell},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    thread::JoinHandle,
    time::SystemTime,
};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

const MAX: u64 = 64 * 1024 * 1024;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Stamp {
    pub time: u64,
    pub size: u64,
    /// Stands for the contents, of a document that is one file; 0 if unknown.
    pub sum: u64,
}
impl Stamp {
    /// Whether the document is as it was. The contents tell, where they are
    /// known: a file can be replaced by one with the same size and time, or
    /// get another time without a change.
    pub fn is(self, was: Self) -> bool {
        if self.sum != 0 && was.sum != 0 {
            return (self.size, self.sum) == (was.size, was.sum);
        }
        (self.time, self.size) == (was.time, was.size)
    }
}
/// The largest file whose contents are looked at.
const SUMMED: u64 = 512 * 1024 * 1024;
fn sum(data: &[u8]) -> u64 {
    let digest: [u8; 16] = <md5::Md5 as md5::Digest>::digest(data).into();
    u64::from_le_bytes(digest[..8].try_into().unwrap()).max(1)
}
/// When the document on disk was last written, and its size.
pub fn stamp(path: Option<&Path>) -> Stamp {
    // A notebook is its table of contents and all its sections.
    fn sections(dir: &Path, depth: usize, all: &mut Stamp) {
        for p in fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.path()) {
            if crate::watch::left_out(&p.file_name().unwrap_or_default().to_string_lossy()) {
            } else if p.is_dir() && depth < 8 {
                sections(&p, depth + 1, all);
            } else if extension(&p) == "one" {
                let one = file_stamp(Some(&p));
                all.time = all.time.max(one.time);
                all.size = all.size.wrapping_add(one.size);
            }
        }
    }
    let mut all = file_stamp(path);
    let Some(path) = path else { return all };
    match crate::onenote::format(path) {
        Some("onetoc2") => {
            if let Some(dir) = path.parent() {
                sections(dir, 0, &mut all);
            }
        }
        // The pages of a notebook know what they were (`Origin::seen`).
        Some(_) => {}
        None if all.size <= SUMMED && path.is_file() => all.sum = crate::swap::Holds::now(path).ok().and_then(crate::swap::Holds::stands_for).map_or(0, |h| h.1),
        None => {}
    }
    all
}
/// Reads a file, with its stamp.
pub fn read_stamped(path: &Path) -> std::io::Result<(Vec<u8>, Stamp)> {
    let was = file_stamp(Some(path));
    let data = fs::read(path)?;
    let sum = sum(&data);
    Ok((data, Stamp { sum, ..was }))
}
/// The stamp of a file that these contents were just written to.
pub fn stamp_of(path: &Path, data: &[u8]) -> Stamp {
    Stamp { size: data.len() as u64, sum: sum(data), ..file_stamp(Some(path)) }
}
/// Whether another program has written, moved or deleted the document since
/// it was `was`.
pub fn changed_since(path: &Path, was: Stamp) -> bool {
    was != Stamp::default() && !stamp(Some(path)).is(was)
}
/// What to say and ask about a document changed that way, before it is saved
/// over.
pub fn ask_about(path: &Path) -> (String, &'static str) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if path.exists() {
        (format!("Another program has changed {name} since you opened it."), "Replace it with your version? The other version stays in File > Versions.")
    } else {
        (format!("{name} is no longer there: it was moved or deleted since you opened it."), "Save it there again?")
    }
}
fn file_stamp(path: Option<&Path>) -> Stamp {
    let Some(meta) = path.and_then(|p| p.metadata().ok()) else {
        return Stamp::default();
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Stamp { time: meta.last_write_time(), size: meta.file_size(), sum: 0 }
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::MetadataExt;
        Stamp {
            time: (meta.mtime() as u64).wrapping_mul(1_000_000_000) + meta.mtime_nsec() as u64,
            size: meta.size(),
            sum: 0,
        }
    }
}

/// A path as UTF-16 for the draft header, and back.
pub fn path_units(path: &Path) -> Vec<u16> {
    #[cfg(windows)]
    return std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).collect();
    #[cfg(not(windows))]
    path.to_str().map(|p| p.encode_utf16().collect()).unwrap_or_default()
}
pub fn path_from_units(units: &[u16]) -> PathBuf {
    #[cfg(windows)]
    return PathBuf::from(<std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(units));
    #[cfg(not(windows))]
    PathBuf::from(String::from_utf16_lossy(units))
}

#[cfg(not(windows))]
extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

// Lock a companion file because replacing the draft itself changes its file
// identity. The system releases the lock even when the process crashes.
pub struct Slot {
    pub path: PathBuf,
    _lease: File,
}
impl Slot {
    pub fn claim(path: PathBuf) -> std::io::Result<Self> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // No sharing, and FILE_FLAG_DELETE_ON_CLOSE.
            options.share_mode(0).custom_flags(0x04000000);
        }
        #[cfg(not(windows))]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let lease = options.open(path.with_extension("lock"))?;
        #[cfg(not(windows))]
        {
            use std::os::unix::io::AsRawFd;
            // LOCK_EX | LOCK_NB
            if unsafe { flock(lease.as_raw_fd(), 2 | 4) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(Self { path, _lease: lease })
    }
    pub fn new(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir).map_err(error)?;
        let tmp = tempfile::NamedTempFile::new_in(dir).map_err(error)?;
        let path = tmp.path().with_extension("draft");
        if path.exists() {
            return Err("A draft with this name already exists.".into());
        }
        Self::claim(path).map_err(error)
    }
}
// Windows deletes the lock file itself when the lease closes.
#[cfg(not(windows))]
impl Drop for Slot {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path.with_extension("lock"));
    }
}

/// Keeps other Wordpad++ windows from writing the document at `path` until it
/// is dropped, so that two that save at once don't miss each other's changes.
/// None if that can't be had soon; saving goes on without it.
pub fn turn(path: &Path) -> Option<File> {
    let dir = crate::size_file()?.with_file_name("Saving");
    fs::create_dir_all(&dir).ok()?;
    let file = dir.join(crate::history::key(path));
    for _ in 0..400 {
        let lease = lease(&file);
        if lease.is_some() {
            return lease;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    None
}
/// Takes the lock file at `path`, unless another window has it. It is given
/// back when this is dropped, or when Wordpad++ stops.
pub fn lease(path: &Path) -> Option<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    #[cfg(not(windows))]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let lease = options.open(path).ok()?;
    #[cfg(not(windows))]
    // LOCK_EX | LOCK_NB
    if unsafe { flock(std::os::unix::io::AsRawFd::as_raw_fd(&lease), 2 | 4) } != 0 {
        return None;
    }
    Some(lease)
}

pub struct Snapshot {
    pub path: Option<PathBuf>,
    pub stamp: Stamp,
    pub selection: (i32, i32),
    pub data: Content,
    pub source: Option<Arc<preserve::Source>>,
    /// A OneNote notebook or Obsidian vault, kept whole with its tabs.
    pub notebook: Option<Vec<crate::onenote::Section>>,
    /// Encrypts the draft, for a document that is encrypted itself.
    pub password: Option<Password>,
}
pub struct Restored {
    pub original: Option<PathBuf>,
    pub stamp: Stamp,
    pub selection: (i32, i32),
    pub ext: String,
    pub content: Content,
    pub package: Option<Vec<u8>>,
    /// The notebook, for a draft of a notebook.
    pub notebook: Option<Vec<crate::onenote::Section>>,
    /// An encrypted draft, until `unlock` opens it.
    pub locked: Option<Vec<u8>>,
    pages: Vec<PageNote>,
    /// What it was unlocked with.
    password: Option<Password>,
}
impl Snapshot {
    pub fn write(self, target: &Path) -> Result<()> {
        let document = self.path.clone().filter(|_| self.notebook.is_none());
        let mut original = self.stamp;
        let (ext, bytes) = match self.data {
            _ if self.notebook.is_some() => {
                ("onepkg", crate::onenote_write::draft_package_bytes(self.notebook.as_deref().unwrap_or_default(), self.password.as_ref())?)
            }
            Content::Rich(bytes) => ("rtf", bytes),
            Content::Document(doc) => {
                let named = self.path.as_deref().map(extension).unwrap_or_default();
                let ext = if named == "docx"
                    || (named != "odt" && self.source.as_ref().is_some_and(|s| s.ext == "docx"))
                {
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
        let bytes = match &self.password {
            Some(password) => crate::crypt::lock_copy(&bytes, ext, password)?,
            None => bytes,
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
        meta.extend(self.selection.0.to_le_bytes());
        meta.extend(self.selection.1.to_le_bytes());
        if let Some(p) = &self.path {
            meta.extend(path_units(p).into_iter().flat_map(u16::to_le_bytes));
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
        // What earlier versions don't look for.
        zip.start_file(MORE, opts).map_err(error)?;
        let mut more = original.sum.to_le_bytes().to_vec();
        for p in self.notebook.iter().flatten().flat_map(|s| &s.pages) {
            more.push(p.origin.clean as u8 | (p.origin.seen.is_some() as u8) << 1 | (p.origin.replaced as u8) << 2);
            more.extend(p.origin.seen.unwrap_or_default());
        }
        zip.write_all(&more).map_err(error)?;
        zip.finish().map_err(error)?;
        tmp.as_file().sync_all().map_err(error)?;
        tmp.persist(target).map_err(error)?;
        // Auto save checkpoints also go into the document's version history.
        if let Some(doc) = document {
            crate::history::record_auto(&doc, ext, &bytes);
        }
        Ok(())
    }
}

/// The part of a draft with the sum of the document it is of and, for a
/// notebook, which pages changed and what the file held for each.
const MORE: &str = "more-v1";
fn page_notes(more: &[u8]) -> Vec<PageNote> {
    let note = |b: &[u8]| PageNote {
        clean: b[0] & 1 != 0,
        replaced: b[0] & 4 != 0,
        seen: (b[0] & 2 != 0).then(|| b[1..].try_into().unwrap()),
    };
    more.get(8..).unwrap_or_default().chunks_exact(17).map(note).collect()
}
#[derive(Clone, Copy)]
struct PageNote {
    clean: bool,
    replaced: bool,
    seen: Option<crate::onenote::Seen>,
}

pub fn read_slot(slot: &Slot, requested: Option<&Path>) -> Result<Option<Restored>> {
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
    let mut more = Vec::new();
    if let Ok(part) = zip.by_name(MORE) {
        part.take(MAX).read_to_end(&mut more).map_err(error)?;
    }
    let stamp = Stamp {
        time: u64::from_le_bytes(meta[0..8].try_into().unwrap()),
        size: u64::from_le_bytes(meta[8..16].try_into().unwrap()),
        sum: more.get(..8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap())),
    };
    let selection = (
        i32::from_le_bytes(meta[16..20].try_into().unwrap()).max(0),
        i32::from_le_bytes(meta[20..24].try_into().unwrap()).max(0),
    );
    let units: Vec<_> = meta[24..]
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    let original = (!units.is_empty()).then(|| path_from_units(&units));
    if requested.is_some() && requested != original.as_deref() {
        return Ok(None);
    }
    let mut part = zip.by_index(1).map_err(error)?;
    let ext = match &*part.name().map_err(error)? {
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
    let mut draft = Restored {
        original,
        stamp,
        selection,
        ext: ext.into(),
        content: Content::Plain(String::new()),
        package: None,
        notebook: None,
        locked: None,
        pages: page_notes(&more),
        password: None,
    };
    if crate::crypt::is_locked(&bytes) {
        draft.locked = Some(bytes);
    } else {
        draft.fill(bytes, slot, None)?;
    }
    Ok(Some(draft))
}
impl Restored {
    /// Whether the document is still as it was when the draft was made.
    pub fn is_current(&self) -> bool {
        self.stamp != Stamp::default() && stamp(self.original.as_deref()).is(self.stamp)
    }
    /// The notebook, and its file if the changes can go on being saved there.
    /// Otherwise it is a recovered copy, and saving it asks where.
    pub fn take_notebook(&mut self) -> Option<(Vec<crate::onenote::Section>, Option<PathBuf>)> {
        let mut sections = self.notebook.take()?;
        let there = |p: &&PathBuf| crate::onenote::format(p).is_some() && crate::onenote_write::fits(p, &sections);
        let original = self.original.as_ref().filter(there).filter(|_| self.is_current()).cloned();
        let count = sections.iter().map(|s| s.pages.len()).sum::<usize>();
        let known = self.pages.len() == count;
        if let (Some(p), false) = (&original, known) {
            // An older draft doesn't say what the file held: it is the same
            // file still.
            crate::onenote_write::SeenPages::of(p, self.password.as_ref()).give(&mut sections);
        }
        for (i, p) in sections.iter_mut().flat_map(|s| &mut s.pages).enumerate() {
            p.origin.clean = false;
            if let Some(note) = self.pages.get(i).filter(|_| known) {
                p.origin.seen = note.seen;
                p.origin.replaced = note.replaced;
                p.origin.clean = note.clean && original.is_some();
            }
        }
        Some((sections, original))
    }
    /// Opens an encrypted draft with the document's password.
    pub fn unlock(&mut self, slot: &Slot, password: &Password) -> Result<()> {
        let Some(bytes) = &self.locked else { return Ok(()) };
        let plain = crate::crypt::unlock(bytes.clone(), Some(password))?;
        self.fill(plain, slot, Some(password))?;
        self.locked = None;
        self.password = Some(password.clone());
        Ok(())
    }
    fn fill(&mut self, bytes: Vec<u8>, slot: &Slot, password: Option<&Password>) -> Result<()> {
        if self.ext == "onepkg" {
            let dir = slot.path.parent().ok_or("Invalid recovery folder.")?;
            self.notebook = Some(crate::onenote::import_package_bytes(&bytes, dir, password)?);
        } else {
            (self.content, self.package) = files::decode(bytes, &self.ext)?;
        }
        Ok(())
    }
}

pub struct AutoSave {
    dir: Option<PathBuf>,
    pub recovered: RefCell<Option<PathBuf>>,
    pub enabled: Cell<bool>,
    pub slot: RefCell<Option<Slot>>,
    pub stamp: Cell<Stamp>,
    pub pending: Cell<bool>,
    pub worker: RefCell<Option<JoinHandle<Result<()>>>>,
    pub failed: Cell<bool>,
}
impl AutoSave {
    pub fn new() -> Self {
        Self::at(crate::size_file().map(|p| p.with_file_name("Drafts")))
    }
    pub fn at(dir: Option<PathBuf>) -> Self {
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
    pub fn join(&self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| "Draft writer stopped unexpectedly.")??;
        }
        Ok(())
    }
    pub fn busy(&self) -> bool {
        self.worker
            .borrow()
            .as_ref()
            .is_some_and(|w| !w.is_finished())
    }
    /// Leaves the recovery copy written last for the next start: this
    /// window lets go of it and starts a new one when it needs to.
    pub fn leave_draft(&self) {
        let _ = self.join();
        self.pending.set(false);
        self.slot.take();
        self.recovered.take();
    }
    pub fn clear(&self) -> Result<()> {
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
    pub fn set_enabled(&self, on: bool) -> Result<()> {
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
    /// Writes a draft: at once when `closing`, else in the background.
    pub fn keep(&self, snapshot: Snapshot, closing: bool) -> Result<()> {
        let path = self.ensure_slot()?;
        if closing {
            return snapshot.write(&path);
        }
        let worker = std::thread::Builder::new().name("draft".into()).spawn(move || snapshot.write(&path)).map_err(|e| e.to_string())?;
        self.worker.replace(Some(worker));
        Ok(())
    }
    pub fn ensure_slot(&self) -> Result<PathBuf> {
        if self.slot.borrow().is_none() {
            let dir = self.dir.as_ref().ok_or("Local storage is unavailable.")?;
            self.slot.replace(Some(Slot::new(dir)?));
        }
        Ok(self.slot.borrow().as_ref().unwrap().path.clone())
    }
    pub fn available(&self, requested: Option<&Path>) -> Result<Option<(Slot, Restored)>> {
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
