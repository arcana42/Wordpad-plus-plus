//! Copies that Syncthing makes when two devices change a file at the same
//! time: the older one stays beside it as
//! `Name.sync-conflict-<date>-<time>-<device>.ext`. In the Ditto folder they
//! are taken in, and nothing of either is lost:
//!
//! - of a document: a version in File → Versions;
//! - of a OneNote section: its pages go into the section. A page both changed
//!   gets the other one as a subpage;
//! - of a vault's note, or a OneNote package: a note or package of its own,
//!   named after the first.
//!
//! What was in the copy also stays in the History folder of this computer.
use crate::{
    crypt::{self, Password},
    drafts,
    files::extension,
    history, onenote_write,
    watch::Open,
};
use std::{
    collections::HashSet,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Copy {
    pub file: PathBuf,
    /// The file it is a copy of.
    pub of: PathBuf,
    /// When it was made: 2026-12-26 14.05, as that device's clock had it.
    pub when: String,
}

/// What a file is a copy of, if Syncthing's name for one is on it.
pub fn copy(file: &Path) -> Option<Copy> {
    let name = file.file_name()?.to_str()?;
    let (stem, rest) = name.rsplit_once(".sync-conflict-")?;
    let (mark, ext) = rest.split_at_checked(23)?;
    let digits = |r: std::ops::Range<usize>| mark.get(r).filter(|d| d.bytes().all(|b| b.is_ascii_digit()));
    let (day, time, by) = (digits(0..8)?, digits(9..15)?, mark.get(16..)?);
    let fits = !stem.is_empty()
        && mark.as_bytes()[8] == b'-'
        && mark.as_bytes()[15] == b'-'
        && by.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'))
        && (ext.is_empty() || ext.starts_with('.'));
    fits.then(|| Copy {
        of: file.with_file_name(format!("{stem}{ext}")),
        file: file.to_path_buf(),
        when: format!("{}-{}-{} {}.{}", &day[..4], &day[4..6], &day[6..], &time[..2], &time[2..4]),
    })
}

/// How long a copy waits for the device that made it, in seconds. That is the
/// one whose change it holds, and it takes it in, so that several don't do it
/// at once. A phone never does, so after a while the others do, one after the
/// other.
const WAIT: u64 = 5 * 60;
fn due(copy: &Copy, me: &str) -> bool {
    if crate::sync::made_here(&copy.file) {
        return true;
    }
    let turn = me.bytes().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64)) % 10;
    arrived(&copy.file).is_none_or(|t| t.elapsed().is_ok_and(|d| d.as_secs() >= WAIT + turn * 60))
}
/// When a file came to this computer. Its own time is that of the change.
fn arrived(file: &Path) -> Option<SystemTime> {
    let meta = fs::metadata(file).ok()?;
    #[cfg(windows)]
    return meta.created().ok();
    #[cfg(not(windows))]
    Some(UNIX_EPOCH + std::time::Duration::from_secs(std::os::unix::fs::MetadataExt::ctime(&meta).try_into().ok()?))
}
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// What was said already, copies this device waits for, and copies that are
/// in the version history but couldn't be removed.
#[derive(Default)]
struct Known {
    said: HashSet<String>,
    waiting: HashSet<PathBuf>,
    kept: HashSet<(PathBuf, u64)>,
}
static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);
fn known() -> MutexGuard<'static, Known> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}
/// How long the device that takes a copy in has for it before this one says
/// that there is one.
const QUIET: u64 = 15;

/// Takes in the copies of the open document's files. Returns what to say.
pub fn settle(open: &Open, copies: Vec<Copy>) -> Vec<String> {
    let mut said = taken_elsewhere(&open.path);
    if copies.is_empty() {
        return said;
    }
    let Some(ditto) = crate::sync::ditto() else { return said };
    let inside = |c: &Copy| fs::canonicalize(&c.file).is_ok_and(|f| f.starts_with(&ditto));
    let copies: Vec<Copy> = copies.into_iter().filter(inside).collect();
    if copies.is_empty() {
        return said;
    }
    let me = crate::sync::this_device();
    let (now, later): (Vec<_>, Vec<_>) = copies.into_iter().partition(|c| due(c, &me));
    for c in later {
        let mut known = known();
        if history::applies(&c.of) && c.of == open.path {
            known.waiting.insert(c.file.clone());
        }
        let text = format!("Another device changed \u{201c}{}\u{201d} at the same time. Its version is in the same folder as \u{201c}{}\u{201d} until it is taken in.", name(&c), file_name(&c.file));
        let settled = arrived(&c.file).is_none_or(|t| t.elapsed().is_ok_and(|d| d.as_secs() >= QUIET));
        if settled && known.said.insert(text.clone()) {
            said.push(text);
        }
    }
    said.extend(settle_due(open, now));
    said
}
/// Where the other version of a document is, once another device took it in.
fn taken_elsewhere(doc: &Path) -> Vec<String> {
    let gone: Vec<Copy> = {
        let mut known = known();
        let gone: Vec<Copy> = known.waiting.iter().filter_map(|f| copy(f)).filter(|c| c.of == doc && !c.file.exists()).collect();
        gone.iter().for_each(|c| {
            known.waiting.remove(&c.file);
        });
        gone
    };
    gone.iter().map(|c| {
        // Named the same, with a time after it.
        let stem = file_name(&c.file.with_extension(""));
        let here = history::list(doc).iter().any(|v| file_name(&v.file).starts_with(&stem));
        let place = if here { String::new() } else { crate::sync::done_by(&c.file).map_or_else(|| " on the device that took it in".into(), |by| format!(" on \u{201c}{by}\u{201d}")) };
        format!("Another device changed this document at the same time. Its version is in File > Versions{place}.")
    }).collect()
}
pub fn settle_due(open: &Open, copies: Vec<Copy>) -> Vec<String> {
    let mut said: Vec<String> = vec![];
    for c in copies {
        // One window at a time, and none that is saving.
        let _turn = drafts::turn(&open.path);
        known().waiting.remove(&c.file);
        let Ok(bytes) = fs::read(&c.file) else { continue };
        let done = match extension(&c.of).as_str() {
            "one" => section(&c, &bytes, open.password.as_ref()),
            "onetoc2" => contents(&c, &bytes),
            "onepkg" => beside(&c, &bytes),
            _ if open.path.is_dir() => note(&c, &bytes),
            _ => version(&c, &bytes, open.password.as_ref()),
        };
        match done {
            Ok(s) => said.extend(s.filter(|s| !said.contains(s))),
            Err(why) => {
                // Tried again each time, but said once.
                let text = format!("Another device changed \u{201c}{}\u{201d} at the same time. Its version stays in the same folder as \u{201c}{}\u{201d}: {why}.", name(&c), file_name(&c.file));
                if known().said.insert(text.clone()) {
                    said.push(text);
                }
            }
        }
    }
    said
}

/// What to say when a copy was taken in, if anything. An error is the reason
/// why it stays where it is.
type Done = Result<Option<String>, String>;

/// Removes a copy that was taken in, if it still is what was read.
fn remove(c: &Copy, bytes: &[u8]) -> Result<(), String> {
    match crate::swap::remove_known(&c.file, bytes) {
        Ok(true) => Ok(()),
        Ok(false) => Err("it changed again".into()),
        // Another window or device was faster.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !c.file.exists() => Ok(()),
        Err(e) => Err(format!("it is kept, but can't be removed there ({e})")),
    }
}
/// Keeps what is in a copy in the History folder, once.
fn keep(c: &Copy, bytes: &[u8], password: Option<&Password>) -> Result<(), String> {
    let mut hash = DefaultHasher::new();
    bytes.hash(&mut hash);
    let this = (c.file.clone(), hash.finish());
    if !known().kept.contains(&this) {
        history::keep_other(&c.of, bytes, password, now()).map_err(|e| format!("it can't be added to the versions ({e})"))?;
        known().kept.insert(this);
    }
    Ok(())
}
fn file_name(f: &Path) -> String {
    f.file_name().unwrap_or_default().to_string_lossy().into_owned()
}
fn same(c: &Copy, bytes: &[u8]) -> bool {
    fs::read(&c.of).is_ok_and(|b| b == bytes)
}
fn name(c: &Copy) -> String {
    c.of.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn version(c: &Copy, bytes: &[u8], password: Option<&Password>) -> Done {
    if !same(c, bytes) {
        if !history::applies(&c.of) {
            return Err("this kind of file has no versions".into());
        }
        keep(c, bytes, password)?;
        remove(c, bytes)?;
        return Ok(Some("Another device changed this document at the same time. On this computer, its version is in File > Versions.".into()));
    }
    remove(c, bytes).map(|_| None)
}

/// A OneNote section: page by page.
fn section(c: &Copy, bytes: &[u8], password: Option<&Password>) -> Done {
    if same(c, bytes) {
        return remove(c, bytes).map(|_| None);
    }
    // One of them has no password. That is for the user to see to.
    let main = fs::read(&c.of).map_err(|e| e.to_string())?;
    if crypt::is_note_locked(&main[..]) != crypt::is_note_locked(bytes) {
        return Err("only one of the two has a password".into());
    }
    let settled = onenote_write::merge::settle(&main, bytes, password, &c.when)?;
    keep(c, bytes, None)?;
    if let Some(data) = settled.data {
        // If it changed in the meantime, the next time.
        if !onenote_write::replace_section(&c.of, main, data, password)? {
            return Ok(None);
        }
    }
    remove(c, bytes)?;
    let many = |n: usize| if n == 1 { "a page".into() } else { format!("{n} pages") };
    Ok(match (&settled.both[..], settled.taken) {
        ([], 0) => None,
        ([], n) => Some(format!("Added {} that another device changed at the same time.", many(n))),
        ([one], _) => Some(format!("Two devices changed \u{201c}{one}\u{201d} at the same time. The other version is the page below it.")),
        (all, _) => Some(format!("Two devices changed {} pages at the same time. The other versions are below them.", all.len())),
    })
}

/// A notebook's table of contents: sections that only the copy lists, and
/// that are there, are listed too.
fn contents(c: &Copy, bytes: &[u8]) -> Done {
    if !same(c, bytes) {
        onenote_write::add_listed(&c.of, &c.file)?;
        keep(c, bytes, None)?;
    }
    remove(c, bytes).map(|_| None)
}

/// Gives a copy a name of its own.
fn beside(c: &Copy, bytes: &[u8]) -> Done {
    if same(c, bytes) {
        return remove(c, bytes).map(|_| None);
    }
    let ext = c.of.extension().map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    let stem = format!("{} (other version {})", name(c), c.when);
    let free = (1..100).map(|n| if n == 1 { format!("{stem}{ext}") } else { format!("{stem} {n}{ext}") }).map(|n| c.of.with_file_name(n));
    // Another device can have done the same already.
    for to in free {
        if fs::read(&to).is_ok_and(|b| b == bytes) {
            return remove(c, bytes).map(|_| None);
        }
        if !to.exists() && crate::swap::rename_new(&c.file, &to).map_err(|e| format!("it can't be renamed ({e})"))? {
            let to = to.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            return Ok(Some(format!("Two devices changed \u{201c}{}\u{201d} at the same time. The other version is \u{201c}{to}\u{201d}.", name(c))));
        }
    }
    Err("there are too many already".into())
}

/// A vault's note. One that says nothing the note doesn't goes.
fn note(c: &Copy, bytes: &[u8]) -> Done {
    if extension(&c.of) != "md" {
        return if same(c, bytes) { remove(c, bytes).map(|_| None) } else { Err("only notes are taken in".into()) };
    }
    let main = fs::read(&c.of).map_err(|e| e.to_string())?;
    if has_all(&main, bytes) {
        keep(c, bytes, None)?;
        return remove(c, bytes).map(|_| None);
    }
    beside(c, bytes)
}
/// Whether every line of `other` is in `text`, in the same order. Spaces at the
/// end of a line and empty lines count too: they make line breaks and
/// paragraphs in Markdown.
fn has_all(text: &[u8], other: &[u8]) -> bool {
    let lines = |t: &[u8]| -> Vec<Vec<u8>> { t.split(|b| *b == b'\n').map(|l| l.strip_suffix(b"\r").unwrap_or(l).to_vec()).collect() };
    let (text, mut other) = (lines(text), lines(other));
    // The end of the last line is no line.
    other.pop_if(|l| l.is_empty());
    let mut text = text.iter();
    other.iter().all(|l| text.any(|t| t == l))
}
