//! Opening and saving by content as well as by extension.
//!
//! On Linux many documents have no extension or a different one (README,
//! notes, .md, .log, .conf) and older text files are often not UTF-8. The
//! Windows build only accepts .docx, .odt, .rtf and UTF-8 .txt; here the
//! format is detected from the bytes, and the detected format is used again
//! when the document is saved to the same file.

use std::io::Cursor;
use std::path::Path;

use crate::files::{self, extension, Content, Result};

/// Formats the editor can write.
pub const FORMATS: [&str; 4] = ["docx", "odt", "rtf", "txt"];

pub fn known(ext: &str) -> bool {
    FORMATS.contains(&ext)
}

/// A file read from disk: a document, or the sections of a OneNote notebook.
pub enum Opened {
    File(Content, Option<Vec<u8>>, String),
    Notebook(Vec<super::onenote::Section>),
}

/// OneNote files: sections, notebook tables of contents and packages.
pub fn is_onenote_path(path: &Path) -> bool {
    matches!(extension(path).as_str(), "one" | "onetoc2" | "onepkg")
}

/// Reads any file Wordpad++ can open, including OneNote notebooks.
pub fn open_any(path: &Path) -> Result<Opened> {
    use super::onenote;
    let ext = extension(path);
    // Notebooks are read with the section files beside them, and packages
    // can be larger than a document, so the parser reads these itself.
    if ext == "onetoc2" || ext == "onepkg" {
        return onenote::import_notebook(path).map(Opened::Notebook);
    }
    // Look at the start of the file first: OneNote sections can be larger
    // than the limit for documents.
    let mut head = [0; 16];
    let start = std::fs::File::open(path)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
        .map_err(|e| e.to_string())?;
    let head = &head[..start];
    if head.starts_with(&onenote::TOC) {
        return onenote::import_notebook(path).map(Opened::Notebook);
    }
    if head.starts_with(&onenote::SECTION) || ext == "one" {
        return onenote::import_section(path).map(Opened::Notebook);
    }
    let data = files::read(path)?;
    sniff(data, &ext).map(|(c, b, k)| Opened::File(c, b, k))
}

/// Reads a document. Returns its content, the original package for
/// preservation, and the format it was read as.
#[cfg(test)]
pub fn open(path: &Path) -> Result<(Content, Option<Vec<u8>>, String)> {
    let data = files::read(path)?;
    sniff(data, &extension(path))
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
        return Err("Wordpad++ can export PDF files but cannot open them.".into());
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
    if has("encryptedpackage") || has("encryptioninfo") {
        "This document is password-protected. Remove the password in the program that created it, then open it again.".into()
    } else if has("worddocument") {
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

/// Saves `content` in format `ext`, whatever the file is called.
pub fn save(path: &Path, ext: &str, content: Content) -> Result<()> {
    if extension(path) == ext || ext == "pdf" {
        return files::save(path, content);
    }
    let bytes = match (ext, content) {
        ("odt", Content::Document(doc)) => {
            let data = crate::odt::encode(&doc)?;
            files::validate_package(&data, "odt", true)?;
            data
        }
        ("docx", Content::Document(doc)) => {
            let data = crate::docx::encode(&doc)?;
            files::validate_package(&data, "docx", true)?;
            data
        }
        ("rtf", Content::Rich(data)) => data,
        ("txt", Content::Plain(text)) => text.into_bytes(),
        _ => return Err("Unsupported file format.".into()),
    };
    files::write_bytes(path, &bytes)
}

/// Writes a preserved package in format `ext`.
pub fn write_package(path: &Path, ext: &str, bytes: &[u8]) -> Result<()> {
    files::validate_package(bytes, ext, false)?;
    files::write_bytes(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(data: &[u8], ext: &str) -> Result<String> {
        sniff(data.to_vec(), ext).map(|v| v.2)
    }

    #[test]
    fn detects_formats() {
        assert_eq!(kind(b"hello\nworld\n", "").unwrap(), "txt");
        assert_eq!(kind(b"# Title\n", "md").unwrap(), "txt");
        assert_eq!(kind(br"{\rtf1 hi}", "doc").unwrap(), "rtf");
        assert_eq!(kind(b"\xef\xbb\xbf  {\\rtf1 hi}", "").unwrap(), "rtf");
        assert_eq!(kind(br"{\rtf1 hi}", "txt").unwrap(), "txt");
        let (c, _, k) = sniff(br"{\pard Hello\par}".to_vec(), "rtf").unwrap();
        assert_eq!(k, "rtf");
        assert!(matches!(c, Content::Rich(d) if d.starts_with(br"{\rtf1")));
        assert!(kind(b"\x00\x01\x02\x03binary", "").is_err());
        assert!(kind(b"%PDF-1.7", "").is_err());
        assert!(kind(b"not rtf", "rtf").is_err());
    }

    #[test]
    fn decodes_legacy_text() {
        assert_eq!(decode_text(b"caf\xe9 \x93q\x94").unwrap(), "café \u{201c}q\u{201d}");
        assert_eq!(decode_text(b"\xff\xfeh\x00i\x00").unwrap(), "hi");
        assert_eq!(decode_text(b"\xfe\xff\x00h\x00i").unwrap(), "hi");
        assert_eq!(decode_text(b"\xef\xbb\xbfok").unwrap(), "ok");
    }

    #[test]
    fn saves_by_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes");
        save(&path, "txt", Content::Plain("abc".into())).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
    }
}
