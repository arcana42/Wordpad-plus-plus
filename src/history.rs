//! Version history: earlier copies of each document, kept when it is saved
//! and at auto save checkpoints, so any of them can be opened again.
//!
//! Each document has a folder `History/<md5 of its path>/` beside
//! settings.txt, holding `document.txt` (the document's path) and versions
//! named `<unix milliseconds>-<s|a|c>.<ext>`: `s` for a save, `a` for auto save,
//! `c` for what another device had when two changed the document at once.
//! A version is a whole file in a format Wordpad++ opens (an auto save
//! version is the recovery draft, so a .txt document's may be .rtf).
#![cfg_attr(not(windows), allow(dead_code))]
use crate::{
    crypt::{self, Password},
    files::extension,
};
use md5::{Digest, Md5};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Versions kept per document; the oldest auto save versions go first.
pub const KEEP: usize = 100;
/// Bytes kept per document, at most (the newest version is always kept).
const KEEP_BYTES: u64 = 256 << 20;
/// Auto save adds a version at most this often (milliseconds).
const AUTO_EVERY: u64 = 5 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub file: PathBuf,
    /// When it was kept, in milliseconds since 1970 (UTC).
    pub time: u64,
    /// Kept by auto save rather than a save.
    pub auto: bool,
    /// The format of the copy.
    pub ext: String,
    pub size: u64,
}

/// The folder all histories live in.
pub fn root() -> Option<PathBuf> {
    crate::size_file().map(|p| p.with_file_name("History"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// Whether versions of this file are kept: single documents in a format
/// Wordpad++ opens. Notebooks, vaults and PDF exports have none.
pub fn applies(doc: &Path) -> bool {
    let ext = extension(doc);
    !matches!(ext.as_str(), "pdf" | "one" | "onetoc2" | "onepkg" | "vault")
        && doc.is_absolute()
        && !doc.is_dir()
}

pub fn key(doc: &Path) -> String {
    let doc = fs::canonicalize(doc).unwrap_or_else(|_| doc.to_owned());
    let mut name = doc.to_string_lossy().into_owned();
    if cfg!(windows) {
        name = name.to_lowercase();
    }
    Md5::digest(name.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn folder_in(root: &Path, doc: &Path) -> PathBuf {
    root.join(key(doc))
}

/// The versions of `doc`, newest first. In Ditto, also those that another
/// device had and that were taken in elsewhere: when that device removes its
/// copy, Syncthing keeps it here.
pub fn list(doc: &Path) -> Vec<Version> {
    let mut all = root().map(|r| list_in(&r, doc)).unwrap_or_default();
    let is = |v: &Version, bytes: &[u8]| v.size == bytes.len() as u64 && fs::read(&v.file).is_ok_and(|b| b == bytes);
    for v in elsewhere(doc).unwrap_or_default() {
        if fs::read(&v.file).is_ok_and(|b| !all.iter().any(|w| is(w, &b))) {
            all.push(v);
        }
    }
    all.sort_by(|a, b| b.time.cmp(&a.time).then(a.auto.cmp(&b.auto)));
    all
}
fn elsewhere(doc: &Path) -> Option<Vec<Version>> {
    let doc = fs::canonicalize(doc).ok()?;
    let ditto = crate::sync::ditto()?;
    let kept = ditto.join(".stversions").join(doc.parent()?.strip_prefix(&ditto).ok()?);
    let versions = fs::read_dir(kept).ok()?.flatten().filter_map(|e| {
        let file = e.path();
        // Named after the copy, with the time it was kept: `a~20261226-140500.txt`.
        let (stem, ext) = (file.file_stem()?.to_str()?, file.extension().map_or_else(String::new, |x| format!(".{}", x.to_string_lossy())));
        let stem = stem.rsplit_once('~').filter(|(_, t)| t.len() == 15 && t.bytes().all(|b| b.is_ascii_digit() || b == b'-')).map_or(stem, |s| s.0);
        let copy = crate::conflicts::copy(&doc.with_file_name(format!("{stem}{ext}")))?;
        let meta = e.metadata().ok()?;
        let time = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
        (copy.of == doc).then(|| Version { time, auto: false, ext: extension(&doc), size: meta.len(), file })
    });
    Some(versions.collect())
}

pub fn list_in(root: &Path, doc: &Path) -> Vec<Version> {
    let Ok(entries) = fs::read_dir(folder_in(root, doc)) else {
        return Vec::new();
    };
    let mut out: Vec<Version> = entries
        .flatten()
        .filter_map(|e| {
            let file = e.path();
            let name = file.file_name()?.to_str()?.to_owned();
            let (stem, ext) = name.split_once('.')?;
            let (time, kind) = stem.split_once('-')?;
            let auto = match kind {
                "a" => true,
                "s" | "c" => false,
                _ => return None,
            };
            Some(Version {
                time: time.parse().ok()?,
                auto,
                ext: ext.to_owned(),
                size: e.metadata().ok()?.len(),
                file,
            })
        })
        .collect();
    out.sort_by(|a, b| b.time.cmp(&a.time).then(a.auto.cmp(&b.auto)));
    out
}

/// Keeps the file just saved at `doc` as a version. With a password, the
/// versions from before the document was encrypted are encrypted too. Returns
/// what went wrong with that, to be told.
pub fn record_save(doc: &Path, password: Option<&Password>) -> Option<&'static str> {
    if !applies(doc) {
        return None;
    }
    let Some(root) = root() else { return Some(NOT_KEPT) };
    record_save_in(&root, doc, password, now())
}
pub fn record_save_in(root: &Path, doc: &Path, password: Option<&Password>, now: u64) -> Option<&'static str> {
    let kept = fs::read(doc).is_ok_and(|bytes| record_in(root, doc, &extension(doc), &bytes, false, now).is_ok());
    if password.is_some_and(|p| !protect(root, doc, p)) {
        return Some(OPEN_VERSIONS);
    }
    (!kept).then_some(NOT_KEPT)
}
const NOT_KEPT: &str = "Saved. But this version could not be added to Versions.";
pub const OPEN_VERSIONS: &str = "Saved, but some earlier versions of this document couldn't be encrypted. They are tried again at the next save.";

/// Keeps what the file at `doc` holds before it is saved over, unless that
/// is the last version saved here: the first save of a document made
/// elsewhere, or of one another program changed, replaces something no
/// version has. False if it could not be kept.
pub fn keep_before(doc: &Path) -> bool {
    if !applies(doc) {
        return true;
    }
    let meta = match fs::metadata(doc) {
        Ok(meta) => meta,
        // There is nothing to keep.
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    };
    let Some(root) = root() else { return false };
    if meta.len() > KEEP_BYTES {
        return false;
    }
    let Ok(bytes) = fs::read(doc) else { return false };
    keep_before_in(&root, doc, &bytes, meta.modified().ok(), now()).is_ok()
}
fn keep_before_in(root: &Path, doc: &Path, bytes: &[u8], written: Option<SystemTime>, now: u64) -> std::io::Result<()> {
    let versions = list_in(root, doc);
    if versions.iter().find(|v| !v.auto).is_some_and(|v| v.size == bytes.len() as u64 && fs::read(&v.file).is_ok_and(|b| b == bytes)) {
        return Ok(());
    }
    // It dates from when it was written, after the versions there are.
    let written = written.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(now, |d| d.as_millis() as u64);
    let time = written.max(versions.first().map_or(0, |v| v.time + 1)).min(now);
    record_in(root, doc, &extension(doc), bytes, false, time).map(|_| ())
}

/// Keeps a copy of a OneNote file about to be saved over: saving it again
/// drops what Wordpad++ doesn't show, such as recordings. The copies have no
/// list in the File menu. None is kept that would leave a notebook readable
/// after it gets a password.
pub fn keep_copy(file: &Path, password: Option<&Password>) {
    let Some(root) = root() else { return };
    let kept = |f: &Path| password.is_none() || fs::File::open(f).is_ok_and(crypt::is_note_locked);
    for v in list_in(&root, file).iter().filter(|v| !kept(&v.file)) {
        let _ = fs::remove_file(&v.file);
    }
    if kept(file) {
        if let Ok(bytes) = fs::read(file) {
            let _ = record_in(&root, file, &extension(file), &bytes, false, now());
        }
    }
}

/// Encrypts the versions of `doc` that anyone could read. False if one
/// couldn't be.
fn protect(root: &Path, doc: &Path, password: &Password) -> bool {
    let mut all = true;
    let _alone = alone(&folder_in(root, doc));
    for v in list_in(root, doc) {
        if fs::File::open(&v.file).is_ok_and(crypt::is_locked_in) {
            continue;
        }
        let locked = fs::read(&v.file).map_err(|e| e.to_string()).and_then(|b| crypt::lock_copy(&b, &v.ext, password));
        let done = locked.is_ok_and(|bytes| v.file.parent().is_some_and(|dir| private(dir, &bytes).is_ok_and(|temp| temp.persist(&v.file).is_ok())));
        all &= done;
    }
    all
}

/// Keeps what another device made of `doc` at the same time, and looks that
/// it is there. With a password it is encrypted before it is written.
pub fn keep_other(doc: &Path, bytes: &[u8], password: Option<&Password>, time: u64) -> std::result::Result<(), String> {
    let root = root().ok_or("the settings folder can't be found")?;
    if bytes.len() as u64 > KEEP_BYTES {
        return Err(format!("it is larger than {} MB", KEEP_BYTES >> 20));
    }
    let ext = extension(doc);
    let locked = match password {
        Some(p) if !crypt::is_locked_in(std::io::Cursor::new(bytes)) => Some(crypt::lock_copy(bytes, &ext, p)?),
        _ => None,
    };
    let bytes = locked.as_deref().unwrap_or(bytes);
    record(&root, doc, &ext, bytes, 'c', time).map_err(|e| e.to_string())?;
    let there = |v: &Version| v.size == bytes.len() as u64 && fs::read(&v.file).is_ok_and(|b| b == bytes);
    if list_in(&root, doc).iter().any(there) { Ok(()) } else { Err("it couldn't be written".into()) }
}

/// Keeps an auto save draft of `doc` (in format `ext`) as a version, at
/// most every five minutes.
pub fn record_auto(doc: &Path, ext: &str, bytes: &[u8]) {
    if let (Some(root), true) = (root(), applies(doc)) {
        let _ = record_in(&root, doc, ext, bytes, true, now());
    }
}

/// Whether these contents may be kept as a version of `doc`. Not where anyone
/// could read them and the document has a password: they are from before that,
/// and come only now. An error if it can't be told how the document is.
fn may_keep(doc: &Path, bytes: &[u8], auto: bool) -> std::io::Result<bool> {
    fn locked(doc: &Path, mut file: impl std::io::Read + std::io::Seek) -> std::io::Result<bool> {
        // An error in reading it isn't a no.
        std::io::Read::read(&mut file, &mut [0; 8])?;
        file.rewind()?;
        Ok(if matches!(extension(doc).as_str(), "one" | "onepkg") { crypt::is_note_locked(file) } else { crypt::is_locked_in(file) })
    }
    if locked(doc, std::io::Cursor::new(bytes))? {
        return Ok(true);
    }
    for wait in 0.. {
        match fs::File::open(doc).and_then(|f| locked(doc, f)) {
            Ok(locked) => return Ok(!locked),
            // What was saved can be gone again. A draft waits until it is back.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(!auto),
            Err(e) if wait >= 20 => return Err(e),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(25)),
        }
    }
    unreachable!()
}
#[cfg(test)]
thread_local! {
    /// Happens right before a version gets its name, for a test.
    pub static BEFORE_KEPT: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

/// Adds a version unless it repeats the newest one. Returns whether it was
/// added.
pub fn record_in(root: &Path, doc: &Path, ext: &str, bytes: &[u8], auto: bool, time: u64) -> std::io::Result<bool> {
    record(root, doc, ext, bytes, if auto { 'a' } else { 's' }, time)
}
fn record(root: &Path, doc: &Path, ext: &str, bytes: &[u8], kind: char, time: u64) -> std::io::Result<bool> {
    let auto = kind == 'a';
    if bytes.is_empty() && !crate::files::is_text(ext) {
        return Ok(false);
    }
    let folder = folder_in(root, doc);
    fs::create_dir_all(root)?;
    // The documents in it can be private.
    #[cfg(unix)]
    let _ = fs::set_permissions(root, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    if !folder.is_dir() {
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("document.txt"), doc.to_string_lossy().as_bytes())?;
    }
    let _alone = alone(&folder);
    if !may_keep(doc, bytes, auto)? {
        return Ok(false);
    }
    let mut versions = list_in(root, doc);
    if auto && versions.iter().any(|v| v.auto && v.time <= time && time - v.time < AUTO_EVERY) {
        return Ok(false);
    }
    if let Some(newest) = versions.first() {
        if newest.size == bytes.len() as u64 && fs::read(&newest.file).is_ok_and(|b| b == bytes) {
            return Ok(false);
        }
    }
    #[cfg(test)]
    if let Some(f) = BEFORE_KEPT.take() {
        f();
    }
    // Two versions in the same millisecond get the next free one.
    let mut time = time;
    let name = |t: u64| folder.join(format!("{t}-{kind}.{ext}"));
    let mut temp = private(&folder, bytes)?;
    while let Err(e) = temp.persist_noclobber(name(time)) {
        if e.error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e.error);
        }
        (temp, time) = (e.path, time + 1);
    }
    let file = name(time);
    // The document can have got its password in the meantime, and its versions
    // with it, before this one was there. So this is looked at once more: one
    // of the two sees the other, also where nothing can be locked.
    let still = may_keep(doc, bytes, auto);
    if !matches!(still, Ok(true)) {
        if fs::read(&file).is_ok_and(|now| now == bytes) {
            fs::remove_file(&file)?;
        }
        return still;
    }
    // Prune from the list already read, with the new version in its place.
    let at = versions.iter().position(|v| v.time < time).unwrap_or(versions.len());
    versions.insert(at, Version { file, time, auto, ext: ext.to_owned(), size: bytes.len() as u64 });
    prune(versions);
    Ok(true)
}

/// Writes a file that only this user can read, with a name that no other one
/// has. It is gone again if it doesn't get its own name.
fn private(dir: &Path, bytes: &[u8]) -> std::io::Result<tempfile::TempPath> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut file, bytes)?;
    Ok(file.into_temp_path())
}
/// Waits until no other window or thread changes the versions in `folder`.
/// After two seconds it goes on without that.
fn alone(folder: &Path) -> Option<fs::File> {
    let lock = folder.join("lock");
    for _ in 0..80 {
        if !folder.is_dir() {
            return None;
        }
        let lease = crate::drafts::lease(&lock);
        if lease.is_some() {
            return lease;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    None
}

/// Removes the oldest of `versions` (newest first) past the limits: auto
/// save versions first. The newest always stays.
fn prune(mut versions: Vec<Version>) {
    let mut total: u64 = versions.iter().map(|v| v.size).sum();
    while versions.len() > KEEP || (total > KEEP_BYTES && versions.len() > 1) {
        let i = versions
            .iter()
            .rposition(|v| v.auto)
            .filter(|&i| i > 0)
            .unwrap_or(versions.len() - 1);
        let v = versions.remove(i);
        total -= v.size;
        let _ = fs::remove_file(&v.file);
    }
}

/// Local date and time parts: year, month (1-12), day, hour, minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct When {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

#[cfg(windows)]
pub fn local(ms: u64) -> Option<When> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    // FILETIME counts 100 ns from 1601.
    let t = (ms + 11_644_473_600_000) * 10_000;
    let ft = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut loc: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut loc) == 0
        {
            return None;
        }
        Some(When {
            year: loc.wYear as i32,
            month: loc.wMonth as u32,
            day: loc.wDay as u32,
            hour: loc.wHour as u32,
            minute: loc.wMinute as u32,
        })
    }
}

#[cfg(not(windows))]
pub fn local(ms: u64) -> Option<When> {
    let t = gtk::glib::DateTime::from_unix_local((ms / 1000) as i64).ok()?;
    Some(When {
        year: t.year(),
        month: t.month() as u32,
        day: t.day_of_month() as u32,
        hour: t.hour() as u32,
        minute: t.minute() as u32,
    })
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn clock(w: When) -> String {
    let h = match w.hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{h}:{:02} {}", w.minute, if w.hour < 12 { "AM" } else { "PM" })
}

/// A short date and time such as "Today, 9:41 PM", "Yesterday, 8:05 AM",
/// "Dec 20, 9:41 PM" or "Dec 20, 2025, 9:41 PM".
pub fn describe(when: When, today: When, yesterday: When) -> String {
    let same = |a: When, b: When| (a.year, a.month, a.day) == (b.year, b.month, b.day);
    let month = MONTHS[(when.month.clamp(1, 12) - 1) as usize];
    if same(when, today) {
        format!("Today, {}", clock(when))
    } else if same(when, yesterday) {
        format!("Yesterday, {}", clock(when))
    } else if when.year == today.year {
        format!("{month} {}, {}", when.day, clock(when))
    } else {
        format!("{month} {}, {}, {}", when.day, when.year, clock(when))
    }
}

/// When a version was kept, in local time ("Today, 9:41 PM").
pub fn when(v: &Version) -> String {
    let now = now();
    match (local(v.time), local(now), local(now.saturating_sub(86_400_000))) {
        (Some(w), Some(t), Some(y)) => describe(w, t, y),
        _ => String::new(),
    }
}

/// The date for a window title: "Dec 20, 9:41 PM".
pub fn title_date(v: &Version) -> String {
    let now = now();
    match (local(v.time), local(now)) {
        (Some(w), Some(t)) => {
            let month = MONTHS[(w.month.clamp(1, 12) - 1) as usize];
            if w.year == t.year {
                format!("{month} {}, {}", w.day, clock(w))
            } else {
                format!("{month} {}, {}, {}", w.day, w.year, clock(w))
            }
        }
        _ => String::new(),
    }
}

/// How the Versions list shows a page's version in a OneNote file: when it
/// was written, and by whom.
pub fn page_row(v: &crate::onenote_write::merge::PageVersion) -> (String, String) {
    let time = Version { file: PathBuf::new(), time: v.time, auto: false, ext: "one".into(), size: 0 };
    let by = if v.author.is_empty() { "Page version".into() } else { format!("By {}", v.author) };
    (when(&time), by)
}
/// "Saved", "Auto save" or "From another device", and the size, for a version's second line.
pub fn detail(v: &Version) -> String {
    let size = if v.size < 1024 {
        format!("{} bytes", v.size)
    } else if v.size < 1 << 20 {
        format!("{} KB", v.size.div_ceil(1024))
    } else {
        format!("{:.1} MB", v.size as f64 / (1u64 << 20) as f64)
    };
    let other = v.file.file_stem().is_some_and(|n| n.to_string_lossy().ends_with("-c") || n.to_string_lossy().contains(".sync-conflict-"));
    format!("{} · {size}", if v.auto { "Auto save" } else if other { "From another device" } else { "Saved" })
}
