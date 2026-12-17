//! Local recovery only. A window owns one draft and never writes its original
//! document until the user explicitly saves. Each checkpoint replaces the
//! preceding one atomically, after the new data has reached disk. The draft
//! format matches the Windows version.
use crate::{
    docx,
    files::{self, extension, Content, Result},
    odt, preserve,
};
use std::{
    cell::{Cell, RefCell},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    sync::Arc,
    thread::JoinHandle,
    time::SystemTime,
};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

pub const INTERVAL: u32 = 3;
const MAX: u64 = 64 * 1024 * 1024;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Stamp {
    time: u64,
    size: u64,
}
pub fn stamp(path: Option<&Path>) -> Stamp {
    let Some(meta) = path.and_then(|p| p.metadata().ok()) else {
        return Stamp::default();
    };
    Stamp {
        time: (meta.mtime() as u64).wrapping_mul(1_000_000_000) + meta.mtime_nsec() as u64,
        size: meta.size(),
    }
}

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}
const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;

// Lock a companion file because replacing the draft itself changes its file
// identity. The kernel releases the lock when the process ends.
pub struct Slot {
    pub path: PathBuf,
    lease: File,
}
impl Slot {
    fn claim(path: PathBuf) -> std::io::Result<Self> {
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path.with_extension("lock"))?;
        if unsafe { flock(lease.as_raw_fd(), LOCK_EX | LOCK_NB) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self { path, lease })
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
impl Drop for Slot {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path.with_extension("lock"));
        let _ = &self.lease;
    }
}

pub struct Snapshot {
    pub path: Option<PathBuf>,
    pub stamp: Stamp,
    pub selection: (i32, i32),
    pub data: Content,
    pub source: Option<Arc<preserve::Source>>,
    /// A OneNote notebook or Obsidian vault, kept whole with its tabs.
    pub notebook: Option<Vec<crate::onenote::Section>>,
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
}
impl Snapshot {
    pub fn write(self, target: &Path) -> Result<()> {
        let mut original = self.stamp;
        let (ext, bytes) = match self.data {
            _ if self.notebook.is_some() => {
                ("onepkg", crate::onenote_write::draft_package_bytes(self.notebook.as_deref().unwrap_or_default())?)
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
        if let Some(p) = self.path.as_ref().and_then(|p| p.to_str()) {
            meta.extend(p.encode_utf16().flat_map(u16::to_le_bytes));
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
    let selection = (
        i32::from_le_bytes(meta[16..20].try_into().unwrap()).max(0),
        i32::from_le_bytes(meta[20..24].try_into().unwrap()).max(0),
    );
    let units: Vec<_> = meta[24..]
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    let original = (!units.is_empty()).then(|| PathBuf::from(String::from_utf16_lossy(&units)));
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
    pub slot: RefCell<Option<Slot>>,
    pub stamp: Cell<Stamp>,
    pub pending: Cell<bool>,
    pub worker: RefCell<Option<JoinHandle<Result<()>>>>,
    pub failed: Cell<bool>,
}
impl AutoSave {
    pub fn new() -> Self {
        Self::at(if cfg!(test) {
            None
        } else {
            crate::size_file().map(|p| p.with_file_name("Drafts"))
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drafts_round_trip_and_lock() {
        let dir = tempfile::tempdir().unwrap();
        let state = AutoSave::at(Some(dir.path().to_path_buf()));
        assert!(state.enabled.get());
        let target = state.ensure_slot().unwrap();
        let doc = crate::structure::sample();
        let original = dir.path().join("Field notes.odt");
        Snapshot {
            path: Some(original.clone()),
            stamp: Stamp::default(),
            selection: (3, 7),
            data: Content::Document(doc),
            source: None,
            notebook: None,
        }
        .write(&target)
        .unwrap();
        // The window that owns the draft keeps it locked.
        let other = AutoSave::at(Some(dir.path().to_path_buf()));
        assert!(other.available(None).unwrap().is_none());
        drop(state.slot.take());
        let (_slot, restored) = other.available(None).unwrap().unwrap();
        assert_eq!(restored.selection, (3, 7));
        assert_eq!(restored.original.as_deref(), Some(original.as_path()));
        assert_eq!(restored.ext, "odt");
        assert!(matches!(restored.content, Content::Document(_)));
        other.set_enabled(false).unwrap();
        assert!(!AutoSave::at(Some(dir.path().to_path_buf())).enabled.get());
    }

    /// A draft of a notebook keeps its sections, pages and placed pictures.
    #[test]
    fn notebook_drafts_keep_their_tabs() {
        use crate::onenote::{Page, Section};
        use crate::odt::{Block, Paragraph};
        let dir = tempfile::tempdir().unwrap();
        let state = AutoSave::at(Some(dir.path().to_path_buf()));
        let target = state.ensure_slot().unwrap();
        let para = |t: &str| {
            let mut p = Paragraph::default();
            p.runs.push((Default::default(), t.into()));
            p
        };
        let mut placed = para("With a picture");
        let mut pic = crate::linux::canvas::picture(crate::onenote_write::tests::png(), false).unwrap();
        pic.at = Some((2880, 1440));
        placed.extra.images.push(pic);
        let notebook = vec![
            Section { name: "Work".into(), color: Some(0x91BAAE), pages: vec![
                Page { title: "One".into(), level: 1, blocks: vec![Block::Para(para("First page"))] },
                Page { title: "Two".into(), level: 1, blocks: vec![Block::Para(placed)] },
            ] },
            Section { name: "Home".into(), color: None, pages: vec![Page { title: "Three".into(), level: 1, blocks: vec![Block::Para(para("Third page"))] }] },
        ];
        let original = dir.path().join("Notes.onetoc2");
        Snapshot {
            path: Some(original.clone()),
            stamp: Stamp::default(),
            selection: (0, 0),
            data: Content::Plain(String::new()),
            source: None,
            notebook: Some(notebook),
        }
        .write(&target)
        .unwrap();
        drop(state.slot.take());
        let other = AutoSave::at(Some(dir.path().to_path_buf()));
        let (_slot, restored) = other.available(None).unwrap().unwrap();
        assert_eq!(restored.original.as_deref(), Some(original.as_path()));
        let back = restored.notebook.expect("a notebook");
        assert_eq!(back.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Work", "Home"]);
        assert_eq!(back[0].pages.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
        let placed: Vec<_> = back[0].pages[1].blocks.iter().filter_map(|b| match b {
            Block::Para(p) => Some(p.extra.images.iter().filter_map(|p| p.at)),
            _ => None,
        }).flatten().collect();
        assert_eq!(placed, [(2880, 1440)]);
    }
}
