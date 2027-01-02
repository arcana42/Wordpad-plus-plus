//! Auto save for PDFs: a copy of unsaved changes that is kept on this computer
//! until they are saved, and comes back after a crash. It follows File > Auto
//! save of the editor, and is made like a saved file: nothing that was deleted
//! is in it, and one of an encrypted PDF is encrypted.
use super::object::Doc;
use crate::{drafts::{self, Slot, Stamp}, files::{extension, Result}};
use std::{fs, io::Write, path::{Path, PathBuf}, thread::JoinHandle};

const MARK: &[u8] = b"Wordpad++ PDF draft 1\n";
pub struct Recovery {
    dir: Option<PathBuf>,
    pub on: bool,
    slot: Option<Slot>,
    worker: Option<JoinHandle<Result<()>>>,
    /// The state of the document that the copy has.
    has: Option<u64>,
    pub failed: bool,
}
impl Recovery {
    pub fn new() -> Self {
        let on = drafts::AutoSave::new().enabled.get();
        Self::at(crate::size_file().map(|p| p.with_file_name("Drafts").join("PDF")), on)
    }
    pub fn at(dir: Option<PathBuf>, on: bool) -> Self {
        Self { dir, on, slot: None, worker: None, has: None, failed: false }
    }
    /// The copy that a window left behind for a file, with what that file was.
    pub fn find(&mut self, path: &Path) -> Option<(Vec<u8>, Stamp)> {
        let path = std::path::absolute(path).ok()?;
        let mut all: Vec<_> = fs::read_dir(self.dir.as_ref()?).ok()?.flatten().map(|e| e.path()).filter(|p| extension(p) == "draft").collect();
        all.sort_by_cached_key(|p| std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok()));
        for file in all {
            // One that is in use belongs to another window.
            let Ok(slot) = Slot::claim(file) else { continue };
            let Some((stamp, of, data)) = fs::read(&slot.path).ok().and_then(parse) else { continue };
            if of == path {
                self.slot = Some(slot);
                return Some((data, stamp));
            }
        }
        None
    }
    /// The copy that was found, which nothing else touches as long as this is
    /// kept, and back.
    pub fn take(&mut self) -> Option<Slot> {
        self.slot.take()
    }
    pub fn put(&mut self, slot: Option<Slot>) {
        self.slot = slot;
    }
    /// Leaves the copy that was found for a later time.
    pub fn leave(&mut self) {
        self.slot = None;
    }
    /// Keeps the document as it is now, unless that is kept already or being
    /// written. True if something about it has to be shown.
    /// `anew` is how it will be saved (`View::anew`).
    pub fn keep(&mut self, doc: &Doc, anew: bool, order: u64, path: &Path, stamp: Stamp, wait: bool) -> bool {
        let was = self.failed;
        if self.worker.as_ref().is_some_and(|w| w.is_finished() || wait) {
            self.failed = !matches!(self.worker.take().map(JoinHandle::join), Some(Ok(Ok(()))));
            if self.failed {
                self.has = None;
            }
        }
        if self.on && self.worker.is_none() && self.has != Some(order) {
            match self.start(doc, anew, path, stamp) {
                Ok(worker) => {
                    self.has = Some(order);
                    self.worker = Some(worker);
                    if wait {
                        self.failed = !matches!(self.worker.take().map(JoinHandle::join), Some(Ok(Ok(()))));
                        if self.failed {
                            // So it is tried again.
                            self.has = None;
                        }
                    }
                }
                Err(_) => self.failed = true,
            }
        }
        self.failed != was
    }
    fn start(&mut self, doc: &Doc, anew: bool, path: &Path, stamp: Stamp) -> Result<JoinHandle<Result<()>>> {
        let dir = self.dir.as_ref().ok_or("Local storage is unavailable.")?;
        if self.slot.is_none() {
            self.slot = Some(Slot::new(dir)?);
        }
        let (doc, dir) = (doc.clone(), dir.clone());
        let to = self.slot.as_ref().map(|s| s.path.clone()).unwrap_or_default();
        let path = drafts::path_units(&std::path::absolute(path).map_err(|e| e.to_string())?);
        std::thread::Builder::new().name("draft".into()).spawn(move || {
            let mut out = MARK.to_vec();
            [stamp.time, stamp.size, stamp.sum, path.len() as u64].iter().for_each(|n| out.extend_from_slice(&n.to_le_bytes()));
            path.iter().for_each(|u| out.extend_from_slice(&u.to_le_bytes()));
            out.extend(if anew { doc.copied()? } else { doc.kept()? }.0);
            // Only this user can read it, and it is there whole or not at all.
            let fail = |e: std::io::Error| e.to_string();
            let mut file = tempfile::NamedTempFile::new_in(dir).map_err(fail)?;
            file.write_all(&out).map_err(fail)?;
            file.as_file().sync_all().map_err(fail)?;
            file.persist(to).map_err(|e| e.to_string())?;
            Ok(())
        }).map_err(|e| e.to_string())
    }
    /// The changes are saved, or not wanted.
    pub fn clear(&mut self) {
        drop(self.worker.take().map(JoinHandle::join));
        if let Some(slot) = self.slot.take() {
            if fs::remove_file(&slot.path).is_err() {
                // An empty one is nobody's.
                let _ = fs::write(&slot.path, b"");
            }
        }
        (self.has, self.failed) = (None, false);
    }
}
fn parse(data: Vec<u8>) -> Option<(Stamp, PathBuf, Vec<u8>)> {
    let rest = data.strip_prefix(MARK)?;
    let n = |i: usize| Some(u64::from_le_bytes(rest.get(i * 8..i * 8 + 8)?.try_into().ok()?));
    let stamp = Stamp { time: n(0)?, size: n(1)?, sum: n(2)? };
    let end = usize::try_from(n(3)?).ok()?.checked_mul(2)?.checked_add(32)?;
    let units: Vec<u16> = rest.get(32..end)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some((stamp, drafts::path_from_units(&units), rest[end..].to_vec()))
}
