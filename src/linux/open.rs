//! Opening and saving by content as well as by extension.
//!
//! On Linux many documents have no extension or a different one (README,
//! notes, .md, .log, .conf) and older text files are often not UTF-8. The
//! Windows build only accepts .docx, .odt, .rtf and UTF-8 .txt; here the
//! format is detected from the bytes, and the detected format is used again
//! when the document is saved to the same file.

use std::io::Cursor;
use std::path::Path;

use crate::crypt::Password;
use crate::files::{self, extension, Content, Result};

/// Formats the editor can write.
pub const FORMATS: [&str; 4] = ["docx", "odt", "rtf", "txt"];

pub fn known(ext: &str) -> bool {
    FORMATS.contains(&ext)
}

/// A file read from disk: a document, or the sections of a OneNote notebook.
pub enum Opened {
    File(Content, Option<Vec<u8>>, String),
    Notebook(Vec<crate::onenote::Section>),
    Vault(crate::obsidian::Opened),
}

/// Reads any file Wordpad++ can open, including OneNote notebooks. An
/// encrypted document needs its password (`crypt::LOCKED` without it).
pub fn open_any(path: &Path, password: Option<&Password>) -> Result<Opened> {
    if let Some(notebook) = crate::onenote::open(path, password) {
        return notebook.map(Opened::Notebook);
    }
    // A vault folder, or a note inside one, opens the whole vault.
    if let Some(vault) = crate::obsidian::open(path) {
        return vault.map(Opened::Vault);
    }
    let data = crate::crypt::unlock(files::read(path)?, password)?;
    sniff(data, &extension(path)).map(|(c, b, k)| Opened::File(c, b, k))
}

pub fn sniff(data: Vec<u8>, ext: &str) -> Result<(Content, Option<Vec<u8>>, String)> {
    let text = |data: Vec<u8>| {
        decode_text(&data).map(|t| (Content::Plain(t), None, "txt".to_owned()))
    };
    if ext == "txt" {
        return text(data);
    }
    if data.starts_with(b"PK\x03\x04") {
        let order = if ext == "odt" { ["odt", "docx"] } else { ["docx", "odt"] };
        let mut first = None;
        for kind in order {
            match files::decode(data.clone(), kind) {
                Ok((content, bytes)) => return Ok((content, bytes, kind.to_owned())),
                Err(e) => {
                    first.get_or_insert(e);
                }
            }
        }
        return Err(match ext {
            "docx" | "odt" => first.unwrap_or_default(),
            _ => "This is a compressed file, not a Word or OpenDocument text document.".into(),
        });
    }
    if data.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]) {
        return Err(compound(&data));
    }
    if data.starts_with(b"%PDF") {
        return Err("This is a PDF. Wordpad++ opens those in a window of their own, not as a document.".into());
    }
    let body = rtf_start(&data);
    if data[body..].starts_with(br"{\rtf") {
        return Ok((Content::Rich(data[body..].to_vec()), None, "rtf".into()));
    }
    if ext == "rtf" && data[body..].starts_with(br"{\") {
        // An RTF fragment without the header, as some converters write.
        let mut whole = br"{\rtf1\ansi\deff0 ".to_vec();
        whole.extend_from_slice(&data[body..]);
        whole.push(b'}');
        return Ok((Content::Rich(whole), None, "rtf".into()));
    }
    match ext {
        // Report the real problem instead of showing the bytes as text.
        "docx" | "odt" => files::decode(data, ext).map(|(c, b)| (c, b, ext.to_owned())),
        "rtf" => Err("This file is not valid Rich Text Format.".into()),
        _ => text(data),
    }
}

/// The format of the file at `path`, whose draft is of format `draft`: by its
/// contents, as when it was opened, whatever its name says.
pub fn kind_of(path: &Path, draft: &str) -> String {
    let ext = extension(path);
    let Ok(data) = files::read(path) else { return if known(&ext) { ext } else { "txt".into() } };
    if ext == "txt" {
        return ext;
    }
    let office = matches!(draft, "docx" | "odt");
    if crate::crypt::is_locked(&data) {
        // Word's are a compound file, and OpenDocument's a package still.
        if data.starts_with(b"PK\x03\x04") { "odt".into() } else { "docx".into() }
    } else if data.starts_with(b"PK\x03\x04") {
        sniff(data, &ext).map_or_else(|_| if known(&ext) { ext } else if office { draft.into() } else { "txt".into() }, |f| f.2)
    } else if data[rtf_start(&data)..].starts_with(br"{\rtf") {
        "rtf".into()
    } else {
        "txt".into()
    }
}

fn rtf_start(data: &[u8]) -> usize {
    let skip = if data.starts_with(b"\xef\xbb\xbf") { 3 } else { 0 };
    skip + data[skip..]
        .iter()
        .take_while(|b| b.is_ascii_whitespace())
        .count()
}

/// Explains why an OLE compound file cannot be opened.
fn compound(data: &[u8]) -> String {
    let streams = cfb::CompoundFile::open(Cursor::new(data)).map(|f| {
        f.walk()
            .map(|e| e.path().to_string_lossy().to_ascii_lowercase())
            .collect::<Vec<_>>()
    });
    let has = |name: &str| {
        streams
            .as_ref()
            .is_ok_and(|s| s.iter().any(|p| p.trim_start_matches('/') == name))
    };
    if has("worddocument") {
        "This is a Word 97–2003 document (.doc), which Wordpad++ cannot open. Open it in LibreOffice Writer or Microsoft Word and save it as .docx or .odt.".into()
    } else {
        "This is an older Microsoft Office file, which Wordpad++ cannot open. Save it as .docx, .odt or .rtf first.".into()
    }
}

/// Decodes UTF-8, UTF-16 with a byte order mark, or Windows-1252 text.
pub fn decode_text(data: &[u8]) -> Result<String> {
    let binary = || {
        "This file does not contain text or a supported document. Wordpad++ opens .docx, .odt, .rtf and text files.".to_owned()
    };
    let text = if let Some(rest) = data.strip_prefix(b"\xef\xbb\xbf") {
        String::from_utf8_lossy(rest).into_owned()
    } else if let Some(rest) = data.strip_prefix(b"\xff\xfe") {
        utf16(rest, u16::from_le_bytes)
    } else if let Some(rest) = data.strip_prefix(b"\xfe\xff") {
        utf16(rest, u16::from_be_bytes)
    } else if let Ok(s) = std::str::from_utf8(data) {
        s.to_owned()
    } else {
        if data.contains(&0) {
            return Err(binary());
        }
        data.iter().map(|&b| windows_1252(b)).collect()
    };
    let control = text
        .chars()
        .filter(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0c' | '\x1b'))
        .count();
    if text.contains('\0') || control * 50 > text.chars().count().max(1) {
        return Err(binary());
    }
    Ok(text)
}

fn utf16(data: &[u8], read: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = data.chunks_exact(2).map(|c| read([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}

fn windows_1252(b: u8) -> char {
    const HIGH: [u16; 32] = [
        0x20ac, 0x81, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160,
        0x2039, 0x0152, 0x8d, 0x017d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022,
        0x2013, 0x2014, 0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x9d, 0x017e, 0x0178,
    ];
    match b {
        0x80..=0x9f => char::from_u32(HIGH[(b - 0x80) as usize] as u32).unwrap_or('\u{fffd}'),
        _ => b as char,
    }
}
