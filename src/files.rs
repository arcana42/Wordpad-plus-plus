//! Native file operations. External conversion is only used by compatibility tests.
#[cfg(all(test, windows))]
use std::os::windows::process::CommandExt;
#[cfg(test)]
use std::{env, path::PathBuf, process::Command};
use std::{
    fs,
    io::{self, Cursor, Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;
#[cfg(test)]
use tempfile::TempDir;
use zip::ZipArchive;

const LIMIT: u64 = 64 * 1024 * 1024;
pub type Result<T> = std::result::Result<T, String>;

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

#[cfg(test)]
fn office() -> Result<PathBuf> {
    let configured = env::var_os("WORDPADPP_SOFFICE").map(PathBuf::from);
    #[cfg(windows)]
    let installed = ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(env::var_os)
        .map(|root| PathBuf::from(root).join("LibreOffice/program/soffice.com"));
    #[cfg(not(windows))]
    let installed = [
        "/usr/bin/soffice",
        "/usr/local/bin/soffice",
        "/opt/libreoffice/program/soffice",
        "/snap/bin/libreoffice",
    ]
    .into_iter()
    .map(PathBuf::from);
    configured.into_iter().chain(installed)
        .find(|p| p.is_absolute() && p.is_file())
        .ok_or_else(|| "This optional compatibility test requires LibreOffice Writer. Install LibreOffice 26.8 or newer, or set WORDPADPP_SOFFICE to the full path of soffice.com.".into())
}

#[cfg(test)]
fn profile_uri(dir: &Path) -> Result<String> {
    let path = dir
        .to_str()
        .ok_or("Invalid temporary folder")?
        .replace('\\', "/");
    let mut uri = String::from("file:///");
    for b in path.trim_start_matches('/').bytes() {
        if b.is_ascii_alphanumeric() || b"/:-._~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(uri)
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

#[cfg(test)]
pub(crate) fn convert(bytes: &[u8], from: &str, to: &str) -> Result<Vec<u8>> {
    let dir = TempDir::new().map_err(|e| e.to_string())?;
    let source = dir.path().join(format!("document.{from}"));
    let target = dir.path().join(format!("document.{to}"));
    fs::write(&source, bytes).map_err(|e| e.to_string())?;
    let filter = match to {
        #[cfg(test)]
        "docx" => "docx:Office Open XML Text",
        #[cfg(test)]
        "odt" => "odt:writer8",
        #[cfg(test)]
        "rtf" => "rtf:Rich Text Format",
        _ => return Err("Unknown conversion format".into()),
    };
    let profile = dir.path().join("profile");
    let user = profile.join("user");
    fs::create_dir_all(&user).map_err(|e| e.to_string())?;
    fs::write(user.join("registrymodifications.xcu"), r#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry">
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop></item>
<item oor:path="/org.openoffice.Office.Writer/Content/Update"><prop oor:name="Link" oor:op="fuse"><value>2</value></prop></item>
</oor:items>"#).map_err(|e|e.to_string())?;
    let mut command = Command::new(office()?);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let output = command
        .arg(format!("-env:UserInstallation={}", profile_uri(&profile)?))
        .args([
            "--headless",
            "--nologo",
            "--norestore",
            "--nodefault",
            "--convert-to",
            filter,
            "--outdir",
        ])
        .arg(dir.path())
        .arg(&source)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() || !target.exists() {
        return Err(format!("LibreOffice could not convert the file to {to}. Check that it opens in Writer and is not encrypted.\n{}",String::from_utf8_lossy(&output.stderr)));
    }
    let data = read(&target)?;
    match to {
        "docx" | "odt" => validate_package(&data, to, true)?,
        "rtf" if !data.starts_with(br"{\rtf") => return Err("Invalid rich text output.".into()),
        _ => {}
    }
    Ok(data)
}

#[derive(Debug)]
pub enum Content {
    Rich(Vec<u8>),
    Plain(String),
    Document(crate::odt::Text),
}

#[cfg(test)]
pub fn load(path: &Path) -> Result<Content> {
    open(path).map(|(data, _)| data)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn open(path: &Path) -> Result<(Content, Option<Vec<u8>>)> {
    let data = read(path)?;
    let ext = extension(path);
    decode(data, &ext)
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

pub fn save(path: &Path, content: Content) -> Result<()> {
    let ext = extension(path);
    let bytes = match (ext.as_str(), content) {
        ("odt", Content::Document(doc)) => {
            let data = crate::odt::encode(&doc)?;
            validate_package(&data, "odt", true)?;
            data
        }
        ("docx", Content::Document(doc)) => {
            let data = crate::docx::encode(&doc)?;
            validate_package(&data, "docx", true)?;
            data
        }
        ("pdf", Content::Document(doc)) => crate::pdf::encode(&doc)?,
        ("rtf", Content::Rich(data)) => data,
        (e, Content::Plain(text)) if is_text(e) => text.into_bytes(),
        _ => return Err("Unsupported file extension.".into()),
    };
    write_bytes(path, &bytes)
}
#[cfg_attr(not(windows), allow(dead_code))]
pub fn write_package(path: &Path, bytes: &[u8]) -> Result<()> {
    validate_package(bytes, &extension(path), false)?;
    write_bytes(path, bytes)
}
pub(crate) fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    if bytes.len() as u64 > LIMIT {
        return Err("This document exceeds the 64 MiB editor limit.".into());
    }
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
        tmp.persist(path)?;
        Ok(())
    };
    write().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standalone_markdown() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("Project notes 漢字.MD");
        let source = "# Café\r\n\r\n**Bold** and [notes](notes.md)";
        fs::write(&path, source).unwrap();
        assert!(crate::obsidian::open(&path).is_none());
        let Content::Plain(text) = load(&path).unwrap() else { panic!() };
        assert_eq!(text, source);
        save(&path, Content::Plain(text)).unwrap();
        assert_eq!(read(&path).unwrap(), source.as_bytes());
        assert!(decode(vec![0, 1], "md").is_err());
    }
    #[test]
    fn any_utf8_file_opens_as_text() {
        let dir = TempDir::new().unwrap();
        for name in ["server.log", "settings.INI", "data.csv", "README", "notes.weird-ext"] {
            let path = dir.path().join(name);
            let source = "\u{feff}2026-12-21 09:41 Started ✓\r\nLine two\n";
            fs::write(&path, source).unwrap();
            let Content::Plain(text) = load(&path).unwrap() else { panic!("{name}") };
            assert_eq!(text, &source[3..]);
            save(&path, Content::Plain(text + "Added\n")).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), format!("{}Added\n", &source[3..]));
        }
        // Files that are not UTF-8 text explain why they cannot open.
        for data in [vec![0x89, b'P', b'N', b'G', 0, 0], b"caf\xe9".to_vec(), b"a\0b".to_vec()] {
            let e = decode(data, "log").unwrap_err();
            assert!(e.contains("isn't UTF-8 text"), "{e}");
        }
        // Formats of their own still need their own content.
        assert!(decode(b"plain".to_vec(), "rtf").is_err());
        assert!(save(&dir.path().join("x.docx"), Content::Plain("x".into())).is_err());
        assert!(is_text("log") && is_text("") && is_text("md") && !is_text("odt") && !is_text("onepkg"));
    }
    #[test]
    fn failed_save_preserves_original() {
        let dir = TempDir::new().unwrap();
        let f = dir.path().join("note.txt");
        save(&f, Content::Plain("Café 📚".into())).unwrap();
        assert!(save(&f, Content::Rich(vec![])).is_err());
        assert!(matches!(load(&f),Ok(Content::Plain(s)) if s=="Café 📚"));
        assert!(validate_package(b"broken", "odt", false).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn saved_files_keep_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let f = dir.path().join("new.txt");
        save(&f, Content::Plain("a".into())).unwrap();
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o644);
        fs::set_permissions(&f, fs::Permissions::from_mode(0o600)).unwrap();
        save(&f, Content::Plain("b".into())).unwrap();
        assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
    }
    #[test]
    fn native_pdf() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("نمونه 100% & test.pdf");
        save(&path, Content::Document(crate::structure::sample())).unwrap();
        assert!(read(&path).unwrap().starts_with(b"%PDF-"));
    }
}

#[cfg(test)]
#[test]
fn strict_docx_import() {
    use zip::{write::SimpleFileOptions, ZipWriter};
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("strict.docx");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    for (part, body) in [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        (
            "word/document.xml",
            r#"<w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main" w:conformance="strict"><w:body><w:p><w:r><w:t>Strict sample</w:t></w:r></w:p></w:body></w:document>"#,
        ),
    ] {
        zip.start_file(part, SimpleFileOptions::default()).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    drop(zip.finish().unwrap());
    let Content::Document(data) = load(&path).unwrap() else {
        panic!()
    };
    assert!(matches!(&data[0],crate::odt::Block::Para(p) if p.runs[0].1=="Strict sample"));
}
