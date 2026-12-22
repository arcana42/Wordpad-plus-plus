//! Version history: earlier copies of each document, kept when it is saved
//! and at auto save checkpoints, so any of them can be opened again.
//!
//! Each document has a folder `History/<md5 of its path>/` beside
//! settings.txt, holding `document.txt` (the document's path) and versions
//! named `<unix milliseconds>-<s|a>.<ext>`: `s` for a save, `a` for auto save.
//! A version is a whole file in a format Wordpad++ opens (an auto save
//! version is the recovery draft, so a .txt document's may be .rtf).
#![cfg_attr(not(windows), allow(dead_code))]
use crate::files::extension;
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
    if cfg!(test) {
        // Tests never touch the user's history.
        return Some(std::env::temp_dir().join(format!("wordpad-history-test-{}", std::process::id())));
    }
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

fn key(doc: &Path) -> String {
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

/// The versions of `doc`, newest first.
pub fn list(doc: &Path) -> Vec<Version> {
    root().map(|r| list_in(&r, doc)).unwrap_or_default()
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
                "s" => false,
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

/// Keeps the file just saved at `doc` as a version.
pub fn record_save(doc: &Path) {
    if let (Some(root), true) = (root(), applies(doc)) {
        if let Ok(bytes) = fs::read(doc) {
            let _ = record_in(&root, doc, &extension(doc), &bytes, false, now());
        }
    }
}

/// Keeps an auto save draft of `doc` (in format `ext`) as a version, at
/// most every five minutes.
pub fn record_auto(doc: &Path, ext: &str, bytes: &[u8]) {
    if let (Some(root), true) = (root(), applies(doc)) {
        let _ = record_in(&root, doc, ext, bytes, true, now());
    }
}

/// Adds a version unless it repeats the newest one. Returns whether it was
/// added.
pub fn record_in(root: &Path, doc: &Path, ext: &str, bytes: &[u8], auto: bool, time: u64) -> std::io::Result<bool> {
    if bytes.is_empty() && ext != "txt" {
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
    let folder = folder_in(root, doc);
    if !folder.is_dir() {
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("document.txt"), doc.to_string_lossy().as_bytes())?;
    }
    // Two versions in the same millisecond get the next free one.
    let mut time = time;
    let name = |t: u64| folder.join(format!("{t}-{}.{ext}", if auto { "a" } else { "s" }));
    while name(time).exists() {
        time += 1;
    }
    let temp = folder.join(format!("{time}.partial"));
    fs::write(&temp, bytes)?;
    let file = name(time);
    fs::rename(&temp, &file)?;
    // Prune from the list already read, with the new version in its place.
    let at = versions.iter().position(|v| v.time < time).unwrap_or(versions.len());
    versions.insert(at, Version { file, time, auto, ext: ext.to_owned(), size: bytes.len() as u64 });
    prune(versions);
    Ok(true)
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

/// "Saved" or "Auto save", and the size, for a version's second line.
pub fn detail(v: &Version) -> String {
    let size = if v.size < 1024 {
        format!("{} bytes", v.size)
    } else if v.size < 1 << 20 {
        format!("{} KB", v.size.div_ceil(1024))
    } else {
        format!("{:.1} MB", v.size as f64 / (1u64 << 20) as f64)
    };
    format!("{} · {size}", if v.auto { "Auto save" } else { "Saved" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{self, Content};

    #[test]
    fn keeps_versions_newest_first_without_repeats() {
        let root = tempfile::TempDir::new().unwrap();
        let docs = tempfile::TempDir::new().unwrap();
        let doc = docs.path().join("Report 漢字.docx");
        fs::write(&doc, b"one").unwrap();
        let r = root.path();
        assert!(record_in(r, &doc, "docx", b"one", false, 1_000).unwrap());
        // The same content again is not a new version.
        assert!(!record_in(r, &doc, "docx", b"one", false, 2_000).unwrap());
        assert!(record_in(r, &doc, "docx", b"two", false, 3_000).unwrap());
        // Auto save: at most every five minutes.
        assert!(record_in(r, &doc, "rtf", b"{\\rtf1 three}", true, 4_000).unwrap());
        assert!(!record_in(r, &doc, "rtf", b"{\\rtf1 four}", true, 4_000 + AUTO_EVERY - 1).unwrap());
        assert!(record_in(r, &doc, "rtf", b"{\\rtf1 four}", true, 4_000 + AUTO_EVERY).unwrap());
        let v = list_in(r, &doc);
        assert_eq!(v.iter().map(|v| (v.time, v.auto)).collect::<Vec<_>>(),
            [(4_000 + AUTO_EVERY, true), (4_000, true), (3_000, false), (1_000, false)]);
        assert_eq!(v[0].ext, "rtf");
        assert_eq!(fs::read(&v[2].file).unwrap(), b"two");
        let folder = v[0].file.parent().unwrap();
        assert_eq!(fs::read_to_string(folder.join("document.txt")).unwrap(), doc.to_string_lossy());
        // Another document has its own history.
        assert!(list_in(r, &docs.path().join("other.docx")).is_empty());
    }

    #[test]
    fn prunes_auto_save_versions_first() {
        let root = tempfile::TempDir::new().unwrap();
        let doc = root.path().join("notes.txt");
        let r = root.path();
        for i in 0..10u64 {
            record_in(r, &doc, "txt", format!("save {i}").as_bytes(), false, i * 10).unwrap();
        }
        for i in 0..KEEP as u64 {
            record_in(r, &doc, "rtf", format!("auto {i}").as_bytes(), true, 1_000 + i * AUTO_EVERY).unwrap();
        }
        let v = list_in(r, &doc);
        assert_eq!(v.len(), KEEP);
        // All ten saves stay; the oldest ten auto versions went.
        assert_eq!(v.iter().filter(|v| !v.auto).count(), 10);
        assert_eq!(v.iter().filter(|v| v.auto).map(|v| v.time).min(), Some(1_000 + 10 * AUTO_EVERY));
    }

    #[test]
    fn opens_versions_and_describes_times() {
        let root = tempfile::TempDir::new().unwrap();
        let doc = root.path().join("server.log");
        record_in(root.path(), &doc, "log", b"09:41 started\n", false, 5).unwrap();
        let v = &list_in(root.path(), &doc)[0];
        let (Content::Plain(text), _) = files::decode(fs::read(&v.file).unwrap(), &v.ext).unwrap() else { panic!() };
        assert_eq!(text, "09:41 started\n");
        assert_eq!(detail(v), "Saved · 14 bytes");
        let w = |year, month, day, hour, minute| When { year, month, day, hour, minute };
        let today = w(2026, 12, 21, 10, 0);
        let yesterday = w(2026, 12, 20, 10, 0);
        assert_eq!(describe(w(2026, 12, 21, 21, 41), today, yesterday), "Today, 9:41 PM");
        assert_eq!(describe(w(2026, 12, 20, 0, 5), today, yesterday), "Yesterday, 12:05 AM");
        assert_eq!(describe(w(2026, 3, 2, 12, 0), today, yesterday), "Mar 2, 12:00 PM");
        assert_eq!(describe(w(2025, 12, 20, 9, 41), today, yesterday), "Dec 20, 2025, 9:41 AM");
        assert!(local(1_766_000_000_000).is_some_and(|w| w.year == 2025));
        let at = |n: &str| root.path().join(n);
        assert!(!applies(&at("a.pdf")) && !applies(&at("a.onepkg")) && applies(&at("a.log")));
        assert!(!applies(Path::new("relative.txt")));
    }
}
