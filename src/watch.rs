//! Notices when the open document changes on disk, as when Syncthing brings
//! a change from another device, and reads it again. Everything here is done
//! beside the window: it only asks now and then, and shows what was found.
use crate::{
    conflicts::{self, Copy},
    crypt::Password,
    drafts::{self, Stamp},
    files::{extension, Result},
    swap::Holds,
};
use std::{
    cell::{Cell, RefCell},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
    time::{Duration, Instant, UNIX_EPOCH},
};

/// How often the disk is looked at, in milliseconds.
pub const EVERY: u32 = 1000;
/// How often a single document is read again though its file looks the same:
/// not every drive tells when one was written.
const READ_EVERY: Duration = Duration::from_secs(30);

/// The document a window has open.
#[derive(Clone)]
pub struct Open {
    pub path: PathBuf,
    /// What it was when it was read or last saved.
    pub stamp: Stamp,
    pub password: Option<Password>,
}
/// What there is to show.
pub enum Found<T> {
    /// It is as the window has it.
    Nothing,
    /// It was moved or deleted.
    Gone,
    /// Something changed: this is what it holds now.
    Changed(T, Stamp),
    /// Something changed, but it can't be read.
    Unread(String),
}
/// A look at the disk, to tell from the last one whether anything changed.
struct Look<T> {
    found: Option<Found<T>>,
    /// Stands for the files as they were then.
    files: u64,
    /// What became of copies that other devices made.
    said: Vec<String>,
    took: Duration,
    /// What the file of a notebook held, if it was read.
    held: Option<Holds>,
}
pub struct Watch<T> {
    /// The files as the window knows them. None to compare what they hold.
    known: Cell<Option<u64>>,
    /// Counts what the window opened or saved: a look from before is void.
    turn: Cell<u32>,
    #[allow(clippy::type_complexity)]
    worker: RefCell<Option<(u32, JoinHandle<Look<T>>)>>,
    next: Cell<Option<Instant>>,
    /// When a document was last read, or opened.
    read: Cell<Option<Instant>>,
    /// What the file of a notebook held at the last look, and what it held
    /// when the window had all of it.
    held: Cell<Option<Holds>>,
    has: Cell<Option<Holds>>,
}
impl<T> Default for Watch<T> {
    fn default() -> Self {
        Self { known: Cell::default(), turn: Cell::default(), worker: RefCell::default(), next: Cell::default(), read: Cell::default(), held: Cell::default(), has: Cell::default() }
    }
}
impl<T: Send + 'static> Watch<T> {
    /// The window opened or saved something. `files` is what `files` gave
    /// before it was read, if it was.
    pub fn restart(&self, files: Option<u64>) {
        self.known.set(files);
        self.turn.set(self.turn.get().wrapping_add(1));
        self.next.set(None);
        self.held.set(None);
        self.has.set(None);
    }
    /// The window has all of what was just found, and no changes to a page of
    /// it: while the file holds the same there is no need to read it again.
    pub fn has_all(&self) {
        self.has.set(self.held.get());
    }
    /// Call this every so often (`EVERY`), while the window can take changes.
    /// Returns what was found since, and what to say.
    pub fn look(&self, open: Open, read: fn(&Path, Option<&Password>) -> Result<T>) -> Option<(Found<T>, Vec<String>)> {
        if self.worker.borrow().as_ref().is_some_and(|w| !w.1.is_finished()) {
            return None;
        }
        if let Some((turn, worker)) = self.worker.take() {
            let look = worker.join().ok()?;
            // Large notebooks and slow disks are looked at less often.
            self.next.set(Some(Instant::now() + look.took.min(Duration::from_secs(3)) * 20));
            if turn != self.turn.get() {
                // Read before the last save. What was said still counts.
                self.known.set(None);
                return (!look.said.is_empty()).then_some((Found::Nothing, look.said));
            }
            let found = look.found?;
            self.known.set(Some(look.files));
            self.held.set(look.held);
            return (!matches!(found, Found::Nothing) || !look.said.is_empty()).then_some((found, look.said));
        }
        if self.next.get().is_some_and(|t| Instant::now() < t) {
            return None;
        }
        let mut known = self.known.get();
        let read_at = self.read.get().unwrap_or_else(Instant::now);
        if known.is_none() || read_at.elapsed() >= READ_EVERY && single(&open.path) {
            known = None;
            self.read.set(Some(Instant::now()));
        } else {
            self.read.set(Some(read_at));
        }
        let has = self.has.get();
        let worker = thread::spawn(move || look(&open, known, has, read));
        self.worker.replace(Some((self.turn.get(), worker)));
        None
    }
}

fn look<T>(open: &Open, known: Option<u64>, has: Option<Holds>, read: fn(&Path, Option<&Password>) -> Result<T>) -> Look<T> {
    let began = Instant::now();
    let (mut files, copies) = survey(&open.path);
    let said = conflicts::settle(open, copies);
    if !said.is_empty() {
        files = survey(&open.path).0;
    }
    let pause = Duration::from_millis(300);
    let look = |found, held| Look { found, files, said: said.clone(), took: began.elapsed().saturating_sub(pause), held };
    let done = |found| look(Some(found), None);
    if known == Some(files) && said.is_empty() {
        return done(Found::Nothing);
    }
    // Let a change that is being written finish.
    thread::sleep(pause);
    if survey(&open.path).0 != files {
        return look(None, None);
    }
    if !open.path.exists() {
        return done(Found::Gone);
    }
    // A single file tells by what is in it. A notebook's pages are compared
    // by the window, which knows which of them it has changed.
    let now = drafts::stamp(Some(&open.path));
    if now.sum != 0 && now.is(open.stamp) {
        return done(Found::Nothing);
    }
    // One in a single file is only read when that holds something else.
    let held = (crate::onenote::format(&open.path).is_some() && single(&open.path)).then(|| Holds::now(&open.path).ok()).flatten();
    if held.is_some() && held == has {
        return look(Some(Found::Nothing), held);
    }
    match read(&open.path, open.password.as_ref()) {
        Ok(data) => look(Some(Found::Changed(data, now)), held),
        Err(why) => done(Found::Unread(why)),
    }
}

/// Whether a document is one file that a `Stamp` can stand for.
fn single(path: &Path) -> bool {
    !path.is_dir() && extension(path) != "onetoc2"
}
/// Its size, when it was last written, and when anything about it last
/// changed. A program can set the first of the times back, as those that
/// sync or unpack files do, but not the other.
fn marks(p: &Path) -> Option<(u64, u128, i64)> {
    #[cfg(windows)]
    let (m, changed) = {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{FileBasicInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES};
        // Doesn't get in the way of any program that uses it.
        let f = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).share_mode(7).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(p).ok()?;
        let mut info: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
        let told = unsafe { GetFileInformationByHandleEx(f.as_raw_handle() as _, FileBasicInfo, std::ptr::from_mut(&mut info).cast(), size_of::<FILE_BASIC_INFO>() as u32) };
        (f.metadata().ok()?, if told != 0 { info.ChangeTime } else { 0 })
    };
    #[cfg(not(windows))]
    let (m, changed) = {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(p).ok()?;
        let changed = m.ctime().wrapping_mul(1_000_000_000).wrapping_add(m.ctime_nsec());
        (m, changed)
    };
    let time = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    Some((m.len(), time, changed))
}

/// Whether a notebook or vault leaves this out: hidden folders, among them
/// what Syncthing keeps of deleted files, and files on their way.
pub fn left_out(name: &str) -> bool {
    name.starts_with('.') || name.starts_with("~syncthing~") || name == "OneNote_RecycleBin" || name == "node_modules"
}
/// Stands for the files a document is made of, without reading them, and
/// the copies of them that another device's changes made.
pub fn survey(path: &Path) -> (u64, Vec<Copy>) {
    type Marks = Vec<(PathBuf, (u64, u128, i64))>;
    fn note(p: &Path, out: &mut Marks) {
        out.extend(marks(p).map(|m| (p.to_path_buf(), m)));
    }
    fn walk(dir: &Path, depth: usize, budget: &mut usize, wanted: &dyn Fn(&Path) -> bool, out: &mut Marks) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            if *budget == 0 || left_out(&e.file_name().to_string_lossy()) {
                continue;
            }
            *budget -= 1;
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if depth < 12 {
                    walk(&p, depth + 1, budget, wanted, out);
                }
            } else if wanted(&p) {
                note(&p, out);
            }
        }
    }
    let mut files = vec![];
    let mut budget = 50_000;
    if path.is_dir() {
        walk(path, 0, &mut budget, &|_| true, &mut files);
    } else if let (Some(dir), true) = (path.parent(), extension(path) == "onetoc2") {
        walk(dir, 0, &mut budget, &|p| matches!(extension(p).as_str(), "one" | "onetoc2"), &mut files);
    } else {
        note(path, &mut files);
        for e in path.parent().and_then(|d| fs::read_dir(d).ok()).into_iter().flatten().flatten() {
            let p = e.path();
            if conflicts::copy(&p).is_some_and(|c| c.of.file_name() == path.file_name()) {
                note(&p, &mut files);
            }
        }
    }
    files.sort();
    let mut hash = DefaultHasher::new();
    files.hash(&mut hash);
    let copies = files.iter().filter_map(|f| conflicts::copy(&f.0)).filter(|c| c.of.is_file() && conflicts::copy(&c.of).is_none()).collect();
    (hash.finish(), copies)
}

/// What a window says after it took in changes: `pages` of a notebook that
/// are new or different, and the titles of those that also have changes here.
pub fn news(pages: usize, both: &[String], said: &[String]) -> Option<String> {
    let mut parts = said.to_vec();
    if !both.is_empty() {
        let names: Vec<String> = both.iter().take(3).map(|t| format!("\u{201c}{t}\u{201d}")).collect();
        let more = if both.len() > 3 { " and more" } else { "" };
        parts.push(format!("{}{more} changed elsewhere too. Yours stays here; saving asks which to keep.", names.join(", ")));
    }
    if parts.is_empty() && pages > 0 {
        parts.push(if pages == 1 { "Updated a page that changed elsewhere.".into() } else { format!("Updated {pages} pages that changed elsewhere.") });
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}
/// The same for what needs no look at the window.
impl<T> Found<T> {
    pub fn plainly(&self, said: &[String]) -> Option<Option<String>> {
        use crate::crypt::{LOCKED, WRONG};
        Some(match self {
            Self::Nothing => news(0, &[], said),
            Self::Gone => Some(GONE.into()),
            Self::Unread(why) if why == LOCKED || why == WRONG => Some("The file now has another password. Open it again to see it.".into()),
            Self::Unread(why) => Some(format!("The file changed elsewhere, and can't be read now. {why}")),
            Self::Changed(..) => return None,
        })
    }
}
/// The same for a single document.
pub const UPDATED: &str = "Updated with a change made elsewhere.";
pub const BOTH: &str = "This document changed elsewhere too. Yours stays here; saving asks which to keep.";
pub const GONE: &str = "The file was moved or deleted elsewhere. Saving puts it back.";
