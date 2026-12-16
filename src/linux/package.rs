//! Embedded files. A copy of a file is stored as an OLE "Package" object in a
//! compound file, the same data Windows Rich Edit produces, so DOCX, ODT and
//! RTF documents written here carry it for Word, LibreOffice and WordPad.
use crate::{
    files::{self, Result},
    odt::Attachment,
};
use std::{
    io::{Cursor, Read, Write},
    path::Path,
};

const PACKAGE: u128 = 0x0003000c_0000_0000_c000_000000000046;

/// OLE 1 native data of a package: the file name and its bytes. Non-ASCII
/// characters in the name become underscores, as in the legacy format.
pub fn native(name: &str, raw: &[u8]) -> Vec<u8> {
    let mut name: Vec<u8> = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c as u8
            } else {
                b'_'
            }
        })
        .collect();
    name.push(0);
    let mut native = vec![2, 0];
    native.extend(&name);
    native.extend(&name);
    native.extend(0x30000u32.to_le_bytes());
    native.extend((name.len() as u32).to_le_bytes());
    native.extend(&name);
    native.extend((raw.len() as u32).to_le_bytes());
    native.extend(raw);
    native
}

fn comp_obj() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(1u16.to_le_bytes());
    out.extend(0xfffeu16.to_le_bytes());
    out.extend(0x0a03u32.to_le_bytes());
    out.extend(0xffff_ffffu32.to_le_bytes());
    out.extend(uuid::Uuid::from_u128(PACKAGE).to_bytes_le());
    for s in ["OLE Package\0", "", "Package\0"] {
        out.extend((s.len() as u32).to_le_bytes());
        out.extend(s.as_bytes());
    }
    out.extend(0x71b2_39f4u32.to_le_bytes());
    out.extend([0u8; 12]);
    out
}

/// A compound file holding an OLE package with the given native data.
pub fn compound(native: &[u8]) -> Result<Vec<u8>> {
    let e = |e: std::io::Error| e.to_string();
    let mut cf = cfb::CompoundFile::create(Cursor::new(Vec::new())).map_err(e)?;
    cf.set_storage_clsid("/", uuid::Uuid::from_u128(PACKAGE))
        .map_err(e)?;
    {
        let mut s = cf.create_stream("/\u{1}Ole10Native").map_err(e)?;
        s.write_all(&(native.len() as u32).to_le_bytes())
            .map_err(e)?;
        s.write_all(native).map_err(e)?;
    }
    {
        let mut s = cf.create_stream("/\u{1}CompObj").map_err(e)?;
        s.write_all(&comp_obj()).map_err(e)?;
    }
    cf.flush().map_err(e)?;
    Ok(cf.into_inner().into_inner())
}

/// The OLE 1 native data inside a package compound file.
pub fn native_of(data: &[u8]) -> Option<Vec<u8>> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(data)).ok()?;
    let mut s = cf.open_stream("/\u{1}Ole10Native").ok()?;
    let mut bytes = Vec::new();
    s.read_to_end(&mut bytes).ok()?;
    let len = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    bytes.get(4..4 + len).map(<[u8]>::to_vec)
}

/// The file name stored in package native data.
pub fn name_of(native: &[u8]) -> Option<String> {
    let rest = native.get(2..)?;
    let end = rest.iter().position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// Read a file and package it. Returns the label shown in the document.
pub fn embed(path: &Path) -> Result<(String, Attachment)> {
    let raw = files::read(path)?;
    if raw.len() > 16 * 1024 * 1024 {
        return Err("Choose a file smaller than 16 MiB.".into());
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let data = compound(&native(&name, &raw))?;
    Ok((
        format!("[{name}]"),
        Attachment {
            class: "Package".into(),
            data,
        },
    ))
}

/// Embedded parts of an Office package, with a description of each.
pub fn stored(bytes: &[u8], ext: &str) -> Vec<(String, String)> {
    let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(bytes)) else {
        return vec![];
    };
    let mut out = vec![];
    for i in 0..zip.len().min(2000) {
        let Ok(entry) = zip.by_index_raw(i) else {
            continue;
        };
        let name = entry.name().to_string();
        let embedded = if ext == "docx" {
            name.starts_with("word/embeddings/")
        } else {
            name.starts_with("Object ") && !name.contains('/')
                || name.starts_with("Object ") && name.ends_with("/content.xml")
        };
        if embedded && !name.ends_with('/') {
            let short = name.rsplit('/').next().unwrap_or(&name).to_string();
            out.push((
                short,
                format!(
                    "Stored in the original document as {name}, {} bytes. It is kept when Wordpad++ saves with the original layout. Wordpad++ does not open embedded objects.",
                    entry.size()
                ),
            ));
        }
    }
    out
}

/// The OLE 1 object data RTF uses for a package (\objdata).
pub fn ole1(native: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    for n in [0x501u32, 2, 8] {
        data.extend(n.to_le_bytes())
    }
    data.extend(b"Package\0");
    data.extend([0u8; 8]);
    data.extend((native.len() as u32).to_le_bytes());
    data.extend(native);
    data.extend(0x501u32.to_le_bytes());
    data.extend([0u8; 4]);
    data
}

/// The package native data in RTF \objdata, if it is an embedded package.
pub fn from_ole1(data: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |i: usize| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?) as usize);
    let class_len = u32_at(8)?;
    let class = data.get(12..12 + class_len)?;
    if !class.starts_with(b"Package") {
        return None;
    }
    let mut i = 12 + class_len;
    let topic = u32_at(i)?;
    i += 4 + topic;
    let item = u32_at(i)?;
    i += 4 + item;
    let len = u32_at(i)?;
    data.get(i + 4..i + 4 + len).map(<[u8]>::to_vec)
}

#[test]
fn packages_round_trip() {
    let native = native("Notes é.txt", b"test-1234");
    let data = compound(&native).unwrap();
    assert!(data.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]));
    assert_eq!(native_of(&data).unwrap(), native);
    assert_eq!(name_of(&native).unwrap(), "Notes _.txt");
    assert_eq!(from_ole1(&ole1(&native)).unwrap(), native);
}
