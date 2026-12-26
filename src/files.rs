//! Native file operations.
use std::{
    fs,
    io::{self, Cursor, Read, Write},
    path::Path,
};
use crate::{crypt::Password, drafts::Stamp};
use tempfile::NamedTempFile;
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
/// when there is a password. Returns whether the version history has what the
/// file held before.
/// Nothing is written if another program has changed the file since it was
/// `was`.
pub fn save_over(path: &Path, ext: &str, content: Content, password: Option<&Password>, was: Stamp) -> Result<bool> {
    let bytes = match (ext, content) {
        ("pdf", Content::Document(doc)) => return write_bytes(path, &crate::pdf::encode(&doc, password)?).map(|_| true),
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
pub fn write_package(path: &Path, ext: &str, bytes: &[u8], password: Option<&Password>, was: Stamp) -> Result<bool> {
    validate_package(bytes, ext, false)?;
    write_locked(path, ext, bytes, password, was)
}
fn write_locked(path: &Path, ext: &str, bytes: &[u8], password: Option<&Password>, was: Stamp) -> Result<bool> {
    // Refuses formats that can't be encrypted, so nothing is ever written
    // readable by mistake.
    let locked = password.map(|p| crate::crypt::lock(bytes, ext, p)).transpose()?;
    let kept = crate::history::keep_before(path);
    // It was the same when saving began, which can be a while ago.
    if crate::drafts::changed_since(path, was) {
        return Err(CHANGED.into());
    }
    write_bytes(path, locked.as_deref().unwrap_or(bytes))?;
    Ok(kept)
}
const CHANGED: &str = "Another program changed the file while it was being saved, so nothing was written. Save again to choose what to keep.";
/// Whether a file can't be replaced only because another window or program has
/// it open. Windows says "access denied" for that, and also for a file that is
/// read-only, which waiting doesn't help.
fn in_use(path: &Path, err: &io::Error) -> bool {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    cfg!(windows)
        && matches!(err.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION))
        && fs::metadata(path).is_ok_and(|m| m.is_file() && !m.permissions().readonly())
}
/// Replaces a file. One that another window or program is reading is waited
/// for, up to two seconds.
pub(crate) fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    if bytes.len() as u64 > LIMIT {
        return Err("This document exceeds the 64 MiB editor limit.".into());
    }
    let written = || fs::metadata(path).and_then(|m| Ok((m.len(), m.modified()?))).ok();
    let was = written();
    // Keep the original intact until the replacement is ready on the same volume.
    let write = || -> io::Result<()> {
        let mut tmp = NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        // Temporary files are private. Give the document the permissions of
        // the file it replaces, or the usual ones for a new document.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path).map_or(0o644, |m| m.permissions().mode() & 0o7777);
            tmp.as_file().set_permissions(fs::Permissions::from_mode(mode))?;
        }
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;
        for wait in 0.. {
            match tmp.persist(path) {
                Ok(_) => break,
                Err(e) if wait < 80 && in_use(path, &e.error) => tmp = e.file,
                Err(e) => return Err(e.error),
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            // The other program can have been writing it.
            if written() != was {
                return Err(io::Error::other(CHANGED));
            }
        }
        Ok(())
    };
    write().map_err(|e| e.to_string())
}
