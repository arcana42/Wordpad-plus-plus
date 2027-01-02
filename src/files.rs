//! Native file operations.
use std::{
    fs,
    io::{Cursor, Read},
    path::Path,
};
use crate::{crypt::Password, drafts::Stamp, swap::Holds};
use zip::ZipArchive;

const LIMIT: u64 = 64 * 1024 * 1024;
pub type Result<T> = std::result::Result<T, String>;

/// Whether a file is a recording, by its name: false for sound, true for
/// video.
pub fn recording(name: &str) -> Option<bool> {
    match extension(Path::new(name)).as_str() {
        "wma" | "mp3" | "m4a" | "wav" | "aac" | "flac" | "ogg" | "opus" => Some(false),
        "wmv" | "mp4" | "m4v" | "mov" | "avi" | "mkv" | "webm" => Some(true),
        _ => None,
    }
}
pub fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

/// Files kept as plain UTF-8 text: .txt, .md, and anything Wordpad++ has
/// no format of its own for, such as .log, .ini, .csv or no extension.
pub fn is_text(ext: &str) -> bool {
    !matches!(ext, "docx" | "odt" | "rtf" | "pdf" | "one" | "onetoc2" | "onepkg")
}

pub(crate) fn read(path: &Path) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut data))
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > LIMIT {
        return Err("This document exceeds the 64 MiB editor limit.".into());
    }
    Ok(data)
}

pub(crate) fn validate_package(data: &[u8], ext: &str, exported: bool) -> Result<()> {
    let mut zip = ZipArchive::new(Cursor::new(data))
        .map_err(|_| "Invalid or password-protected document.")?;
    let mut size = 0u64;
    for i in 0..zip.len() {
        let item = zip.by_index_raw(i).map_err(|e| e.to_string())?;
        size = size.saturating_add(item.size());
        if size > 4 * LIMIT {
            return Err("The unpacked document exceeds 256 MiB.".into());
        }
    }
    let part = if ext == "odt" {
        "content.xml"
    } else {
        "word/document.xml"
    };
    let xml = zip
        .by_name(part)
        .map_err(|_| format!("Missing {part}. Check the document format."))?;
    if exported {
        let mut header = String::new();
        let mut bytes = vec![];
        xml.take(32768)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        header.push_str(&String::from_utf8_lossy(&bytes));
        if ext == "odt" && !header.contains("office:version=\"1.4\"") {
            return Err("ODF 1.4 validation failed.".into());
        }
        if ext == "docx" && !header.contains("wordprocessingml/2006/main") {
            return Err("The converter did not produce a WordprocessingML document.".into());
        }
    }
    Ok(())
}

#[derive(Debug)]
pub enum Content {
    Rich(Vec<u8>),
    Plain(String),
    Document(crate::odt::Text),
}

/// Opens a document. An encrypted one needs its password: without it the
/// error is `crypt::LOCKED`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn open_with(path: &Path, password: Option<&Password>) -> Result<(Content, Option<Vec<u8>>)> {
    decode(crate::crypt::unlock(read(path)?, password)?, &extension(path))
}
pub(crate) fn decode(data: Vec<u8>, ext: &str) -> Result<(Content, Option<Vec<u8>>)> {
    match ext {
        "docx" | "odt" => {
            let data = if ext == "docx" { crate::docx::standard_names(data)? } else { data };
            validate_package(&data, ext, false)?;
            let doc = if ext == "odt" {
                crate::odt::decode(&data)
            } else {
                crate::docx::decode(&data)
            }?;
            Ok((Content::Document(doc), Some(data)))
        }
        "rtf" if data.starts_with(br"{\rtf") => Ok((Content::Rich(data), None)),
        // Any other file opens as text when it is UTF-8 text.
        _ if is_text(ext) => {
            let not_text = || {
                "This file isn't UTF-8 text, so Wordpad++ can't open it. Wordpad++ opens Word, OpenDocument, rich text and OneNote documents, and any UTF-8 text file, such as .txt, .md or .log.".to_owned()
            };
            let text = String::from_utf8(data).map_err(|_| not_text())?;
            if text.contains('\0') {
                return Err(not_text());
            }
            Ok((
                Content::Plain(text.trim_start_matches('\u{feff}').to_owned()),
                None,
            ))
        }
        _ => Err("Open a valid .docx, .odt, .rtf, OneNote or UTF-8 text file.".into()),
    }
}

/// Saves `content` in format `ext`, whatever the file is called, encrypted
/// when there is a password.
/// Nothing is written if another program has changed the file since it was
/// `was`.
pub fn save_over(path: &Path, ext: &str, content: Content, password: Option<&Password>, was: Stamp) -> Result<Saved> {
    let bytes = match (ext, content) {
        ("pdf", Content::Document(doc)) => {
            let data = crate::pdf::encode(&doc, password)?;
            write_bytes(path, &data)?;
            return Ok(Saved { trouble: None, stamp: crate::drafts::stamp_of(path, &data) });
        },
        ("odt" | "docx", Content::Document(doc)) => {
            let data = if ext == "odt" { crate::odt::encode(&doc) } else { crate::docx::encode(&doc) }?;
            validate_package(&data, ext, true)?;
            data
        }
        ("rtf", Content::Rich(data)) => data,
        (e, Content::Plain(text)) if is_text(e) => text.into_bytes(),
        _ => return Err("Unsupported file extension.".into()),
    };
    write_locked(path, ext, &bytes, password, was)
}
/// Writes a finished package of format `ext`, and returns what `save_over` does.
pub fn write_package(path: &Path, ext: &str, bytes: &[u8], password: Option<&Password>, was: Stamp) -> Result<Saved> {
    validate_package(bytes, ext, false)?;
    write_locked(path, ext, bytes, password, was)
}
fn write_locked(path: &Path, ext: &str, bytes: &[u8], password: Option<&Password>, was: Stamp) -> Result<Saved> {
    // Refuses formats that can't be encrypted, so nothing is ever written
    // readable by mistake.
    let locked = password.map(|p| crate::crypt::lock(bytes, ext, p)).transpose()?;
    let bytes = locked.as_deref().unwrap_or(bytes);
    let _turn = crate::drafts::turn(path);
    // What the version history gets is what is replaced.
    let now = Holds::at(path).map_err(|e| e.to_string())?;
    let kept = crate::history::keep_before(path);
    if differs(path, now, was) {
        return Err(CHANGED.into());
    }
    write_over(path, bytes, now)?;
    Ok(Saved { trouble: (!kept).then_some("Saved. The file's previous version could not be kept in Versions."), stamp: crate::drafts::stamp_of(path, bytes) })
}
/// A document that was written.
#[derive(Debug)]
pub struct Saved {
    /// What went wrong with the version history, to be told.
    pub trouble: Option<&'static str>,
    /// What the file is now. Another program can write it right after, so
    /// this comes from what was written.
    pub stamp: Stamp,
}
const CHANGED: &str = "Another program changed the file while it was being saved, so nothing was written. Save again to choose what to keep.";
/// Replaces a file, or makes it, unless another program writes it in the
/// meantime.
pub(crate) fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    write_over(path, bytes, Holds::at(path).map_err(|e| e.to_string())?)
}
/// Makes a file, if there is none with this name.
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    if replace(path, bytes, Holds::Nothing)? { Ok(()) } else { Err(format!("Another program has just made a file named \u{201c}{}\u{201d}, so nothing was written over it. Save again.", path.file_name().unwrap_or_default().to_string_lossy())) }
}
/// The same where a link must not lead it elsewhere: false if the name is
/// taken, by a link too.
pub(crate) fn make_new(path: &Path, bytes: &[u8]) -> Result<bool> {
    if bytes.len() as u64 > LIMIT {
        return Err("This document exceeds the 64 MiB editor limit.".into());
    }
    crate::swap::make_new(path, bytes).map_err(|e| e.to_string())
}
/// Whether two paths are the same file, however they are written: through a
/// link, with other capitals where those don't count, or with `..`.
pub fn is_same(a: &Path, b: &Path) -> bool {
    a == b || std::fs::canonicalize(a).is_ok_and(|a| std::fs::canonicalize(b).is_ok_and(|b| a == b))
}
/// The same for a file that has to be as it was when it was `was`.
pub(crate) fn write_known(path: &Path, bytes: &[u8], was: Stamp) -> Result<()> {
    let _turn = crate::drafts::turn(path);
    let now = Holds::at(path).map_err(|e| e.to_string())?;
    if differs(path, now, was) {
        return Err(CHANGED.into());
    }
    write_over(path, bytes, now)
}
fn write_over(path: &Path, bytes: &[u8], was: Holds) -> Result<()> {
    if replace(path, bytes, was)? { Ok(()) } else { Err(CHANGED.into()) }
}
/// Replaces a file that holds `was`; false, with nothing written, if it holds
/// something else.
pub(crate) fn replace(path: &Path, bytes: &[u8], was: Holds) -> Result<bool> {
    if bytes.len() as u64 > if bytes.starts_with(b"%PDF") { crate::pdf::object::LIMIT as u64 } else { LIMIT } {
        return Err("This document exceeds the 64 MiB editor limit.".into());
    }
    crate::swap::replace(path, bytes, was).map_err(|e| e.to_string())
}
/// Whether a file, which holds `now`, isn't what it was. Nothing is known of
/// one that wasn't opened.
fn differs(path: &Path, now: Holds, was: Stamp) -> bool {
    match now.stands_for() {
        Some(now) if was.sum != 0 => now != (was.size, was.sum),
        _ => crate::drafts::changed_since(path, was),
    }
}
