//! Tests of what all platforms share. Run them with `cargo test`.
use crate::{crypt::{self, Password}, docx, drafts, files::{self, Content}, history, jxl, obsidian, onenote_write, odt::{self, Block, Font, Paragraph, Table, Text}, onenote, pdf, swap};
use std::{collections::HashMap, fs, io::{Cursor, Read, Write}, path::Path};

fn para(text: &str) -> Block {
    Block::Para(Paragraph { runs: vec![(Font::default(), text.into())], ..Default::default() })
}
fn sample() -> Text {
    let cell = |s: &str| vec![Paragraph { runs: vec![(Font::default(), s.into())], ..Default::default() }];
    vec![para("Hello world"), Block::Table(Table { rows: vec![vec![cell("a"), cell("b")], vec![cell("c"), cell("d")]], widths: vec![3000, 3000] }), para("caf\u{e9} \u{4e2d}\u{6587} end")]
}
fn words(doc: &Text) -> String {
    fn of(p: &Paragraph, out: &mut String) {
        p.runs.iter().for_each(|r| out.push_str(&r.1));
        out.push('\n');
    }
    let mut out = String::new();
    for b in doc {
        match b {
            Block::Para(p) => of(p, &mut out),
            Block::Table(t) => t.rows.iter().flatten().flatten().for_each(|p| of(p, &mut out)),
        }
    }
    out
}
/// A DOCX whose body is this XML.
fn docx_of(body: &str) -> Vec<u8> {
    let made = docx::encode(&sample()).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(made)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(vec![]));
    for i in 0..zip.len() {
        let mut part = zip.by_index(i).unwrap();
        let name = part.name().unwrap().into_owned();
        let mut data = String::new();
        if part.read_to_string(&mut data).is_err() {
            continue;
        }
        if name == "word/document.xml" {
            let (from, to) = (data.find("<w:body>").unwrap() + 8, data.find("</w:body>").unwrap());
            data.replace_range(from..to, body);
        }
        out.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        out.write_all(data.as_bytes()).unwrap();
    }
    out.finish().unwrap().into_inner()
}

#[test]
fn documents_keep_their_text() {
    let doc = sample();
    assert_eq!(words(&docx::decode(&docx::encode(&doc).unwrap()).unwrap()), words(&doc));
    assert_eq!(words(&odt::decode(&odt::encode(&doc).unwrap()).unwrap()), words(&doc));
}

#[test]
fn deep_equations_dont_use_up_the_stack() {
    let deep = |n: usize| format!("<w:p><m:oMath xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\">{}<m:t>x</m:t>{}</m:oMath></w:p>", "<m:e>".repeat(n), "</m:e>".repeat(n));
    let read = |n| match files::decode(docx_of(&deep(n)), "docx").unwrap().0 {
        Content::Document(doc) => words(&doc),
        other => panic!("{other:?}"),
    };
    assert_eq!(read(20), "x\n");
    assert_eq!(read(60_000), "\n");
}

#[cfg(unix)]
#[test]
fn saving_through_a_link_writes_the_real_file() {
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("there/notes.txt"), dir.path().join("notes.txt"));
    fs::create_dir(dir.path().join("there")).unwrap();
    fs::write(&real, "old").unwrap();
    std::os::unix::fs::symlink("there/notes.txt", &link).unwrap();
    files::write_known(&link, b"new", drafts::stamp(Some(&link))).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read(&real).unwrap(), b"new");
}

#[test]
fn a_file_changed_meanwhile_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "theirs").unwrap();
    assert!(!swap::replace(&file, b"mine", swap::Holds::of(b"what it was")).unwrap());
    assert_eq!(fs::read(&file).unwrap(), b"theirs");
}

#[cfg(unix)]
#[test]
fn version_history_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (root, doc) = (dir.path().join("History"), dir.path().join("a.txt"));
    fs::write(&doc, "secret").unwrap();
    history::record_in(&root, &doc, "txt", b"secret", false, 1000).unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&root), mode(&history::list_in(&root, &doc)[0].file)), (0o700, 0o600));
}

#[cfg(unix)]
#[test]
fn a_new_file_gets_the_usual_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mode = |name: &str| fs::metadata(dir.path().join(name)).unwrap().permissions().mode();
    fs::write(dir.path().join("system"), "").unwrap();
    files::write_bytes(&dir.path().join("ours"), b"x").unwrap();
    assert_eq!(mode("ours"), mode("system"));
}

/// A folder with a vault `v`, and a picture beside it.
fn vault() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("v");
    fs::create_dir_all(vault.join(".obsidian")).unwrap();
    fs::create_dir_all(vault.join("img")).unwrap();
    let png = tiny_skia::Pixmap::new(40, 40).unwrap().encode_png().unwrap();
    for name in ["secret.png", "v/img/in 1.png", "v/img/50%\u{4e2d}.png"] {
        fs::write(dir.path().join(name), &png).unwrap();
    }
    (dir, vault)
}
#[test]
fn notes_show_pictures_of_their_vault_only() {
    let (dir, vault) = vault();
    let shown = |note: &str| {
        fs::write(vault.join("n.md"), note).unwrap();
        obsidian::open_vault(&vault).unwrap().1[0][0].pictures.len()
    };
    let outside = dir.path().join("secret.png");
    for note in [format!("![x]({})", outside.display()), format!("![[{}]]", outside.display()), "![x](../secret.png)".into(), "![x](img/../../secret.png)".into(), "![x](//host/share/x.png)".into(), r"![x](\\\\host\\share\\x.png)".into()] {
        assert_eq!(shown(&note), 0, "{note}");
    }
    for note in ["![x](img/in%201.png)", "![x](/img/in%201.png)", "![x](img/../img/in%201.png)", "![[in 1.png]]", "![[50%\u{4e2d}.png]]", "![x](img/50%\u{4e2d}.png)"] {
        assert_eq!(shown(note), 1, "{note}");
    }
}
#[cfg(unix)]
#[test]
fn a_vault_with_links_to_itself_opens() {
    let (_dir, vault) = vault();
    fs::write(vault.join("n.md"), "hi").unwrap();
    for name in ["a", "b", "c"] {
        std::os::unix::fs::symlink(&vault, vault.join(name)).unwrap();
    }
    let sections = obsidian::open_vault(&vault).unwrap().0;
    assert_eq!(sections.iter().map(|s| s.pages.len()).sum::<usize>(), 1);
}

/// An encrypted DOCX with another EncryptionInfo.
fn tampered(change: impl Fn(String) -> String) -> (Vec<u8>, Password) {
    let password = Password::new("pw");
    let locked = crypt::lock(&docx::encode(&sample()).unwrap(), "docx", &password).unwrap();
    let mut file = cfb::CompoundFile::open(Cursor::new(locked)).unwrap();
    let mut info = vec![];
    file.open_stream("/EncryptionInfo").unwrap().read_to_end(&mut info).unwrap();
    let xml = change(String::from_utf8(info[8..].to_vec()).unwrap());
    file.create_stream("/EncryptionInfo").unwrap().write_all(&[&info[..8], xml.as_bytes()].concat()).unwrap();
    file.flush().unwrap();
    (file.into_inner().into_inner(), password)
}
#[test]
fn encryption_with_impossible_keys_is_refused() {
    let (file, password) = tampered(|x| x.replace("keyBits=\"256\"", "keyBits=\"800000000000000\""));
    assert!(crypt::unlock(file, Some(&password)).is_err());
}
#[test]
fn a_missing_integrity_check_is_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.docx");
    let check = |data: Vec<u8>, password: &Password| {
        fs::write(&file, &data).unwrap();
        crypt::unlock(data, Some(password)).unwrap();
        crypt::unchecked(&file)
    };
    let (whole, password) = tampered(|x| x);
    assert!(!check(whole, &password));
    let (cut, password) = tampered(|x| {
        let (a, b) = (x.find("<dataIntegrity").unwrap(), x.find("<keyEncryptors").unwrap());
        format!("{}{}", &x[..a], &x[b..])
    });
    assert!(check(cut, &password));
}
#[test]
fn encryption_goes_both_ways() {
    let password = Password::new("p\u{e4}ss");
    for ext in ["docx", "odt"] {
        let plain = if ext == "docx" { docx::encode(&sample()) } else { odt::encode(&sample()) }.unwrap();
        let locked = crypt::lock(&plain, ext, &password).unwrap();
        assert_eq!(crypt::unlock(locked.clone(), None).unwrap_err(), crypt::LOCKED);
        assert_eq!(crypt::unlock(locked.clone(), Some(&Password::new("no"))).unwrap_err(), crypt::WRONG);
        assert_eq!(crypt::unlock(locked, Some(&password)).unwrap(), plain);
    }
}

/// A cabinet with one stored block, and files at these places in it.
fn cabinet(files: &[(u32, u32)]) -> Vec<u8> {
    let list: Vec<u8> = files.iter().enumerate().flat_map(|(i, f)| [&f.1.to_le_bytes()[..], &f.0.to_le_bytes(), &[0; 8], format!("{i}.one\0").as_bytes()].concat()).collect();
    let start = 44 + list.len() as u32;
    [&b"MSCF"[..], &[0; 12], &44u32.to_le_bytes(), &[0, 0, 0, 0, 3, 1, 1, 0], &(files.len() as u16).to_le_bytes(), &[0; 6], &start.to_le_bytes(), &[1, 0, 0, 0], &list, &[0; 4], &100u16.to_le_bytes(), &100u16.to_le_bytes(), &[7; 100]].concat()
}
#[test]
fn cabinet_files_may_not_overlap() {
    let sizes = |files: &[(u32, u32)]| onenote::cabinet::unpack(&cabinet(files)).map(|c| c.unwrap().iter().map(|f| f.1.len()).collect::<Vec<_>>());
    assert_eq!(sizes(&[(0, 60), (60, 40), (100, 0)]).unwrap(), [60, 40, 0]);
    assert!(sizes(&[(0, 100), (0, 100)]).is_err());
}

#[cfg(not(windows))]
#[test]
fn rich_text_has_no_null_characters() {
    let doc = crate::linux::rtf::decode(br"{\rtf1\ansi before\u0?after\'00!}").unwrap();
    assert_eq!(words(&doc), "beforeafter!\n");
}

#[test]
fn exported_pages_are_small_and_hold_text() {
    let doc: Text = (0..200).map(|i| para(&format!("{i} {}", "The quick brown fox jumps over the lazy dog. ".repeat(8)))).collect();
    let made = pdf::encode(&doc, None).unwrap();
    assert!(made.starts_with(b"%PDF-1.7") && made.len() < 400_000, "{}", made.len());
    let holds = |what: &[u8]| made.windows(what.len()).any(|w| w == what);
    assert!(holds(b"/ToUnicode") && !holds(b"/Subtype /Image"));
}

#[test]
fn a_knock_works_only_for_a_moment() {
    crate::sync::check_knocks();
}
#[test]
fn unknown_links_stay_text() {
    let (blocks, _) = obsidian::read_note("![[other note]]", Path::new("/v/n.md"), Path::new("/v"), &HashMap::new());
    assert_eq!(words(&blocks), "![[other note]]\n");
}

// ----- PDF files ------------------------------------------------------------------

use crate::pdf::{draw::Engine, edit, object::{Dict, Doc, Obj}, view};

/// A PDF made by Wordpad++ itself, with some pages.
fn some_pages(password: Option<&Password>) -> Vec<u8> {
    pdf::encode(&(0..150).map(|i| para(&format!("Line {i} of the caf\u{e9} \u{4e2d}\u{6587}"))).collect(), password).unwrap()
}
fn shown(doc: &Doc, page: usize) -> String {
    Engine::new().unwrap().page(doc, &doc.pages()[page], 0.).unwrap().1.iter().map(|l| l.text.as_str()).collect()
}
/// The text that a field or an added item shows.
fn looks(doc: &Doc, id: u32) -> String {
    let look = doc.of(&doc.of(&doc.object(id).dict(), "AP").dict(), "N");
    let page = pdf::object::Page { dict: pdf::object::Dict::new([("Contents", look.clone())]), resources: doc.of(&look.dict(), "Resources").dict(), ..doc.pages()[0].clone() };
    Engine::new().unwrap().page(doc, &page, 0.).unwrap().1.iter().map(|l| l.text.as_str()).collect()
}
fn look() -> edit::Look {
    edit::Look { face: edit::usual(), size: 12., color: [0.; 3] }
}
/// The texts that were put on the first page.
fn notes(doc: &Doc) -> Vec<String> {
    let page = &doc.pages()[0];
    edit::items(doc, page).iter().filter(|i| i.kind == "FreeText").map(|i| edit::text_of(doc, i.id).0).collect()
}
/// A page with these operations, a font, and a form with a text field and a
/// box to check.
fn small_pdf(content: &str) -> Vec<u8> {
    let parts = [
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R 7 0 R] /DA (/Helv 0 Tf 0 g) >> >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 200] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> /Annots [6 0 R 7 0 R] >>".into(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /V (old) /Rect [20 20 120 40] >>".into(),
        "<< /Type /Annot /Subtype /Widget /FT /Btn /T (ok) /AS /Off /V /Off /Rect [150 20 165 35] >>".into(),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut places = vec![];
    for (i, p) in parts.iter().enumerate() {
        places.push(out.len());
        out += &format!("{} 0 obj\n{p}\nendobj\n", i + 1);
    }
    let start = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", parts.len() + 1);
    places.iter().for_each(|p| out += &format!("{p:010} 00000 n \n"));
    out += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", parts.len() + 1);
    out.into_bytes()
}

#[test]
fn a_pdf_can_be_read() {
    let doc = Doc::open(some_pages(None), None).unwrap();
    assert!(doc.pages().len() > 1);
    assert!(shown(&doc, 0).contains("Line 0 of the caf\u{e9} \u{4e2d}\u{6587}"), "{}", shown(&doc, 0));
    // Something black is on the page.
    let (map, _) = Engine::new().unwrap().page(&doc, &doc.pages()[0], 1.).unwrap();
    assert!(map.data().chunks(4).any(|p| p[0] < 60));
}
#[test]
fn pdf_pages_can_be_moved_turned_and_deleted() {
    let mut doc = Doc::open(some_pages(None), None).unwrap();
    let (first, second) = (shown(&doc, 0), shown(&doc, 1));
    doc.arrange(&[1, 0]).unwrap();
    let page = doc.pages()[0].clone();
    edit::turn(&mut doc, &page, 90);
    for data in [doc.saved().unwrap(), doc.rewritten().unwrap()] {
        let again = Doc::open(data, None).unwrap();
        assert_eq!(again.pages().len(), 2);
        assert_eq!(again.pages()[0].turn, 90);
        assert_eq!((shown(&again, 0), shown(&again, 1)), (second.clone(), first.clone()));
    }
}
#[test]
fn saving_a_pdf_keeps_what_was_there() {
    let file = small_pdf("BT /F1 12 Tf 20 150 Td (Hello PDF) Tj ET");
    let mut doc = Doc::open(file.clone(), None).unwrap();
    assert_eq!(doc.saved().unwrap(), file);
    let page = doc.pages()[0].clone();
    edit::put_text(&mut doc, &mut Engine::new().unwrap(), &page, (20., 100.), "A note \u{4e2d}", &look(), None).unwrap();
    let saved = doc.saved().unwrap();
    // The changes come after the file as it was.
    assert!(saved.starts_with(&file) && saved.len() > file.len());
    let again = Doc::open(saved, None).unwrap();
    assert!(shown(&again, 0).contains("Hello PDF"));
    assert_eq!(notes(&again), ["A note \u{4e2d}"]);
}
#[test]
fn a_saved_pdf_has_nothing_that_was_deleted() {
    // The words are in the page, in what is read aloud for them, in the name of
    // a bookmark's place, in a note with its reply, and in the old look of a
    // field.
    let mut doc = Doc::open(small_pdf("/P << /MCID 0 /ActualText (Secret words) >> BDC BT /F1 12 Tf 20 150 Td (Secret words) Tj ET EMC BT /F1 12 Tf 20 120 Td (Other) Tj ET"), None).unwrap();
    let (page, mut engine) = (doc.pages()[0].clone(), Engine::new().unwrap());
    let note = edit::put_text(&mut doc, &mut engine, &page, (20., 100.), "Secret note", &look(), None).unwrap().unwrap();
    let page = doc.pages()[0].clone();
    let mut list = doc.of(&page.dict, "Annots").array().to_vec();
    list.push(doc.add(Dict::new([("Subtype", Obj::name("Popup")), ("Parent", Obj::Ref(note, 0)), ("Contents", Obj::Str(b"Secret popup"[..].into()))]).into()));
    doc.set(page.id, doc.object(page.id).dict().with("Annots", Obj::list(list)).into());
    let field = edit::items(&doc, &doc.pages()[0]).iter().find(|i| i.kind == "Widget").unwrap().id;
    edit::fill(&mut doc, &mut engine, field, "Secret value").unwrap();
    // Saved once, so that all of it is in the file.
    let (file, _) = doc.kept().unwrap();
    let mut doc = Doc::open(file, None).unwrap();
    let all = |doc: &Doc| -> Vec<u8> {
        let mut out = vec![];
        for n in 0..500 {
            let o = doc.object(n);
            out.extend(format!("{o:?}").into_bytes());
            if let Obj::Stream(s) = &o {
                out.extend(doc.data(s).unwrap_or_default());
            }
        }
        out
    };
    // As letters, as numbers, and as they are packed up in this file.
    let bytes = |t: &str| format!("{:?}", t.as_bytes()).trim_matches(['[', ']']).to_owned().into_bytes();
    let has = |data: &[u8]| [b"Secret".to_vec(), b"536563726574".to_vec(), bytes("Secret")].iter().any(|w| data.windows(w.len()).any(|d| d == w));
    assert!(has(&all(&doc)));
    let page = doc.pages()[0].clone();
    let note = edit::items(&doc, &page).iter().find(|i| i.kind == "FreeText").unwrap().id;
    edit::remove(&mut doc, &page, note);
    edit::fill(&mut doc, &mut engine, field, "Open").unwrap();
    let page = doc.pages()[0].clone();
    let letters = engine.page(&doc, &page, 0.).unwrap().1;
    let line = edit::line_at(&page, &letters, (30., 47.)).unwrap().unwrap();
    assert_eq!(line.text, "Secret words");
    edit::change_line(&mut doc, &mut engine, &page, &line, "Open words").unwrap();
    let (data, clean) = doc.kept().unwrap();
    let again = Doc::open(data.clone(), None).unwrap();
    assert!(clean && !has(&data) && !has(&all(&again)), "{}", String::from_utf8_lossy(&all(&again)));
    assert!(shown(&again, 0).contains("Open words"));
}
#[test]
fn a_deleted_page_is_gone_from_the_file() {
    let mut doc = Doc::open(some_pages(None), None).unwrap();
    let gone = doc.pages()[0].id;
    let n = doc.pages().len();
    // A bookmark that leads to it, and a part of what is read aloud about it.
    let mark = doc.add(Dict::new([("Title", Obj::Str(b"First"[..].into())), ("Dest", Obj::list([Obj::Ref(gone, 0), Obj::name("Fit")]))]).into());
    let part = doc.add(Dict::new([("S", Obj::name("P")), ("Pg", Obj::Ref(gone, 0)), ("ActualText", Obj::Str(b"Secret"[..].into()))]).into());
    let root = (1..999).find(|n| doc.object(*n).dict().get("Type").as_name() == "Catalog").unwrap();
    let with = doc.object(root).dict().with("Outlines", Dict::new([("First", mark)]).into()).with("StructTreeRoot", Dict::new([("K", Obj::list([part]))]).into());
    doc.set(root, with.into());
    let mut doc = Doc::open(doc.kept().unwrap().0, None).unwrap();
    let words = shown(&doc, 0);
    let before = doc.kept().unwrap().0.len();
    doc.arrange(&(1..n).collect::<Vec<_>>()).unwrap();
    let data = doc.kept().unwrap().0;
    let again = Doc::open(data.clone(), None).unwrap();
    assert_eq!(again.pages().len(), n - 1);
    assert!(data.len() < before);
    assert!((0..n - 1).all(|i| shown(&again, i) != words));
    let all: String = (0..1000).map(|i| format!("{:?}", again.object(i))).collect();
    assert!(!all.contains("ActualText") && all.contains("Title"));
}
#[test]
fn unsaved_pdf_changes_come_back() {
    use view::{Cmd, View};
    let dir = tempfile::tempdir().unwrap();
    let (path, drafts) = (dir.path().join("a \u{4e2d}.pdf"), dir.path().join("Drafts"));
    let file = small_pdf("BT /F1 12 Tf 20 150 Td (Hello) Tj ET");
    fs::write(&path, &file).unwrap();
    let open = |on| View::open_with(&path, None, std::sync::Arc::new(|| {}), pdf::recovery::Recovery::at(Some(drafts.clone()), on)).unwrap();
    let left = || fs::read_dir(&drafts).map_or(0, |d| d.flatten().filter(|e| files::extension(&e.path()) == "draft").count());
    let mut v = open(true);
    assert!(!v.keep(true) && left() == 0);
    v.command(Cmd::TurnRight);
    v.keep(true);
    assert_eq!(left(), 1);
    // Another window on the same file doesn't take it.
    assert!(!open(true).dirty());
    drop(v);
    // It is only looked at with Auto save on.
    assert!(!open(false).dirty());
    let mut v = open(true);
    assert!(v.dirty() && v.todo.len() == 1);
    assert_eq!(fs::read(&path).unwrap(), file);
    // Closing saves, and the copy goes.
    v.finish().unwrap();
    assert_eq!(Doc::open(fs::read(&path).unwrap(), None).unwrap().pages()[0].turn, 90);
    assert_eq!(left(), 0);
    // With Auto save off, there is a question.
    let mut v = open(false);
    v.command(Cmd::TurnRight);
    v.keep(true);
    assert!(left() == 0 && v.finish() == Err(None));
    // Another program has changed the file since: its version stays.
    let mut v = open(true);
    v.command(Cmd::TurnRight);
    v.keep(true);
    drop(v);
    fs::write(&path, &file).unwrap();
    let mut v = open(true);
    assert!(v.dirty() && matches!(v.finish(), Err(Some(_))));
    assert_eq!(fs::read(&path).unwrap(), file);
    v.discard();
    assert_eq!(left(), 0);
    assert!(!open(true).dirty());
}
#[test]
fn pdf_pages_fit_the_paper() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.pdf");
    // A black corner at the top left, a page of 300 by 200, a note for the
    // screen only and one for paper only.
    fs::write(&path, small_pdf("0 180 40 20 re f")).unwrap();
    let mut v = view::View::open_with(&path, None, std::sync::Arc::new(|| {}), pdf::recovery::Recovery::at(None, false)).unwrap();
    assert_eq!(v.printable(), Ok(1));
    let black = |m: &tiny_skia::Pixmap, x: u32, y: u32| m.pixel(x, y).unwrap().red() < 50;
    // It isn't made larger.
    let (m, at) = v.printed(0, (500., 600.), 72.).unwrap();
    assert_eq!((m.width(), m.height(), at), (300, 200, [100., 200., 400., 400.]));
    assert!(black(&m, 5, 5) && !black(&m, 290, 190) && !black(&m, 290, 5));
    // It is turned to the right where only that fits: its left is at the top.
    let (m, at) = v.printed(0, (200., 300.), 144.).unwrap();
    assert_eq!((m.width(), m.height(), at), (400, 600, [0., 0., 200., 300.]));
    assert!(black(&m, 390, 10) && !black(&m, 10, 10) && !black(&m, 390, 590));
    // And made smaller.
    let (m, at) = v.printed(0, (100., 150.), 72.).unwrap();
    assert_eq!((m.width(), m.height(), at), (100, 150, [0., 0., 100., 150.]));
    assert!(v.printed(1, (100., 100.), 72.).is_err());
}
#[test]
fn pdf_pages_fill_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.pdf");
    fs::write(&path, pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 200] >>".into(),
    ])).unwrap();
    let mut v = view::View::open_with(&path, None, std::sync::Arc::new(|| {}), pdf::recovery::Recovery::at(None, false)).unwrap();
    v.resize((600., 250.), 1., 0);
    // Each is as wide as the window, with nothing around or between
    // them.
    assert_eq!(v.window(0, [0., 0., 300., 200.]), [0., 0., 600., 400.]);
    assert_eq!(v.window(1, [0., 0., 600., 200.]), [0., 400., 600., 600.]);
    assert_eq!(v.extent(), (600., 600.));
    v.scroll_to((0., 9999.));
    assert_eq!(v.scrolled(), (0., 350.));
    v.go_page(0);
    assert_eq!(v.scrolled(), (0., 0.));
    // A page that is fitted whole touches the window too.
    v.command(Cmd::FitPage);
    assert_eq!(v.window(0, [0., 0., 300., 200.]), [113., 0., 488., 250.]);
    // What is larger than the window can be scrolled to, up to its edges.
    v.command(Cmd::ActualSize);
    let (w, h) = v.extent();
    assert_eq!((w, h), (800., 267. * 2.));
    v.scroll_to((9999., 9999.));
    let a = v.window(1, [0., 0., 600., 200.]);
    assert_eq!((a[2], v.scrolled().1 + 250.), (600., h));
}
/// A PDF with these objects, from the first on. The first is its catalog.
fn pdf_of(parts: &[String]) -> Vec<u8> {
    let mut out = String::from("%PDF-1.4\n");
    let mut places = String::new();
    for (i, p) in parts.iter().enumerate() {
        places += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{} 0 obj\n{p}\nendobj\n", i + 1);
    }
    let start = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n{places}trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", parts.len() + 1, parts.len() + 1);
    out.into_bytes()
}
#[test]
fn moving_a_page_keeps_all_the_others() {
    for n in [19_999, 20_000, 20_001] {
        let mut parts = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_owned(), format!("<< /Type /Pages /Count {n} /MediaBox [0 0 612 792] /Kids [{}] >>", (0..n).map(|i| format!("{} 0 R ", i + 3)).collect::<String>())];
        parts.extend((1..n).map(|_| "<< /Type /Page /Parent 2 0 R >>".to_owned()));
        parts.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 792] >>".into());
        let mut doc = Doc::open(pdf_of(&parts), None).unwrap();
        let mut order: Vec<usize> = (0..n).collect();
        order.swap(0, 1);
        doc.arrange(&order).unwrap();
        let again = Doc::open(doc.kept().unwrap().0, None).unwrap();
        let pages = again.pages();
        assert_eq!((pages.len(), pages[0].id, pages[n - 1].size().0), (n, 4, 500.));
    }
}
#[test]
fn pages_that_cant_be_read_are_not_lost() {
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] >>";
    let with = |kids: &str| {
        let parts = ["<< /Type /Catalog /Pages 2 0 R >>".to_owned(), format!("<< /Type /Pages /Count 3 /Kids [{kids}] >>"), page.into(), page.into(), "<< /Type /Pages /Count 9 /Kids 77 >>".into(), "<< /Type /Pages /Count 2 /Kids [2 0 R 4 0 R] >>".into()];
        Doc::open(pdf_of(&parts), None).unwrap()
    };
    // One that is there twice stays that, and one inside of itself is no page.
    for (kids, n) in [("3 0 R 4 0 R 3 0 R", 3), ("3 0 R 6 0 R", 2)] {
        let mut doc = with(kids);
        assert_eq!((doc.pages().len(), doc.page_list().1), (n, true));
        doc.arrange(&(0..n).rev().collect::<Vec<_>>()).unwrap();
        assert_eq!(Doc::open(doc.kept().unwrap().0, None).unwrap().pages().len(), n);
    }
    // A page that isn't an object of its own, and pages that can't be found.
    for kids in ["3 0 R 4 0 R << /Type /Page >>", "3 0 R 4 0 R 5 0 R"] {
        let mut doc = with(kids);
        assert_eq!((doc.pages().len(), doc.page_list().1), (2, false));
        assert!(doc.arrange(&[1, 0]).is_err());
        // Other changes can be saved, and leave them where they are.
        let page = doc.pages()[0].clone();
        edit::turn(&mut doc, &page, 90);
        let again = Doc::open(doc.kept().unwrap().0, None).unwrap();
        assert_eq!(again.of(&again.object(2).dict(), "Kids").array().len(), 3);
    }
}
/// A form with one field, which has these entries.
fn form(field: &str, more: &str) -> Vec<u8> {
    pdf_of(&[
        format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /DA (/Helv 0 Tf 0 g) >> {more} >>"),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Annots [4 0 R] >>".into(),
        format!("<< /Type /Annot /Subtype /Widget /T (f) /Rect [20 100 220 160] /MK << /BC [0 0 1] >> {field} >>"),
    ])
}
#[test]
fn longer_texts_in_forms_can_be_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.pdf");
    let words = |doc: &Doc| looks(doc, 4).split_whitespace().collect::<String>();
    for text in ["", "  ", "\n", "\r\n\r\n", "One\r\ntwo", "One\n\nthree lines"] {
        fs::write(&path, form("/FT /Tx /Ff 4096 /V (First line\r\nand more)", "")).unwrap();
        let mut v = view::View::open_with(&path, None, std::sync::Arc::new(|| {}), pdf::recovery::Recovery::at(None, false)).unwrap();
        v.resize((600., 500.), 1., 0);
        v.command(view::Cmd::ActualSize);
        let a = v.window(0, [30., 50., 31., 51.]);
        v.press((a[0], a[1]), false);
        let Some(view::Do::Enter(entry)) = v.todo.pop() else { panic!() };
        assert_eq!((entry.text.as_str(), entry.lines), ("First line\nand more", true));
        v.entered(Some(text));
        assert!(v.dirty() && v.todo.is_empty(), "{text:?}");
        v.save(None).unwrap();
        let doc = Doc::open(fs::read(&path).unwrap(), None).unwrap();
        let want = text.replace("\r\n", "\n");
        assert_eq!(edit::field(&doc, 4), Some(edit::Field::Text { value: want.clone(), lines: true, most: None }));
        assert_eq!(words(&doc), want.split_whitespace().collect::<String>());
        // Its frame is there, whatever is in it.
        let (map, _) = Engine::new().unwrap().page(&doc, &doc.pages()[0], 1.).unwrap();
        assert!(map.pixel(100, 40).unwrap().blue() > 200 && map.pixel(100, 40).unwrap().red() < 200);
        v.command(view::Cmd::Undo);
        assert!(v.can(view::Cmd::Redo));
    }
}
#[test]
fn lists_in_forms_keep_their_codes() {
    let states = "/Opt [[(IN) (Indiana)] [(OH) (Ohio)] [(X1) (Same)] [(X2) (Same)] (Plain) [(OH) (Again)]] /V (IN)";
    let mut engine = Engine::new().unwrap();
    // As one that drops down, and as one that is open.
    for kind in ["/FT /Ch /Ff 131072", "/FT /Ch"] {
        let file = form(&format!("{kind} {states}"), "");
        let at = |doc: &Doc| match edit::field(doc, 4) {
            Some(edit::Field::Choice { value, at, .. }) => (value, at),
            other => panic!("{other:?}"),
        };
        let doc = Doc::open(file.clone(), None).unwrap();
        assert_eq!(at(&doc), ("IN".into(), Some(0)));
        for (n, code, name) in [(1, "OH", "Ohio"), (2, "X1", "Same"), (3, "X2", "Same"), (4, "Plain", "Plain"), (5, "OH", "Again")] {
            let mut doc = doc.clone();
            edit::choose(&mut doc, &mut engine, 4, n).unwrap();
            let doc = Doc::open(doc.kept().unwrap().0, None).unwrap();
            assert_eq!(at(&doc), (code.into(), Some(n)));
            assert!(looks(&doc, 4).contains(name), "{}", looks(&doc, 4));
        }
        assert!(edit::choose(&mut doc.clone(), &mut engine, 4, 6).is_err());
    }
    // What isn't in the list is left alone, and so are several.
    let doc = Doc::open(form("/FT /Ch /Ff 131072 /Opt [[(IN) (Indiana)]] /V (Indiana)", ""), None).unwrap();
    assert_eq!(edit::field(&doc, 4), Some(edit::Field::Choice { value: "Indiana".into(), options: vec![("IN".into(), "Indiana".into())], at: None }));
    for several in ["/Ff 2097152 /V (a)", "/V [(a) (b)]"] {
        let doc = Doc::open(form(&format!("/FT /Ch /Opt [(a) (b)] {several}"), ""), None).unwrap();
        assert_eq!(edit::field(&doc, 4), Some(edit::Field::Several));
    }
}
#[test]
fn turned_pages_are_printed_upright() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.pdf");
    // Tall with its top left black as it was made, and then turned; and wide.
    for (size, turn, upright) in [("200 300", 90, true), ("200 300", 270, true), ("300 200", 0, false), ("300 200", 180, false)] {
        let (w, h) = if size == "200 300" { (200, 300) } else { (300, 200) };
        fs::write(&path, pdf_of(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {size}] /Rotate {turn} /Contents 4 0 R >>"),
            format!("<< /Length 40 >>\nstream\n{:<40}\nendstream", format!("0 {} 40 20 re f", h - 20)),
        ])).unwrap();
        let mut v = view::View::open_with(&path, None, std::sync::Arc::new(|| {}), pdf::recovery::Recovery::at(None, false)).unwrap();
        let (m, _) = v.printed(0, (200., 300.), 72.).unwrap();
        assert_eq!((m.width(), m.height()), (200, 300));
        let black = |x: u32, y: u32| m.pixel(x, y).unwrap().red() < 50;
        // The corner is where it was made, or a quarter to the right of that,
        // for both kinds of wide page.
        assert_eq!((black(5, 5), black(195, 5)), if upright { (true, false) } else { (false, true) }, "{w} {turn}");
    }
}
#[test]
fn text_is_not_changed_where_a_part_would_be_lost() {
    let page = |second: &str| pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents [4 0 R 5 0 R] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>".into(),
        "<< /Length 43 >>\nstream\nBT /F1 12 Tf 20 150 Td (Some words here) Tj\nendstream".into(),
        second.into(),
    ]);
    let mut engine = Engine::new().unwrap();
    for (second, fine) in [
        ("<< /Length 2 >>\nstream\nET\nendstream", true),
        ("<< /Length 4 /Filter /FlateDecode >>\nstream\nabcd\nendstream", false),
        ("<< /Length 4 /Filter /SomethingNew >>\nstream\nabcd\nendstream", false),
    ] {
        let mut doc = Doc::open(page(second), None).unwrap();
        let page = doc.pages()[0].clone();
        let letters = engine.page(&doc, &page, 0.).unwrap().1;
        let line = edit::line_at(&page, &letters, (30., 47.)).unwrap().unwrap();
        assert_eq!(edit::change_line(&mut doc, &mut engine, &page, &line, "Other words").is_ok(), fine, "{second}");
    }
}
#[test]
fn a_pattern_made_of_itself_is_drawn() {
    let words = "/Pattern cs /P scn 0 0 50 50 re f";
    let used = "/Resources << /Pattern << /P 5 0 R >> >>";
    let doc = Doc::open(pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 4 0 R {used} >>"),
        format!("<< /Length {} >>\nstream\n{words}\nendstream", words.len()),
        format!("<< /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] /XStep 9 /YStep 9 {used} /Length {} >>\nstream\n0 0 4 4 re f {words}\nendstream", words.len() + 13),
    ]), None).unwrap();
    assert!(Engine::new().unwrap().page(&doc, &doc.pages()[0], 1.).is_ok());
}
#[test]
fn signatures_are_found() {
    let signed = |field: &str, more: &str| Doc::open(form(field, more), None).unwrap().signed();
    assert!(!signed("/FT /Tx /V (a)", "") && !signed("/FT /Sig", ""));
    assert!(signed("/FT /Sig /V << /Type /Sig /ByteRange [0 1 2 3] >>", ""));
    assert!(signed("/FT /Tx", "/Perms << /DocMDP << /Type /Sig >> >>"));
    // It stays signed when the field is taken out.
    let mut doc = Doc::open(form("/FT /Sig /V << /Type /Sig >>", ""), None).unwrap();
    let page = doc.pages()[0].clone();
    edit::remove(&mut doc, &page, 4);
    doc.set(4, Obj::Null);
    assert!(doc.signed());
}
#[test]
fn a_change_ends_a_search() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.pdf");
    fs::write(&path, small_pdf("BT /F1 12 Tf 20 150 Td (Hello) Tj ET")).unwrap();
    let (send, news) = std::sync::mpsc::channel();
    let mut v = view::View::open_with(&path, None, std::sync::Arc::new(move || { let _ = send.send(()); }), pdf::recovery::Recovery::at(None, false)).unwrap();
    v.resize((600., 500.), 1., 0);
    // Found, but for the document as it was before.
    v.find("Hello", false);
    news.recv().unwrap();
    v.command(view::Cmd::TurnRight);
    v.update();
    assert!(!v.searching() && !v.can(view::Cmd::Copy) && v.todo.is_empty());
    v.find("Hello", false);
    news.recv().unwrap();
    v.update();
    assert!(v.can(view::Cmd::Copy));
}
#[test]
fn added_text_keeps_its_look() {
    let mut doc = Doc::open(small_pdf(""), None).unwrap();
    let (page, mut engine) = (doc.pages()[0].clone(), Engine::new().unwrap());
    for face in [("Arial", true, false), ("Georgia", false, true), ("Times New Roman", true, true), ("Arial", false, false)] {
        let look = edit::Look { face: (face.0.into(), face.1, face.2), size: 16., color: [1., 0., 0.] };
        let id = edit::put_text(&mut doc, &mut engine, &page, (20., 20.), "Styled", &look, None).unwrap().unwrap();
        let again = Doc::open(doc.kept().unwrap().0, None).unwrap();
        assert_eq!(edit::text_of(&again, id), ("Styled".to_owned(), look));
        assert_eq!(looks(&again, id), "Styled");
    }
}
fn unhex(s: &str) -> Vec<u8> {
    s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect()
}
#[test]
fn jpeg_xl_pictures_are_read() {
    let picture = unhex("ff0a084010090800010074004b188b15525cd25316ba249ac46c0fbf400800f07f5ad2cd0c094e4b47");
    let boxed = |parts: &[(&str, &[u8])]| {
        let mut out = b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl ".to_vec();
        for (name, data) in parts {
            out.extend((data.len() as u32 + 8).to_be_bytes());
            out.extend([name.as_bytes(), data].concat());
        }
        out
    };
    let part = |n: u32, data: &[u8]| [&n.to_be_bytes(), data].concat();
    let (a, b) = picture.split_at(20);
    let want = jxl::to_png(&picture).unwrap();
    let pixels = tiny_skia::Pixmap::decode_png(&want).unwrap();
    assert_eq!((pixels.width(), pixels.height()), (3, 2));
    assert_eq!(pixels.data()[..8], [255, 0, 0, 255, 0, 255, 0, 255]);
    // What is next to the picture doesn't matter, compressed or not.
    let mut open = boxed(&[("Exif", b"1234")]);
    open.extend([&[0; 4][..], b"jxlc", &picture].concat());
    for file in [
        boxed(&[("brob", b"Exif\x8b\x03\x80hello\x03"), ("jxlc", &picture)]),
        boxed(&[("jxlp", &part(0, a)), ("jbrd", b"no such thing"), ("jxlp", &part(1 << 31 | 1, b))]),
        open,
    ] {
        assert!(jxl::is_jxl(&file));
        assert!(jxl::to_png(&file).unwrap() == want);
        // Cut off, it is an error or a part, and never more.
        (12..file.len()).for_each(|n| drop(jxl::to_png(&file[..n])));
    }
    for odd in [&b"\0\0\0\x01jxlc\xff\xff\xff\xff\xff\xff\xff\xff"[..], b"\0\0\0\x01jxlc", b"\0\0\0\x03jxlc", b""] {
        assert!(jxl::to_png(&[&boxed(&[]), odd].concat()).is_err());
    }
}
#[test]
fn jpeg_2000_pictures_are_read() {
    // 24 by 20 dots, made by OpenJPEG: one without loss, one with.
    let exact = unhex("\
        ff4fff51002f000000000018000000140000000000000000000000180000001400000000000000000003070101070101070101ff52000c00000001010204040001ff5c000a4040484850484850ff6400\
        25000143726561746564206279204f70656e4a5045472076657273696f6e20322e352e30ff90000a0000000000ed0001ff93cfb470111db64eaa2082ba68451b8a3b7c2764093b23d9d70180354ff0b1\
        52cfb46800a0c1be13d1ae2498d5e993e3175aabf679bd4ed3bca75c69bbdf80f80115853547d2c4c8190efccc61b2d50b96605dc77f7aa760d8127d81094a7fc0f90441f388803a282c5f88be8ee620\
        ef3071f4f55a55781f1545ab1d7fc0f901c1f384002c5f7b33cdff5fc1f38383e70a2c5f7c33d07a3287c07c27407c24c009404b2804732381352b84b9f2ddef7f86ea56a3f2096e213f142f4213cbc0\
        7c22407c22004b25ed458796592fc0f90440f902004b25ed460092ff7f87965997ffd9");
    let near = unhex("\
        0000000c6a5020200d0a870a00000014667479706a703220000000006a7032200000002d6a703268000000166968647200000014000000180003070700000000000f636f6c7201000000000010000001\
        6e6a703263ff4fff51002f000000000018000000140000000000000000000000180000001400000000000000000003070101070101070101ff52000c00000001010104040000ff5c000b42482457d357\
        d35762ff640025000143726561746564206279204f70656e4a5045472076657273696f6e20322e352e30ff90000a0000000000ef0001ff93cfa6a411503df0c61e8febd8e339e7a8b9ef8065aeef39b5\
        17c4e9ecd52553a187138743296263899e8342d4e6cce12fbd23afc76fb83af08188620276c47042cf9ee468c1e5e7cf68685f9fc5b704f3b291772780c3e55e4b31f213d9666b28dce176f6f3a2665f\
        e42aa0f6cdd2497676e5842a0f2ac2c41a05fc351ee50503d7c4c861bb21c7cfa2823bf9668cf325ea40156448491cc86ab964491f7a60947f301a25c58986c0cfeba99297bd11d3344d23fd38dbee4c\
        5f583011f91a1e6f6129f578dc0b3956ca7197c011c023004b25e786ea5680c02380464b25ed87965fffd9");
    for (data, off) in [(exact, 0), (near, 6)] {
        let p = pdf::jp2::decode(&data, true, 1 << 20).unwrap();
        assert_eq!((p.w, p.h, p.parts), (24, 20, 3));
        for (i, dot) in p.data.chunks(3).enumerate() {
            let (x, y) = (i as i32 % 24, i as i32 / 24);
            let far = dot.iter().zip([x * 10, y * 12, (x + y) * 5]).map(|(a, b)| (*a as i32 - b).abs()).max();
            assert!(far <= Some(off), "{x} {y} {dot:?}");
        }
        // Cut short or changed, it does no harm.
        for i in 0..data.len() {
            let _ = pdf::jp2::decode(&data[..i], true, 1 << 20);
            let mut bad = data.clone();
            bad[i] ^= 0x55;
            let _ = pdf::jp2::decode(&bad, true, 1 << 20);
        }
    }
}
#[test]
fn jbig2_pictures_are_read() {
    // Two rings, 64 by 32 dots: as dots, and as a shape that is used twice,
    // which the program that made it put one to the left.
    let dots = unhex("\
        000000003000010000001300000040000000200000000000000000010000000000012600010000003c00000040000000200000000000000000000003fffdff02fefefeaa90664ef3d169fec7bb849e2c\
        323877a02a4f56b6f6d0307b313c9e8a40875fffac");
    let shapes = unhex("\
        0000000000010000000024000003fffdff02fefefe0000000100000001425d46ac49181d06d9e1c4a7471adcadffac");
    let places = unhex("\
        00000001300001000000130000004000000020000000000000000000000000000002062200010000001e00000040000000200000000000000000000000000000029e5685ef8fffac");
    let ring = |first: i32, x: i32, y: i32| [first, 34].iter().any(|left| (0..12).contains(&(x - left)) && (9..36).contains(&((x - left - 6).pow(2) + (y - 16).pow(2))));
    for (data, shared, first) in [(&dots, &[][..], 4), (&places, &shapes[..], 3)] {
        let (w, h, out) = pdf::jbig2::decode(data, shared, 64, 32).unwrap();
        assert_eq!((w, h, out.len()), (64, 32, 64 * 32));
        assert!(out.iter().enumerate().all(|(i, b)| (*b == 1) == ring(first, i as i32 % 64, i as i32 / 64)));
        for i in 0..data.len() {
            let _ = pdf::jbig2::decode(&data[..i], shared, 64, 32);
            let mut bad = data.clone();
            bad[i] ^= 0x55;
            let _ = pdf::jbig2::decode(&bad, shared, 64, 32);
        }
    }
}
#[test]
fn a_clean_copy_has_nothing_that_was_deleted() {
    let mut doc = Doc::open(small_pdf("BT /F1 12 Tf 20 150 Td (Secret words) Tj ET"), None).unwrap();
    let (page, mut engine) = (doc.pages()[0].clone(), Engine::new().unwrap());
    let letters = engine.page(&doc, &page, 0.).unwrap().1;
    let line = edit::line_at(&page, &letters, (30., 47.)).unwrap().unwrap();
    assert_eq!(line.text, "Secret words");
    edit::change_line(&mut doc, &mut engine, &page, &line, "Open words").unwrap();
    let has = |data: &[u8]| data.windows(6).any(|w| w == b"Secret");
    assert!(has(&doc.saved().unwrap()) && !has(&doc.rewritten().unwrap()));
}
#[test]
fn text_in_a_pdf_can_be_changed() {
    // With gaps for spaces, and two operations.
    let content = "q 0.5 0 0 0.5 0 0 cm BT /F1 24 Tf 40 300 Td [(One) -300 (two)] TJ 1 0 0 rg ( three) Tj 0 -40 Td (Next) Tj ET Q";
    for new in ["One 2 three", "two three", "One two three four", "", "One two \u{4e2d} three"] {
        let mut doc = Doc::open(small_pdf(content), None).unwrap();
        let (page, mut engine) = (doc.pages()[0].clone(), Engine::new().unwrap());
        let letters = engine.page(&doc, &page, 0.).unwrap().1;
        let next = letters.iter().find(|l| l.text == "N").unwrap().at;
        let line = edit::line_at(&page, &letters, (25., 47.)).unwrap().unwrap();
        assert_eq!(line.text, "One two three");
        let other = edit::change_line(&mut doc, &mut engine, &page, &line, new).unwrap();
        assert_eq!(other, new.contains('\u{4e2d}'));
        let again = Doc::open(doc.saved().unwrap(), None).unwrap();
        let letters = engine.page(&again, &again.pages()[0], 0.).unwrap().1;
        // The next line is where it was.
        let now = letters.iter().find(|l| l.text == "N").unwrap().at;
        assert!((now.0 - next.0).abs() < 0.1 && (now.1 - next.1).abs() < 0.1, "{new}: {next:?} {now:?}");
        let line = edit::line_at(&again.pages()[0], &letters, (25., 47.));
        assert_eq!(line.map(|l| l.unwrap().text).unwrap_or_default(), new);
    }
}
#[test]
fn pdf_forms_can_be_filled_in() {
    let mut doc = Doc::open(small_pdf(""), None).unwrap();
    let (page, mut engine) = (doc.pages()[0].clone(), Engine::new().unwrap());
    let ids: Vec<u32> = edit::items(&doc, &page).iter().map(|i| i.id).collect();
    edit::fill(&mut doc, &mut engine, ids[0], "J\u{f6}rg (B)").unwrap();
    edit::toggle(&mut doc, ids[1]).unwrap();
    let doc = Doc::open(doc.saved().unwrap(), None).unwrap();
    assert_eq!(edit::field(&doc, ids[0]), Some(edit::Field::Text { value: "J\u{f6}rg (B)".into(), lines: false, most: None }));
    assert_eq!(edit::field(&doc, ids[1]), Some(edit::Field::Check(true)));
    // It is there to see, too.
    let (map, _) = engine.page(&doc, &doc.pages()[0], 1.).unwrap();
    let dark = |from: (u32, u32), to: (u32, u32)| (from.0..to.0).any(|x| (from.1..to.1).any(|y| map.pixel(x, y).unwrap().red() < 100));
    assert!(dark((20, 160), (120, 180)));
}
#[test]
fn encrypted_pdfs_stay_encrypted() {
    let password = Password::new("p\u{e4}ss");
    let file = some_pages(Some(&password));
    assert_eq!(Doc::open(file.clone(), None).err().unwrap(), crypt::LOCKED);
    assert_eq!(Doc::open(file.clone(), Some(&Password::new("no"))).err().unwrap(), crypt::WRONG);
    let mut doc = Doc::open(file, Some(&password)).unwrap();
    let page = doc.pages()[0].clone();
    edit::put_text(&mut doc, &mut Engine::new().unwrap(), &page, (20., 20.), "Hidden note", &look(), None).unwrap();
    for data in [doc.saved().unwrap(), doc.rewritten().unwrap()] {
        assert!(!data.windows(6).any(|w| w == b"Hidden"));
        assert_eq!(Doc::open(data.clone(), None).err().unwrap(), crypt::LOCKED);
        assert_eq!(notes(&Doc::open(data, Some(&password)).unwrap()), ["Hidden note"]);
    }
}
#[test]
fn damaged_pdfs_do_no_harm() {
    let file = small_pdf("q 1e9 0 0 1e9 0 0 cm 0 0 m 1 1 l 2 9 l f Q BT /F1 12 Tf 20 150 Td (Hello) Tj ET");
    // Without its list of objects it can still be read, and saved.
    let at = file.windows(5).position(|w| w == b"xref\n").unwrap();
    let mut doc = Doc::open(file[..at].to_vec(), None).unwrap();
    assert!(shown(&doc, 0).contains("Hello"));
    let page = doc.pages()[0].clone();
    edit::turn(&mut doc, &page, 90);
    assert_eq!(Doc::open(doc.saved().unwrap(), None).unwrap().pages()[0].turn, 90);
    // Changed bytes end in an error or in a page, never in anything else.
    let mut engine = Engine::new().unwrap();
    for i in 0..file.len() * 2 {
        let mut bad = file.clone();
        let at = i / 2;
        bad[at] = if i % 2 == 0 { b'9' } else { b'(' };
        if let Ok(doc) = Doc::open(bad, None) {
            let _ = engine.page(&doc, &doc.pages()[0], 0.2);
        }
    }
    // Parts that are inside of themselves.
    let round = String::from_utf8(file).unwrap().replace("/Kids [3 0 R]", "/Kids [2 0 R 3 0 R]").replace("/Parent 2 0 R /C", "/Parent 3 0 R /C");
    let _ = Doc::open(round.into_bytes(), None).map(|d| shown(&d, 0));
}
#[test]
fn text_is_found_across_gaps() {
    let doc = Doc::open(small_pdf("BT /F1 12 Tf 20 150 Td [(One) -300 (two)] TJ 0 -14 Td (three) Tj ET"), None).unwrap();
    let letters = Engine::new().unwrap().page(&doc, &doc.pages()[0], 0.).unwrap().1;
    assert_eq!(view::occurrences(&letters, "ONE two three"), [(0, 10)]);
    assert_eq!(view::occurrences(&letters, "t"), [(3, 3), (6, 6)]);
    assert!(view::occurrences(&letters, "onetwo").is_empty());
}
#[test]
fn a_pdf_view_undoes_and_saves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.pdf");
    let file = small_pdf("BT /F1 12 Tf 20 150 Td (Hello) Tj ET");
    fs::write(&path, &file).unwrap();
    let mut v = view::View::open(&path, None, std::sync::Arc::new(|| {})).unwrap();
    v.resize((600., 500.), 1., 0);
    v.command(view::Cmd::TurnRight);
    assert!(v.dirty());
    v.command(view::Cmd::Undo);
    assert!(!v.dirty() && v.can(view::Cmd::Redo));
    v.command(view::Cmd::Redo);
    v.save(None).unwrap();
    assert!(!v.dirty());
    assert_eq!(Doc::open(fs::read(&path).unwrap(), None).unwrap().pages()[0].turn, 90);
    // Another program has changed it since.
    fs::write(&path, &file).unwrap();
    v.command(view::Cmd::TurnRight);
    assert!(v.save(None).is_err());
    assert_eq!(fs::read(&path).unwrap(), file);
}
#[test]
fn faxed_pages_are_read() {
    // Group 4: a white line, and one with 3 black dots from the third on.
    let how = Dict::new([("K", Obj::from(-1)), ("Columns", 8.into()), ("Rows", 2.into())]);
    // V0, then horizontal: white 2 (0111), black 3 (10), then V0; the end.
    let bits = "1 001 0111 10 1 000000000001 000000000001".replace(' ', "");
    let data: Vec<u8> = bits.as_bytes().chunks(8).map(|c| c.iter().enumerate().fold(0, |b, (i, d)| b | (d - b'0') << (7 - i))).collect();
    assert_eq!(pdf::fax::decode(&data, &how, 1 << 20), [0xff, 0b1100_0111]);
}
#[test]
fn print_pictures_keep_their_ink() {
    // 16 by 8 dots, half cyan and half yellow with some black, saved by a
    // program that turns the ink around, as Photoshop does.
    let hex = "\
        ffd8ffee000e41646f626500640000000000ffdb0043000302020302020303030304030304050805050404050a070706080c0a0c0c0b0a0b0b0d0e12100d0e110e0b0b1016101113141515150c0f1718\
        16141812141514ffc000140800080010044311004d11005911004b1100ffc400170001010101000000000000000000000000090a0008ffc40014100100000000000000000000000000000000ffda000e\
        0443004d0059004b00003f002a8a99532a6aa864abb9ddffd9";
    let data: Vec<u8> = hex.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect();
    let (w, h, ink) = pdf::jpeg::ink(&data, 1 << 20).unwrap();
    assert_eq!((w, h, ink.len()), (16, 8, 512));
    let near = |at: usize, want: [u8; 4]| ink[at * 4..][..4].iter().zip(want).all(|(a, b)| a.abs_diff(b) < 4);
    assert!(near(0, [0, 255, 255, 255]) && near(15, [255, 255, 0, 204]), "{ink:?}");
    // Cut off at any place it ends in something, or in nothing.
    (0..data.len()).for_each(|n| drop(pdf::jpeg::ink(&data[..n], 1 << 20)));
}

// ----- Findings of the audit of January 2027, by its numbers ------------------------------------------------------------------

use crate::pdf::view::{Cmd, View, KEEPS_OLD};

fn load_pdf(p: &Path, drafts: Option<std::path::PathBuf>) -> View {
    let on = drafts.is_some();
    View::open_with(p, None, std::sync::Arc::new(|| {}),
        pdf::recovery::Recovery::at(drafts, on)).unwrap()
}

// A01. Only synthetic text. Refusing to edit the field is acceptable.
#[test]
fn password_widget_does_not_persist_test_value() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("form.pdf");
    fs::write(&p, form("/FT /Tx /Ff 8192", "")).unwrap();
    let mut v = load_pdf(&p, None);
    v.resize((600., 500.), 1., 0);
    v.command(Cmd::ActualSize);
    let a = v.window(0, [30., 50., 31., 51.]);
    v.press((a[0], a[1]), false);
    if let Some(view::Do::Enter(_)) = v.todo.pop() {
        v.entered(Some("example"));
        if v.dirty() {
            v.save(None).unwrap();
        }
    }
    let saved = Doc::open(fs::read(&p).unwrap(), None).unwrap();
    assert!(saved.object(4).dict().get("V").string().is_empty());
}

// A02. Reproduce the interval after Undo and before the next timer.
#[test]
fn closing_after_undo_does_not_revive_an_old_edit() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.pdf");
    let open = || load_pdf(&p, Some(dir.path().join("Drafts")));
    let original = small_pdf("");
    fs::write(&p, &original).unwrap();
    let mut v = open();
    v.command(Cmd::TurnRight);
    assert!(v.dirty());
    v.keep(true);
    assert!(!v.failed());
    v.command(Cmd::Undo);
    assert!(!v.dirty());
    v.finish().unwrap();
    drop(v);
    let next = open();
    assert!(!next.dirty());
    assert_eq!(fs::read(&p).unwrap(), original);
}

// Positive control. A fix must still retain an interrupted session.
#[test]
fn interrupted_session_still_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.pdf");
    fs::write(&p, small_pdf("")).unwrap();
    let open = || load_pdf(&p, Some(dir.path().join("Drafts")));
    let mut v = open();
    v.command(Cmd::TurnRight);
    v.keep(true);
    assert!(!v.failed());
    drop(v);
    let mut next = open();
    assert!(next.dirty());
    next.discard();
}

// A04. A minimal packet is a preservation marker, not a full XFA form.
#[test]
fn editing_a_widget_preserves_the_xfa_marker_or_refuses() {
    let mut doc = Doc::open(form("/FT /Tx", ""), None).unwrap();
    let (root, cat) = doc.catalog();
    let packet = doc.add(Obj::stream(Dict::default(),
        br#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/"/>"#).unwrap());
    let acro = doc.of(&cat, "AcroForm").dict().with("XFA", packet);
    doc.set(root, cat.with("AcroForm", acro.into()).into());
    let mut doc = Doc::open(doc.rewritten().unwrap(), None).unwrap();
    let has_packet = |d: &Doc| d.of(&d.catalog().1, "AcroForm").dict().has("XFA");
    assert!(has_packet(&doc));
    let _result = edit::fill(&mut doc, &mut Engine::new().unwrap(), 4, "Test");
    assert!(has_packet(&doc));
}

// A07. Simulate a second writer after the write but before written().
#[test]
fn note_stamp_represents_the_written_bytes() {
    let (_dir, root) = vault();
    let mut note = obsidian::new_note(&root, "sample");
    fs::write(&note.path, "ours").unwrap();
    fs::write(&note.path, "their revision").unwrap();
    note.written("ours", &root, &obsidian::file_index(&root));
    assert!(drafts::changed_since(&note.path, note.stamp));
}

// A12. Saving as the file that is open is saving it, whatever it is called.
#[test]
fn saving_as_an_alias_of_the_open_file_is_saving_it() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.pdf");
    let original = small_pdf("");
    fs::write(&p, &original).unwrap();
    let subdir = dir.path().join("inner");
    fs::create_dir(&subdir).unwrap();
    let mut v = load_pdf(&p, None);
    v.command(Cmd::TurnRight);
    fs::write(&p, "theirs").unwrap();
    assert!(v.save(Some(&subdir.join("..").join("a.pdf"))).is_err());
    assert_eq!(fs::read(&p).unwrap(), b"theirs");
    fs::write(&p, &original).unwrap();
    v.save(Some(&subdir.join("..").join("a.pdf"))).unwrap();
    assert!(!v.dirty() && Doc::open(fs::read(&p).unwrap(), None).unwrap().pages()[0].turn == 90);
}

// A13. Structure on a surviving page should remain readable.
#[test]
fn a_kept_page_retains_actualtext() {
    let bytes = pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 5 0 R >>".into(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 200] >>".into(),
        "<< /Type /Page /Parent 2 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R >>".into(),
        "<< /Type /StructTreeRoot /K [6 0 R] >>".into(),
        "<< /Type /StructElem /S /P /P 5 0 R /Pg 4 0 R /ActualText (Keep) >>".into(),
    ]);
    let mut doc = Doc::open(bytes, None).unwrap();
    assert_eq!(doc.object(6).dict().get("ActualText").string(), "Keep");
    doc.arrange(&[1]).unwrap();
    let saved = Doc::open(doc.rewritten().unwrap(), None).unwrap();
    assert_eq!(saved.object(6).dict().get("ActualText").string(), "Keep");
}

// A14. The basename index is deliberately biased toward folder A.
#[test]
fn explicit_image_folder_beats_basename_index() {
    let (_dir, root) = vault();
    let mut index = HashMap::new();
    let mut expected = None;
    for (folder, w) in [("A", 40), ("B", 48)] {
        let sub = root.join(folder);
        fs::create_dir(&sub).unwrap();
        let data = tiny_skia::Pixmap::new(w, 40).unwrap().encode_png().unwrap();
        let p = sub.join("photo.png");
        fs::write(&p, &data).unwrap();
        if folder == "A" {
            index.insert("photo.png".to_owned(), p);
        } else {
            expected = Some(obsidian::hash(&data));
        }
    }
    let (_, note) = obsidian::read_note("![[B/photo.png]]", &root.join("n.md"), &root, &index);
    assert_eq!(note.pictures.first().map(|p| p.0), expected);
}

// A15. Complete read or explicit error, with no silent partial result.
#[test]
fn deep_vault_does_not_silently_omit_a_note() {
    let (_dir, root) = vault();
    fs::write(root.join("first.md"), "Root").unwrap();
    let mut sub = root.clone();
    for _ in 0..13 { sub.push("d"); }
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("last.md"), "Leaf").unwrap();
    if let Ok((_, lists, _)) = obsidian::open_vault(&root) {
        assert_eq!(lists.iter().flatten().count(), 2);
    }
}

// A19. An ordinary text file can discuss file formats.
#[test]
fn prose_about_pdf_is_not_a_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("readme.md");
    fs::write(&p, "# Notes\nA common header is %PDF-1.7.\n").unwrap();
    assert!(!pdf::is_pdf(&p));
}

// A20. Use the debug profile so subtraction overflow is checked.
#[test]
fn select_all_on_an_empty_page_is_a_noop() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("blank.pdf");
    fs::write(&p, pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] >>".into(),
    ])).unwrap();
    let mut v = load_pdf(&p, None);
    v.resize((600., 500.), 1., 0);
    v.command(Cmd::SelectAll);
    assert!(!v.can(Cmd::Copy));
}

#[test]
fn an_undone_change_doesnt_come_back_after_a_crash() {
    // A02, without a close.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.pdf");
    fs::write(&p, small_pdf("")).unwrap();
    let open = || load_pdf(&p, Some(dir.path().join("Drafts")));
    let mut v = open();
    v.command(Cmd::TurnRight);
    v.keep(true);
    v.command(Cmd::Undo);
    drop(v);
    assert!(!open().dirty());
}
#[test]
fn nothing_is_saved_with_deleted_content_unasked() {
    // A03.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.pdf");
    let original = small_pdf("");
    fs::write(&p, &original).unwrap();
    let mut v = load_pdf(&p, Some(dir.path().join("Drafts")));
    v.command(Cmd::TurnRight);
    v.keep(true);
    pdf::object::NO_REWRITE.set(true);
    assert_eq!(v.save(None), Err(KEEPS_OLD.into()));
    assert_eq!(v.finish(), Err(Some(KEEPS_OLD.into())));
    assert!(v.dirty() && fs::read(&p).unwrap() == original);
    assert_eq!(fs::read_dir(dir.path().join("Drafts")).unwrap().flatten().filter(|f| files::extension(&f.path()) == "draft").count(), 1);
    // Only after a yes, and only that once.
    v.allow_old();
    v.save(None).unwrap();
    assert!(!v.dirty() && fs::read(&p).unwrap().starts_with(&original));
    v.command(Cmd::TurnRight);
    assert_eq!(v.save(None), Err(KEEPS_OLD.into()));
    pdf::object::NO_REWRITE.set(false);
    v.save(None).unwrap();
}
#[test]
fn a_form_loses_its_other_kind_only_after_a_yes() {
    // A04.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.pdf");
    let with = form("/FT /Tx", "");
    let text = String::from_utf8(with).unwrap().replace("/DA (/Helv 0 Tf 0 g) >>", "/XFA (x) /NeedAppearances true >>");
    fs::write(&p, text).unwrap();
    let mut v = load_pdf(&p, None);
    v.resize((600., 500.), 1., 0);
    v.command(Cmd::ActualSize);
    let a = v.window(0, [30., 50., 31., 51.]);
    v.press((a[0], a[1]), false);
    assert!(matches!(v.todo.pop(), Some(view::Do::Ask(..))) && !v.dirty());
    v.agreed();
    assert!(matches!(v.todo.pop(), Some(view::Do::Enter(_))) && !v.dirty());
    v.entered(Some("typed"));
    v.save(None).unwrap();
    let doc = Doc::open(fs::read(&p).unwrap(), None).unwrap();
    let acro = doc.of(&doc.catalog().1, "AcroForm").dict();
    assert!(!acro.has("XFA") && acro.has("NeedAppearances"));
    assert_eq!(doc.object(4).dict().get("V").string(), "typed");
}
#[test]
fn a_file_made_at_the_last_moment_stays() {
    // A05: another program makes the file while this one does.
    let dir = tempfile::tempdir().unwrap();
    for i in 0..400 {
        let p = dir.path().join(format!("{i}"));
        let other = p.clone();
        let go = std::sync::Arc::new(std::sync::Barrier::new(2));
        let wait = go.clone();
        let t = std::thread::spawn(move || {
            wait.wait();
            std::thread::sleep(std::time::Duration::from_micros(i % 100 * 3));
            fs::OpenOptions::new().write(true).create_new(true).open(&other).is_ok_and(|mut f| f.write_all(b"theirs").is_ok())
        });
        go.wait();
        let ours = swap::replace(&p, b"ours", swap::Holds::Nothing);
        let theirs = t.join().unwrap();
        assert_eq!(fs::read(&p).unwrap(), if theirs { &b"theirs"[..] } else { b"ours" }, "{i}");
        assert!(!(theirs && matches!(ours, Ok(true))), "{i}");
    }
    assert!(files::write_new(&dir.path().join("0"), b"x").is_err());
}
#[cfg(unix)]
#[test]
fn a_link_to_no_file_makes_that_file() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink("real", &link).unwrap();
    files::write_bytes(&link, b"x").unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read(dir.path().join("real")).unwrap(), b"x");
}

/// A notebook in a folder, with sections of these names.
fn notebook_of(dir: &Path, names: &[&str]) -> (std::path::PathBuf, Vec<onenote::Section>) {
    let sections: Vec<_> = names.iter().map(|n| onenote::Section { name: (*n).into(), pages: vec![onenote::blank_page(&format!("Page of {n}"))], ..onenote::new_notebook().remove(0) }).collect();
    let toc = onenote_write::save_copy(&dir.join("Book.onetoc2"), "onetoc2", &sections, None, None).unwrap();
    let read = onenote::open(&toc, None).unwrap().unwrap();
    (toc, read)
}
fn renamed(toc: &Path, sections: &[onenote::Section], names: &[&str]) -> std::result::Result<(), String> {
    let kept: Vec<_> = sections.iter().zip(names).map(|(s, n)| onenote_write::Kept {
        section: onenote::Section { name: (*n).into(), pages: s.pages.iter().map(|p| onenote::Page { origin: onenote::Origin { clean: true, ..p.origin }, ..p.clone() }).collect(), ..s.clone() },
        was: s.name.clone(), known: onenote_write::page_ids(s), closed: false,
    }).collect();
    onenote_write::write_in_place(toc, &kept, None, false).map(|_| ()).map_err(|e| e.to_string())
}
/// The sections of a notebook with the title of their first page.
fn sections_of(toc: &Path) -> Vec<(String, String)> {
    onenote::open(toc, None).unwrap().unwrap().into_iter().map(|s| (s.name, s.pages[0].title.clone())).collect()
}
#[test]
fn renaming_sections_loses_nothing() {
    // A06: names that are traded, and a group's folder with something else.
    let dir = tempfile::tempdir().unwrap();
    let (toc, read) = notebook_of(dir.path(), &["A", "B", "G \u{203a} C"]);
    let of = |a: &str, b: &str| (a.to_owned(), format!("Page of {b}"));
    assert_eq!(sections_of(&toc), [of("A", "A"), of("B", "B"), of("G \u{203a} C", "C")].map(|s| if s.0.starts_with('G') { (s.0.clone(), format!("Page of {}", s.0)) } else { s }));
    renamed(&toc, &read, &["B", "A", "G \u{203a} C"]).unwrap();
    let now = onenote::open(&toc, None).unwrap().unwrap();
    assert_eq!(sections_of(&toc)[..2], [of("B", "A"), of("A", "B")]);
    let group = toc.parent().unwrap().join("G");
    fs::create_dir(group.join("mine.onetoc2")).unwrap();
    fs::write(group.join("mine.onetoc2/notes.txt"), "mine").unwrap();
    renamed(&toc, &now, &["B", "A", "C"]).unwrap();
    assert_eq!(fs::read(group.join("mine.onetoc2/notes.txt")).unwrap(), b"mine");
    assert!(!group.join("C.one").exists() && toc.with_file_name("C.one").is_file());
}
#[test]
fn a_rename_that_fails_is_taken_back() {
    // A06: the second section can't go where its name says.
    let dir = tempfile::tempdir().unwrap();
    let (toc, read) = notebook_of(dir.path(), &["A", "B"]);
    let all = |toc: &Path| {
        let mut all: Vec<_> = fs::read_dir(toc.parent().unwrap()).unwrap().flatten().map(|f| (f.file_name(), fs::read(f.path()).unwrap())).collect();
        all.sort();
        all
    };
    fs::write(toc.with_file_name("G"), "in the way").unwrap();
    let before = all(&toc);
    assert!(renamed(&toc, &read, &["New", "G \u{203a} B"]).is_err());
    assert!(all(&toc) == before);
    // So is one of which the names were traded first.
    assert!(renamed(&toc, &read, &["B", "G \u{203a} B"]).is_err());
    assert!(all(&toc) == before);
    // Nor is there a new folder left.
    assert!(renamed(&toc, &read, &["N \u{203a} A", "G \u{203a} B"]).is_err());
    assert!(all(&toc) == before);
}
#[cfg(unix)]
#[test]
fn a_vault_stays_in_its_folder() {
    // A08.
    use std::os::unix::fs::symlink;
    let (dir, root) = vault();
    let out = dir.path().join("out");
    fs::create_dir(&out).unwrap();
    fs::write(out.join("private.md"), "private").unwrap();
    fs::write(root.join("n.md"), "![[secret.png]] ![[pic.png]]").unwrap();
    symlink(&out, root.join("linked")).unwrap();
    symlink(out.join("private.md"), root.join("one.md")).unwrap();
    symlink(dir.path().join("secret.png"), root.join("pic.png")).unwrap();
    symlink(root.join("img"), root.join("inner")).unwrap();
    let (sections, notes, left_out) = obsidian::open_vault(&root).unwrap();
    assert_eq!(sections.iter().map(|s| s.pages.len()).sum::<usize>(), 1);
    assert!(notes[0][0].pictures.is_empty());
    let left_out = left_out.unwrap();
    assert!(left_out.contains("linked: it is a link") && left_out.contains("one.md: it is a link") && !left_out.contains("inner"));
    // Nor do new files go elsewhere, whatever its settings say.
    let note = obsidian::Note { path: root.join("sub/x.md"), ..Default::default() };
    let png = tiny_skia::Pixmap::new(41, 40).unwrap().encode_png().unwrap();
    let count = |dir: &Path| fs::read_dir(dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "png")).count();
    for (setting, place) in [("../out", ""), ("linked", ""), ("linked/deeper", ""), ("/", ""), ("", ""), ("a\\\"b", "a\"b"), ("./pics", "sub/pics"), ("files", "files"), ("./../../out", "")] {
        fs::write(root.join(".obsidian/app.json"), if setting == "a\\\"b" { format!("{{\"x\": \"attachmentFolderPath\", \"attachmentFolderPath\": \"{setting}\"}}") } else { format!("{{\"attachmentFolderPath\": \"{setting}\"}}") }).unwrap();
        let to = root.join(place);
        let before = if to.is_dir() { count(&to) } else { 0 };
        let name = obsidian::save_picture(&crate::pages::picture([&png[..], setting.as_bytes()].concat(), false).unwrap(), &note, &root).unwrap();
        assert_eq!(count(&to), before + 1, "{setting} {name}");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1, "{setting}");
    }
}
#[test]
fn notes_that_arent_text_are_left_alone() {
    // A15.
    let (_dir, root) = vault();
    fs::write(root.join("a.md"), "good").unwrap();
    fs::write(root.join("b.md"), b"caf\xe9").unwrap();
    let (_, notes, left_out) = obsidian::open_vault(&root).unwrap();
    assert_eq!(notes.iter().flatten().count(), 1);
    assert!(left_out.unwrap().contains("b.md: it isn't UTF-8 text"));
    fs::remove_file(root.join("b.md")).unwrap();
    assert_eq!(obsidian::open_vault(&root).unwrap().2, None);
}
#[test]
fn only_known_files_are_removed() {
    // A09.
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("copy");
    fs::write(&p, "other").unwrap();
    assert!(!swap::remove_known(&p, b"this").unwrap() && p.exists());
    assert!(swap::remove_known(&p, b"other").unwrap() && !p.exists());
    assert!(swap::remove_known(&p, b"other").is_err());
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    fs::write(&a, "a").unwrap();
    fs::write(&b, "b").unwrap();
    assert!(!swap::rename_new(&a, &b).unwrap());
    assert!(fs::read(&a).unwrap() == b"a" && fs::read(&b).unwrap() == b"b");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}
#[test]
fn a_device_is_let_in_or_not() {
    // A11.
    crate::sync::check_allowing();
}
#[test]
fn only_the_changed_page_loses_what_it_reads_as() {
    // A13: with what is above the part that is on that page, and for a text
    // whose page has it in a list of its resources.
    let content = |s: &str| format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len());
    let bytes = pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 7 0 R >>".into(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 200] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 6 0 R >> /Properties << /M0 12 0 R /M1 << /MCID 1 /ActualText (Stays) >> >> >> >>".into(),
        "<< /Type /Page /Parent 2 0 R >>".into(),
        content("/Span /M0 BDC BT /F1 12 Tf 20 150 Td (Secret) Tj ET EMC /Span /M1 BDC BT /F1 12 Tf 20 100 Td (Stays) Tj ET EMC"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
        "<< /Type /StructTreeRoot /K [8 0 R] >>".into(),
        "<< /Type /StructElem /S /Document /P 7 0 R /ActualText (Secret) /K [9 0 R 10 0 R 11 0 R] >>".into(),
        "<< /Type /StructElem /S /P /P 8 0 R /Pg 3 0 R /K 0 /ActualText (Secret) >>".into(),
        "<< /Type /StructElem /S /P /P 8 0 R /Pg 4 0 R /K 0 /ActualText (Keep) >>".into(),
        "<< /Type /StructElem /S /P /P 8 0 R /K << /Type /MCR /Pg 4 0 R /MCID 1 >> /ActualText (Keep) >>".into(),
        "<< /MCID 0 /ActualText (Secret) >>".into(),
    ]);
    let mut doc = Doc::open(bytes, None).unwrap();
    let (page, mut engine) = (doc.pages()[0].clone(), Engine::new().unwrap());
    let letters = engine.page(&doc, &page, 0.).unwrap().1;
    let line = edit::line_at(&page, &letters, (30., 46.)).unwrap().unwrap();
    assert_eq!(line.text, "Secret");
    edit::change_line(&mut doc, &mut engine, &page, &line, "Public").unwrap();
    let saved = Doc::open(doc.rewritten().unwrap(), None).unwrap();
    let said: Vec<String> = (8..12).map(|n| saved.object(n).dict().get("ActualText").string()).collect();
    assert_eq!(said, ["", "", "Keep", "Keep"]);
    let everything: String = (0..40).map(|n| match saved.object(n) { Obj::Stream(s) => String::from_utf8_lossy(&saved.data(&s).unwrap_or_default()).into_owned(), o => format!("{o:?}") }).collect();
    let bytes = |t: &str| format!("{:?}", t.as_bytes()).trim_matches(['[', ']']).to_owned();
    assert!(!everything.contains(&bytes("Secret")) && everything.contains(&bytes("Stays")));
}
#[test]
fn versions_of_several_at_once_are_all_kept() {
    // A17: the same millisecond, and no place for them at all.
    let dir = tempfile::tempdir().unwrap();
    let (root, doc) = (dir.path().join("History"), dir.path().join("a.txt"));
    std::thread::scope(|s| {
        for i in 0..8 {
            let (root, doc) = (&root, &doc);
            s.spawn(move || history::record_in(root, doc, "txt", format!("version {i}").repeat(1000).as_bytes(), false, 5000).unwrap());
        }
    });
    let mut all: Vec<_> = history::list_in(&root, &doc).iter().map(|v| fs::read_to_string(&v.file).unwrap()).collect();
    all.sort();
    assert_eq!(all, (0..8).map(|i| format!("version {i}").repeat(1000)).collect::<Vec<_>>());
    fs::write(&doc, "x").unwrap();
    let none = dir.path().join("a file");
    fs::write(&none, "").unwrap();
    assert!(history::record_save_in(&none, &doc, None, 1).is_some());
    assert!(history::record_save_in(&root, &doc, None, 9000).is_none());
}
#[test]
fn files_are_pdfs_by_what_they_are() {
    // A19.
    let dir = tempfile::tempdir().unwrap();
    let is = |name: &str, data: &[u8]| {
        fs::write(dir.path().join(name), data).unwrap();
        pdf::is_pdf(&dir.path().join(name))
    };
    let real = small_pdf("");
    let before = |b: &[u8]| [b, &real].concat();
    assert!(is("a.pdf", &real) && is("a", &real) && is("a.bin", &real) && !is("a.txt", &real));
    assert!(is("b.pdf", &before(b"some words\n")) && is("b", &before(b"\x00\xff\x01")));
    assert!(is("c.pdf", b"%PDF-1.4\ncut off") && is("c", &real[..200]));
    for text in ["%PDF-1.7 is how one starts.\n", "```\n%PDF-1.7\n```\nand `startxref` at its end", "%PDF-1.7\nis the first line", "let mark = b\"%PDF-\";"] {
        assert!(!is("d.md", text.as_bytes()), "{text}");
    }
}

// ----- Fonts in PDF files ------------------------------------------------------------------

/// A font with a box as A, B as two halves of it, and C as two of a letter
/// that is two of another, and so on 26 times.
const BOXES_TTF: &str = "000100000008008000030000636d6170000c00960000014400000034676c7966cd62ee25000001b400000276686561642dd221bc0000008c00000036686865610321ff3a000000c400000024686d747802580000000001080000003c6c6f636108c90968000001780000003c6d617870001e0002000000e800000020706f7374000300000000042c000000200001000000010000500508145f0f3cf5000303e800000000e75df06e00000000e75df06e0000000000000000000000030002000000000000000100000320ff380000000000000000000000010000000000000000000000000000000100010000001d0000000000000000000200000000000000000000000000000000025800000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000020000000300000014000300010000001400040020000000040004000100000043ffff00000041ffffffc000010000000000000000000d001d00280033003e00490054005f006a00750080008b009600a100ac00b700c200cd00d800e300ee00f90104010f011a01250130013b000100000000025802bc000300003311211164019002bcfd4400ffff00000000025802bc006600010000200040000047000101f4000020004000ffff00000000025802bc002600040000000600040100ffff00000000025802bc002600050000000600050100ffff00000000025802bc002600060000000600060100ffff00000000025802bc002600070000000600070100ffff00000000025802bc002600080000000600080100ffff00000000025802bc002600090000000600090100ffff00000000025802bc0026000a00000006000a0100ffff00000000025802bc0026000b00000006000b0100ffff00000000025802bc0026000c00000006000c0100ffff00000000025802bc0026000d00000006000d0100ffff00000000025802bc0026000e00000006000e0100ffff00000000025802bc0026000f00000006000f0100ffff00000000025802bc002600100000000600100100ffff00000000025802bc002600110000000600110100ffff00000000025802bc002600120000000600120100ffff00000000025802bc002600130000000600130100ffff00000000025802bc002600140000000600140100ffff00000000025802bc002600150000000600150100ffff00000000025802bc002600160000000600160100ffff00000000025802bc002600170000000600170100ffff00000000025802bc002600180000000600180100ffff00000000025802bc002600190000000600190100ffff00000000025802bc0026001a00000006001a0100ffff00000000025802bc0026001b00000006001b0100ffff00000000025802bc0026001c00000006001c0100ffff00000000025802bc00260001000000060001010000000003000000000000000000000000000000000000000000000000000000000000";
/// The box as A, and half of it as "odd", which has no code.
const BOXES_CFF: &str = "01000401000101010254000101010fef8bf888f95005b20f8bd912b71100010101046f6464000000002201870003010104101cf8ec0ef8ecef16f950f824fd50070ef8ecef16f950f75cfd50070e";
/// What a page shows with this font: which tenths of a line of it are black.
fn with_font(kind: &str, more: &str, hex: &str, shown: &str) -> Vec<Vec<usize>> {
    let (font, about) = if kind == "TrueType" { ("FontFile2", "") } else { ("FontFile3", "/Subtype /Type1C") };
    let stream = |s: String, more: &str| format!("<< {more} /Length {} >>\nstream\n{s}\nendstream", s.len());
    let doc = Doc::open(pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 180 100] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>".into(),
        stream(format!("BT /F 100 Tf 0 10 Td ({shown}) Tj ET"), ""),
        format!("<< /Type /Font /Subtype /{kind} /BaseFont /T /FirstChar 65 /LastChar 67 /Widths [600 600 600] /FontDescriptor 6 0 R {more} >>"),
        format!("<< /Type /FontDescriptor /FontName /T /Flags 32 /{font} 7 0 R >>"),
        stream(format!("{hex}>"), &format!("/Filter /ASCIIHexDecode {about}")),
    ]), None).unwrap();
    let map = Engine::new().unwrap().page(&doc, &doc.pages()[0], 1.).unwrap().0;
    // In the middle of each letter.
    (0..shown.len()).map(|l| (0..6).filter(|i| map.pixel((l * 60 + i * 10 + 5) as u32, 55).unwrap().red() < 100).collect()).collect()
}
#[test]
fn fonts_in_pdfs_show_their_letters() {
    let a = vec![1, 2, 3, 4];
    assert_eq!(with_font("TrueType", "", BOXES_TTF, "AB"), [a.clone(), vec![0, 1, 5]]);
    assert_eq!(with_font("Type1", "", BOXES_CFF, "A"), [a.clone()]);
    // A letter that only its name tells.
    assert_eq!(with_font("Type1", "/Encoding << /Differences [66 /odd] >>", BOXES_CFF, "AB"), [a, vec![1, 2]]);
}
#[test]
fn fonts_without_an_end_are_given_up() {
    let t = std::time::Instant::now();
    with_font("TrueType", "", BOXES_TTF, "AC");
    assert!(t.elapsed().as_secs() < 5);
    // Nor does one that is cut off or broken do any harm.
    for (kind, hex) in [("TrueType", BOXES_TTF), ("Type1", BOXES_CFF)] {
        for n in (0..hex.len()).step_by(if cfg!(windows) { 82 } else { 26 }) {
            with_font(kind, "", &hex[..n], "ABC");
            with_font(kind, "", &format!("{}FF{}", &hex[..n], &hex[(n + 2).min(hex.len())..]), "ABC");
        }
    }
}
/// Two pages, "First" and "Second", with what a reader for the blind says.
fn tagged_pdf(more: &str) -> Doc {
    let content = |s: &str| format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len());
    Doc::open(pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 7 0 R >>".into(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 200] /Resources << /Font << /F1 6 0 R >> >> >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 11 0 R >>".into(),
        content("/Span << /MCID 0 >> BDC BT /F1 12 Tf 20 150 Td (First) Tj ET EMC /Figure << /MCID 1 >> BDC 20 20 9 9 re f EMC"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
        "<< /Type /StructTreeRoot /K 8 0 R >>".into(),
        "<< /Type /StructElem /S /Document /P 7 0 R /ActualText (First Second) /T (First Second) /K [9 0 R 10 0 R 12 0 R] >>".into(),
        "<< /Type /StructElem /S /P /P 8 0 R /Pg 3 0 R /K 0 /ActualText (First) /Alt (First) /E (First) /T (First) /A [<< /O /Table /Summary (First) /X 1 >>] >>".into(),
        "<< /Type /StructElem /S /P /P 8 0 R /Pg 4 0 R /K 0 /ActualText (Second) >>".into(),
        content("/Span << /MCID 0 >> BDC BT /F1 12 Tf 20 150 Td (Second) Tj ET EMC"),
        "<< /Type /StructElem /S /Figure /P 8 0 R /Pg 3 0 R /K 1 /Alt (A square) >>".into(),
        more.into(),
    ]), None).unwrap()
}
#[test]
fn nothing_says_what_was_taken_out_of_a_pdf() {
    // A13 again: of a deleted page what it was in says it too, and of a word
    // also what isn't its text. The picture beside it keeps its description.
    let said = |doc: &Doc, n: u32| format!("{:?}", doc.object(n).dict());
    let first = format!("{:?}", b"First").trim_matches(['[', ']']).to_owned();
    let second = format!("{:?}", b"Second").trim_matches(['[', ']']).to_owned();
    let mut doc = tagged_pdf("null");
    assert!(said(&doc, 8).contains(&first) && said(&doc, 9).contains(&first));
    doc.arrange(&[1]).unwrap();
    let after = Doc::open(doc.rewritten().unwrap(), None).unwrap();
    assert!(!said(&after, 8).contains(&first) && said(&after, 10).contains(&second));
    assert!(after.object(9).is_null() && after.object(12).is_null());
    let mut doc = tagged_pdf("null");
    let (page, mut engine) = (doc.pages()[0].clone(), Engine::new().unwrap());
    let letters = engine.page(&doc, &page, 0.).unwrap().1;
    let line = edit::line_at(&page, &letters, (30., 46.)).unwrap().unwrap();
    edit::change_line(&mut doc, &mut engine, &page, &line, "New").unwrap();
    let after = Doc::open(doc.rewritten().unwrap(), None).unwrap();
    assert!((8..10).all(|n| !said(&after, n).contains(&first)), "{} {}", said(&after, 8), said(&after, 9));
    assert!(said(&after, 9).contains("\"X\"") && said(&after, 10).contains(&second));
    assert_eq!(after.object(12).dict().get("Alt").string(), "A square");
}
#[test]
fn letters_of_parts_are_put_together_right() {
    // A font with a box, and letters of several: point on point, moved as far
    // as it is made smaller, both of that, and with a point that isn't there.
    // FreeType puts the parts of the same font at the same distances.
    let data = unhex("000100000006004000020020676c79660606fa05000001080000008c686561642efd4e2e0000006c000000366868656103ea025a000000a400000024686d747801f40000000000e80000000e6c6f6361008b0068000000f80000000e6d617870000d0014000000c8000000200001000000010000c03a82f25f0f3cf5000103e800000000e75e068e00000000e75e068eff9cff6a019000c8000000030002000000000000000100000320ff38000001f40000012c00c800010000000000000000000000000000000100010000000600040001000c000300020000000000000000000000000002000201f400000000000000000000000000000000000b00160022002f003b00460000000100000000000a000a00030000313335230a0a0a0000010000000000640064000300003133352364646400ffff00000000009600960022000100000008000102002000ffff0000000000960064002200010000080b000100c800282000ffff00faff6a0190006400230001012c0000000000020106ffffff9c0000006400c8002200010000000000016301");
    struct Starts(Vec<(f32, f32)>);
    impl pdf::face::Draw for Starts {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.push((x, y));
        }
        fn line_to(&mut self, _: f32, _: f32) {}
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {}
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn close(&mut self) {}
    }
    let font = pdf::face::File::parse(&data).unwrap();
    let starts = |glyph: u16| {
        let mut pen = Starts(vec![]);
        font.outline(glyph, &mut pen).unwrap();
        pen.0
    };
    assert_eq!(starts(2), [(0., 0.), (100., 100.)]);
    assert_eq!(starts(3), [(0., 0.), (100., 20.)]);
    assert_eq!(starts(4), [(300., 0.), (250., -150.), (350., -50.)]);
    assert_eq!(starts(5), [(0., 0.), (0., 0.)]);
}
#[test]
fn what_others_wrote_meanwhile_stays_in_a_notebook() {
    // A06 again: another program gives the notebook a new list of its
    // sections right before a rename is taken back.
    let dir = tempfile::tempdir().unwrap();
    let (toc, read) = notebook_of(dir.path(), &["A", "B"]);
    let peer = tempfile::tempdir().unwrap();
    let other = fs::read(notebook_of(peer.path(), &["B", "A"]).0).unwrap();
    fs::write(toc.with_file_name("G"), "in the way").unwrap();
    let (at, new) = (toc.clone(), other.clone());
    onenote_write::BEFORE_UNDO.set(Some(Box::new(move || fs::write(at, new).unwrap())));
    assert!(renamed(&toc, &read, &["New", "G \u{203a} B"]).is_err());
    assert!(fs::read(&toc).unwrap() == other && !toc.with_file_name("New.one").exists() && toc.with_file_name("A.one").exists());
    // A file of the rename that was written again isn't taken away either.
    let dir = tempfile::tempdir().unwrap();
    let (toc, read) = notebook_of(dir.path(), &["A", "B"]);
    fs::write(toc.with_file_name("G"), "in the way").unwrap();
    let new = toc.with_file_name("New.one");
    let at = new.clone();
    onenote_write::BEFORE_UNDO.set(Some(Box::new(move || fs::write(at, "theirs").unwrap())));
    let why = renamed(&toc, &read, &["New", "G \u{203a} B"]).unwrap_err();
    assert!(why.contains("New.one: another program changed it") && fs::read(&new).unwrap() == b"theirs", "{why}");
}
#[test]
fn a_notebook_is_saved_whole_or_not_at_all() {
    // The lists of its section groups too, and a section that only has other
    // pages. The list of the last group can't be written here.
    let dir = tempfile::tempdir().unwrap();
    let (toc, read) = notebook_of(dir.path(), &["A", "G \u{203a} B", "H \u{203a} C"]);
    let list = toc.parent().unwrap().join("H/Open Notebook.onetoc2");
    fs::remove_file(&list).unwrap();
    fs::create_dir(&list).unwrap();
    fn all(dir: &Path) -> Vec<(std::path::PathBuf, Option<Vec<u8>>)> {
        let mut out: Vec<_> = fs::read_dir(dir).unwrap().flatten().flat_map(|f| if f.path().is_dir() { [vec![(f.path(), None)], all(&f.path())].concat() } else { vec![(f.path(), Some(fs::read(f.path()).unwrap()))] }).collect();
        out.sort();
        out
    }
    let before = all(toc.parent().unwrap());
    let kept: Vec<_> = read.iter().zip(["A", "G \u{203a} New", "H \u{203a} C"]).map(|(s, n)| {
        let (mut pages, clean) = (s.pages.clone(), s.name != "A");
        for p in &mut pages {
            p.origin.clean = clean;
            if !clean {
                p.blocks.push(para("More"));
            }
        }
        onenote_write::Kept { section: onenote::Section { name: n.into(), pages, ..s.clone() }, was: s.name.clone(), known: onenote_write::page_ids(s), closed: false }
    }).collect();
    assert!(onenote_write::write_in_place(&toc, &kept, None, false).is_err());
    assert!(all(toc.parent().unwrap()) == before);
    fs::remove_dir(&list).unwrap();
    assert!(onenote_write::write_in_place(&toc, &kept, None, false).is_ok());
    assert!(toc.parent().unwrap().join("G/New.one").exists() && list.is_file());
}
#[test]
fn a_version_from_before_the_password_isnt_kept() {
    // A17 again: a draft of a document that gets its password while the
    // draft is on its way into the history, in another thread.
    let dir = tempfile::tempdir().unwrap();
    let (root, doc) = (dir.path().join("History"), dir.path().join("a.txt"));
    let password = Password::new("secret");
    let locked = crypt::lock_copy(b"plain", "txt", &password).unwrap();
    let readable = || history::list_in(&root, &doc).iter().filter(|v| !crypt::is_locked(&fs::read(&v.file).unwrap())).count();
    fs::write(&doc, "plain").unwrap();
    assert!(history::record_in(&root, &doc, "txt", b"first", false, 1000).unwrap() && readable() == 1);
    let (r, d, l, p) = (root.clone(), doc.clone(), locked.clone(), password.clone());
    history::BEFORE_KEPT.set(Some(Box::new(move || {
        std::thread::spawn(move || {
            fs::write(&d, l).unwrap();
            assert_eq!(history::record_save_in(&r, &d, Some(&p), 2000), None);
        }).join().unwrap();
    })));
    assert!(!history::record_in(&root, &doc, "txt", b"draft", true, 999_999).unwrap());
    assert_eq!((readable(), history::list_in(&root, &doc).len()), (0, 2));
    // Nor one that comes after that, or if the document can't be looked at.
    assert!(!history::record_in(&root, &doc, "txt", b"draft", true, 1_999_999).unwrap());
    assert!(!history::record_in(&root, &doc, "txt", b"draft", false, 1_999_999).unwrap());
    fs::remove_file(&doc).unwrap();
    assert!(!history::record_in(&root, &doc, "txt", b"draft", true, 1_999_999).unwrap());
    fs::create_dir(&doc).unwrap();
    assert!(history::record_in(&root, &doc, "txt", b"draft", true, 1_999_999).is_err());
    assert_eq!(readable(), 0);
    fs::remove_dir(&doc).unwrap();
    fs::write(&doc, "plain").unwrap();
    assert!(history::record_in(&root, &doc, "txt", b"draft", true, 1_999_999).unwrap());
}
#[test]
fn new_pictures_are_found_again_among_others() {
    // A14 again, for each place that a vault's settings can name.
    for (setting, note, link, others) in [
        ("attachments", "note.md", "![[attachments/", &["", "sub"][..]),
        ("", "sub/note.md", "![[", &["sub", "other"]),
        ("./", "sub/note.md", "![[./", &["", "other"]),
        ("./pics", "sub/note.md", "![[./pics/", &["", "pics", "sub"]),
        ("a/b", "sub/note.md", "![[a/b/", &["", "b", "sub", "sub/a/b"]),
        ("./", "note.md", "![[", &["sub"]),
    ] {
        let (_dir, root) = vault();
        fs::write(root.join(".obsidian/app.json"), format!("{{\"attachmentFolderPath\": \"{setting}\"}}")).unwrap();
        let note = obsidian::Note { path: root.join(note), ..Default::default() };
        fs::create_dir_all(note.path.parent().unwrap()).unwrap();
        let png = |w| tiny_skia::Pixmap::new(w, 40).unwrap().encode_png().unwrap();
        let original = png(41);
        let text = obsidian::save_picture(&crate::pages::picture(original.clone(), false).unwrap(), &note, &root).unwrap();
        assert!(text.starts_with(link), "{setting}: {text}");
        let name = text.trim_end_matches("]]").rsplit(['/', '[']).next().unwrap();
        for dir in others {
            fs::create_dir_all(root.join(dir)).unwrap();
            fs::write(root.join(dir).join(name), png(52)).unwrap();
        }
        let (_, again) = obsidian::read_note(&text, &note.path, &root, &obsidian::file_index(&root));
        assert_eq!(again.pictures.first().map(|p| p.0), Some(obsidian::hash(&original)), "{setting}: {text}");
    }
}
#[test]
fn vaults_say_what_is_left_out() {
    // A15 again: one folder more than are looked at, and too many files.
    let deep = |count: usize| {
        let (dir, root) = vault();
        let sub = (0..count).fold(root.clone(), |p, _| p.join("d"));
        fs::create_dir_all(&sub).unwrap();
        fs::write(root.join("first.md"), "Root").unwrap();
        fs::write(sub.join("last.md"), "Leaf").unwrap();
        let (_, notes, left_out) = obsidian::open_vault(&root).unwrap();
        drop(dir);
        (notes.iter().flatten().count(), left_out)
    };
    assert_eq!(deep(64), (2, None));
    let (count, left_out) = deep(65);
    assert!(count == 1 && left_out.unwrap().contains("too many folders"));
    let (_dir, root) = vault();
    let some = obsidian::index_up_to(&root, 1);
    assert!(some.index.len() == 1 && !some.all);
    let some = obsidian::index_up_to(&root, 2);
    assert!(some.index.len() == 2 && some.all && some.unread.is_empty());
    let none = obsidian::index_up_to(&root.join("none"), 2);
    assert!(none.index.is_empty() && none.unread.len() == 1);
}
/// A link to a folder, as anyone can make one: on Windows a junction.
fn link_folder(to: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(to, at).is_ok();
    #[cfg(windows)]
    return std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(at).arg(to).output().is_ok_and(|o| o.status.success()) && fs::symlink_metadata(at).is_ok_and(|m| m.file_type().is_symlink());
}
#[test]
fn nothing_new_goes_out_of_a_vault() {
    // A08 again: names that are taken by links, which can have come since.
    let (dir, root) = vault();
    let out = dir.path().join("out");
    fs::create_dir(&out).unwrap();
    let note = obsidian::Note { path: root.join("n.md"), ..Default::default() };
    let save = |data: &[u8]| obsidian::save_new("a", ".bin", data, &note, &root);
    assert_eq!(save(b"1").unwrap(), "![[a.bin]]");
    assert_eq!(save(b"1").unwrap(), "![[a.bin]]");
    assert_eq!(save(b"2").unwrap(), "![[a 2.bin]]");
    #[cfg(unix)]
    {
        fs::write(out.join("same"), "3").unwrap();
        std::os::unix::fs::symlink(out.join("same"), root.join("a 3.bin")).unwrap();
        std::os::unix::fs::symlink(out.join("none"), root.join("a 4.bin")).unwrap();
        assert_eq!(save(b"3").unwrap(), "![[a 5.bin]]");
        assert!(!files::make_new(&root.join("a 4.bin"), b"3").unwrap() && !out.join("none").exists());
    }
    if link_folder(&out, &root.join("linked")) {
        fs::write(out.join("p.png"), "x").unwrap();
        fs::write(out.join("private.md"), "private").unwrap();
        fs::write(root.join("n.md"), "here").unwrap();
        assert!(!obsidian::file_index(&root).contains_key("p.png"));
        let (_, notes, left_out) = obsidian::open_vault(&root).unwrap();
        assert!(notes.iter().flatten().count() == 1 && left_out.unwrap().contains("linked"));
        assert!(!obsidian::really_in(&root, &root.join("linked/new.md")));
        let before = fs::read_dir(&out).unwrap().count();
        fs::write(root.join(".obsidian/app.json"), "{\"attachmentFolderPath\": \"linked\"}").unwrap();
        assert!(!save(b"4").unwrap().contains("linked") && fs::read_dir(&out).unwrap().count() == before);
    } else {
        println!("no links to folders here");
    }
}
#[test]
fn renames_in_a_vault_end_and_replace_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let at = |n: &str| dir.path().join(n);
    let moves = |all: &[(&str, &str)]| all.iter().map(|(a, b)| (at(a), at(b))).collect::<Vec<_>>();
    let put = |all: &[&str]| all.iter().for_each(|n| fs::write(at(n), n).unwrap());
    let holds = |n: &str| fs::read_to_string(at(n)).unwrap();
    put(&["a", "b", "c", "d"]);
    // Names that go around, and one that waits for another.
    obsidian::move_all(moves(&[("a", "b"), ("b", "c"), ("c", "a"), ("d", "e")]), &mut vec![]).unwrap();
    assert_eq!(["a", "b", "c", "e"].map(holds), ["c", "a", "b", "d"]);
    // A file that wasn't there before, in the way of two that trade names.
    let (send, done) = std::sync::mpsc::channel();
    let list = moves(&[("a", "b"), ("b", "x"), ("c", "a")]);
    put(&["x"]);
    std::thread::spawn(move || send.send(obsidian::move_all(list, &mut vec![])).unwrap());
    assert!(done.recv_timeout(std::time::Duration::from_secs(20)).expect("it ends").unwrap_err().contains("just made"));
    assert_eq!(["a", "b", "c", "x"].map(holds), ["c", "a", "b", "x"]);
    assert!(fs::read_dir(dir.path()).unwrap().count() == 5);
    // Folders aren't put over others, empty or not.
    fs::create_dir(at("one")).unwrap();
    fs::create_dir(at("two")).unwrap();
    assert!(!swap::rename_new(&at("one"), &at("two")).unwrap() && at("one").is_dir());
    assert!(swap::rename_new(&at("one"), &at("three")).unwrap() && at("three").is_dir());
    obsidian::move_all(moves(&[("three", "Three")]), &mut vec![]).unwrap();
    // Wine says that it did this, but doesn't.
    assert!(at("Three").is_dir() && (cfg!(windows) || fs::read_dir(dir.path()).unwrap().flatten().any(|f| f.file_name() == "Three")));
}
#[test]
fn a_yes_to_text_only_is_for_what_was_there() {
    // A18 again.
    use crate::{edit::BOLD, layout::{losses, loses_more}};
    let text = |parts: &[(&str, u32)]| Block::Para(Paragraph { runs: parts.iter().map(|(t, effects)| (Font { effects: *effects, ..Default::default() }, (*t).into())).collect(), ..Default::default() });
    let picture = |w: u32| {
        let mut p = Paragraph::default();
        p.extra.images.push(crate::pages::picture(tiny_skia::Pixmap::new(w, 40).unwrap().encode_png().unwrap(), false).unwrap());
        Block::Para(p)
    };
    assert!(losses(&[text(&[("plain", 0)])]).is_empty());
    let agreed = losses(&[text(&[("plain ", 0), ("bold", BOLD)])]);
    let more = |blocks: &[Block]| loses_more(&agreed, &losses(blocks));
    // Other text, the same in other pieces, and less than that are fine.
    assert!(!more(&[text(&[("other text ", 0), ("bo", BOLD), ("ld", BOLD)]), text(&[("and more", 0)])]));
    assert!(!more(&[text(&[("nothing", 0)])]));
    // Another bold word, the same once more, or a picture are new.
    assert!(more(&[text(&[("bald", BOLD)])]));
    assert!(more(&[text(&[("bold", BOLD)]), text(&[("bold", BOLD)])]));
    assert!(more(&[text(&[("bold", BOLD)]), picture(41)]));
    assert!(loses_more(&losses(&[picture(41)]), &losses(&[picture(42)])));
    assert!(loses_more(&losses(&[]), &losses(&[Block::Table(Table { rows: vec![vec![vec![Paragraph::default()]]], widths: vec![1] })])));
}
#[test]
fn nothing_of_a_deleted_page_is_left_in_shared_lists() {
    // Pages that have their fonts and drawings in one list, in what they are
    // in or as an object that a drawing has too: what only the deleted page
    // used goes, and what others use stays, however they get to it.
    let stream = |header: &str, s: &str| format!("<< {header} /Length {} >>\nstream\n{s}\nendstream", s.len());
    let form = |more: &str, s: &str| stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 200 200] {more}"), s);
    let text = |s: &str| format!("BT /F1 12 Tf 20 150 Td ({s}) Tj ET");
    for (shared, above) in [(true, false), (false, true)] {
        let list = "<< /Font << /F1 6 0 R /Drawn 12 0 R >> /XObject << /Gone 8 0 R /Both 9 0 R /Kept 10 0 R /Inner 11 0 R /Look 16 0 R >> /ExtGState << /Mask << /SMask << /S /Luminosity /G 15 0 R >> >> /Old << /SMask << /S /Luminosity /G 8 0 R >> >> >> /Properties << /Said 7 0 R /Stays << /ActualText (Stays) >> >> /ColorSpace << /DefaultGray /DeviceGray /OldOne [/Indexed /DeviceRGB 0 (GoneC)] >> >>";
        let (own, top) = if shared { ("/Resources 17 0 R", "") } else { ("", if above { "/Resources 17 0 R" } else { "" }) };
        let parts = [
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /DR 17 0 R /Fields [] >> >>".into(),
            format!("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 200] {top} >>"),
            format!("<< /Type /Page /Parent 2 0 R /Contents 5 0 R {own} >>"),
            format!("<< /Type /Page /Parent 2 0 R /Contents 14 0 R {own} /Annots [<< /Type /Annot /Subtype /Stamp /Rect [0 0 50 50] /AP << /N 13 0 R >> >>] >>"),
            stream("", "q /Gone Do /Both Do /Old gs Q /Span /Said BDC EMC /OldOne cs"),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
            "<< /ActualText (GoneA) >>".into(),
            form("/Resources 17 0 R", &text("GoneB")),
            form("/Resources 17 0 R", &text("Shown by both")),
            // It has no list, so it uses that of what shows it.
            form("", "/Inner Do"),
            form("/Resources << /Font << /F1 6 0 R >> >>", &text("Inside")),
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 9 9] /FontMatrix [1 0 0 1 0 0] /CharProcs << /a 18 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [9] >>".into(),
            form("", "/Look Do"),
            stream("", "/Both Do /Kept Do /Mask gs /Span /Stays BDC BT /Drawn 9 Tf (a) Tj ET EMC"),
            form("/Resources 17 0 R /Group << /S /Transparency /CS /DeviceGray >>", "0 0 200 200 re f"),
            form("/Resources << /Font << /F1 6 0 R >> >>", &text("Note")),
            list.into(),
            stream("", "9 0 d0 0 0 5 5 re f"),
        ];
        let doc = Doc::open(pdf_of(&parts), None).unwrap();
        let mut after = doc.clone();
        after.arrange(&[1]).unwrap();
        let (data, sure) = after.kept().unwrap();
        assert!(sure && after.clean().is_ok());
        let after = Doc::open(data, None).unwrap();
        let all: String = (0..60).map(|n| match after.object(n) { Obj::Stream(s) => format!("{:?} {}", s.dict, String::from_utf8_lossy(&after.data(&s).unwrap_or_default())), o => format!("{o:?}") }).collect();
        let has = |t: &str| all.contains(t) || all.contains(format!("{:?}", t.as_bytes()).trim_matches(['[', ']']));
        assert!(["GoneA", "GoneB", "GoneC"].iter().all(|t| !has(t)), "{shared} {all}");
        assert!(["Shown by both", "Inside", "Note", "Stays"].iter().all(|t| has(t)), "{shared} {all}");
        let draw = |doc: &Doc, i: usize| Engine::new().unwrap().page(doc, &doc.pages()[i], 1.).unwrap().0.encode_png().unwrap();
        assert!(draw(&doc, 1) == draw(&after, 0));
        // Without a deleted page all of it stays, also if nothing uses it.
        let mut same = doc.clone();
        same.arrange(&[1, 0]).unwrap();
        let same = Doc::open(same.kept().unwrap().0, None).unwrap();
        assert!(draw(&doc, 0) == draw(&same, 1));
    }
    // Where a page that stays can't be read, it can't be told.
    let list = "/Resources << /XObject << /Gone 7 0 R >> >>";
    let mut doc = Doc::open(pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        format!("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 200] {list} >>"),
        "<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>".into(),
        stream("", "/Gone Do"),
        stream("/Filter /Unknown", "?"),
        form("", "0 0 9 9 re f"),
    ]), None).unwrap();
    doc.arrange(&[1]).unwrap();
    assert!(!doc.kept().unwrap().1 && doc.clean().is_err());
}
#[test]
fn only_the_section_that_was_opened_is_renamed() {
    for other in [vec![], vec![42; 1024], vec![42; 9]] {
        let dir = tempfile::tempdir().unwrap();
        let (toc, read) = notebook_of(dir.path(), &["A", "B"]);
        let path = toc.with_file_name("A.one");
        fs::write(&path, &other).unwrap();
        assert!(renamed(&toc, &read, &["New", "B"]).unwrap_err().contains("isn't the section"));
        assert!(fs::read(&path).unwrap() == other && !toc.with_file_name("New.one").exists());
    }
    // A real section, but another one.
    let dir = tempfile::tempdir().unwrap();
    let (toc, read) = notebook_of(dir.path(), &["A", "B"]);
    let peer = tempfile::tempdir().unwrap();
    let other = fs::read(notebook_of(peer.path(), &["A"]).0.with_file_name("A.one")).unwrap();
    let path = toc.with_file_name("A.one");
    fs::write(&path, &other).unwrap();
    assert!(renamed(&toc, &read, &["New", "B"]).unwrap_err().contains("isn't the section"));
    assert!(fs::read(&path).unwrap() == other && !toc.with_file_name("New.one").exists());
}
#[test]
fn links_lead_to_the_file_that_was_saved() {
    // Names of folders and files that links have trouble with, each with
    // others that could be meant.
    let png = |w| tiny_skia::Pixmap::new(w, 10).unwrap().encode_png().unwrap();
    let mut folders = vec!["Images 100%", "a%20b", "./in #1", "[x] ^ (y)", "pics", "./", "", "\u{56fe}\u{7247} #2/deep"];
    if cfg!(unix) {
        folders.extend(["a|b", "a\\\\b"]);
    }
    for folder in folders {
        for dir in ["", "sub", "sub/more"] {
            for stem in ["Chart", "Chart%20test", "50%"] {
                let (_dir, root) = vault();
                fs::write(root.join(".obsidian/app.json"), format!("{{\"attachmentFolderPath\": \"{folder}\"}}")).unwrap();
                let note = obsidian::Note { path: root.join(dir).join("Note.md"), ..Default::default() };
                fs::create_dir_all(note.path.parent().unwrap()).unwrap();
                let text = obsidian::save_new(stem, ".png", &png(41), &note, &root).unwrap();
                let at = files_in(&root).into_iter().find(|p| fs::read(p).unwrap() == png(41)).unwrap();
                // The same name elsewhere, and what it is when it is read as coded.
                for (n, place) in ["", "sub", "sub/more", "other"].iter().enumerate() {
                    for name in [format!("{stem}.png"), format!("{}.png", stem.replace("%20", " "))] {
                        let p = root.join(place).join(name);
                        fs::create_dir_all(p.parent().unwrap()).unwrap();
                        if p != at {
                            fs::write(p, png(50 + n as u32)).unwrap();
                        }
                    }
                }
                let (_, read) = obsidian::read_note(&text, &note.path, &root, &obsidian::file_index(&root));
                assert_eq!(read.pictures.first().map(|p| p.0), Some(obsidian::hash(&png(41))), "{folder} {dir} {stem}: {text}");
            }
        }
    }
    // Coded or not, it is found if there is only one that it can be.
    let (_dir, root) = vault();
    fs::write(root.join("a b.png"), png(20)).unwrap();
    let shown = |text: &str| obsidian::read_note(text, &root.join("n.md"), &root, &obsidian::file_index(&root)).1.pictures.first().map(|p| p.0);
    assert!(shown("![[a%20b.png]]") == Some(obsidian::hash(&png(20))) && shown("![](a%20b.png)") == shown("![[a b.png]]"));
    fs::write(root.join("a%20b.png"), png(30)).unwrap();
    assert!(shown("![[a%20b.png]]") == Some(obsidian::hash(&png(30))) && shown("![](a%20b.png)") == Some(obsidian::hash(&png(20))));
}
fn files_in(dir: &Path) -> Vec<std::path::PathBuf> {
    fs::read_dir(dir).unwrap().flatten().flat_map(|f| if f.path().is_dir() { files_in(&f.path()) } else { vec![f.path()] }).collect()
}
#[cfg(unix)]
#[test]
fn renames_replace_nothing_on_any_drive() {
    // As on a drive that can't refuse a name that is taken, nor have a file
    // with two names.
    let dir = tempfile::tempdir().unwrap();
    let at = |n: &str| dir.path().join(n);
    for n in ["a", "b"] {
        fs::write(at(n), n).unwrap();
    }
    fs::set_permissions(at("a"), std::os::unix::fs::PermissionsExt::from_mode(0o640)).unwrap();
    let when = fs::metadata(at("a")).unwrap().modified().unwrap();
    assert!(!swap::rename_by_steps(&at("a"), &at("b")).unwrap());
    assert!(fs::read(at("a")).unwrap() == b"a" && fs::read(at("b")).unwrap() == b"b");
    assert!(swap::rename_by_steps(&at("a"), &at("c")).unwrap());
    let now = fs::metadata(at("c")).unwrap();
    assert!(!at("a").exists() && fs::read(at("c")).unwrap() == b"a" && now.modified().unwrap() == when);
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&now.permissions()) & 0o777, 0o640);
    fs::create_dir(at("one")).unwrap();
    fs::write(at("one/x"), "x").unwrap();
    fs::create_dir(at("two")).unwrap();
    assert!(!swap::rename_by_steps(&at("one"), &at("two")).unwrap() && !swap::rename_by_steps(&at("one"), &at("b")).unwrap());
    assert!(swap::rename_by_steps(&at("one"), &at("three")).unwrap() && fs::read(at("three/x")).unwrap() == b"x" && !at("one").exists());
    std::os::unix::fs::symlink("nowhere", at("link")).unwrap();
    assert!(!swap::rename_by_steps(&at("link"), &at("b")).unwrap() && swap::rename_by_steps(&at("link"), &at("link2")).unwrap());
    assert!(fs::read_link(at("link2")).unwrap() == Path::new("nowhere") && fs::symlink_metadata(at("link")).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);
}

// ----- What the audit of the third revision found -----

/// A PDF's stream, as `pdf_of` takes it.
fn stream_of(about: &str, data: &str) -> String {
    format!("<< {about} /Length {} >>\nstream\n{data}\nendstream", data.len())
}
fn holds(data: &[u8], what: &str) -> bool {
    data.windows(what.len()).any(|w| w == what.as_bytes())
}
/// Saved by adding to the file, and opened again.
fn added_to(doc: &Doc) -> Doc {
    if !doc.changed() {
        return doc.clone();
    }
    pdf::object::NO_REWRITE.set(true);
    let (data, whole) = doc.kept().unwrap();
    pdf::object::NO_REWRITE.set(false);
    assert!(!whole);
    Doc::open(data, None).unwrap()
}
#[test]
fn a_clean_copy_leaves_out_what_was_deleted_before() {
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 200 200]";
    let mut doc = Doc::open(pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 14 0 R /AcroForm << /Fields [10 0 R 11 0 R] /DR << /Font << /F1 6 0 R /T3 16 0 R /T4 17 0 R >> /XObject << /Old 8 0 R >> >> >> /StructTreeRoot 12 0 R >>".into(),
        "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 200] /Resources << /Font << /F1 6 0 R >> /XObject << /Gone 8 0 R /Stays 9 0 R >> >> >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Annots [10 0 R] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 7 0 R /Annots [11 0 R] >>".into(),
        stream_of("", "q /Gone Do Q BT (FirstText) Tj ET"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
        stream_of("", "/P << /MCID 0 >> BDC BT /F1 12 Tf 20 150 Td (Keep) Tj ET EMC q /Stays Do Q"),
        stream_of(form, "BT /F1 12 Tf 20 150 Td (GoneForm) Tj ET"),
        stream_of(form, "BT /F1 12 Tf 20 90 Td (StaysForm) Tj ET"),
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (one) /V (GoneValue) /Rect [0 0 50 20] /P 3 0 R >>".into(),
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (two) /V (StaysValue) /DA (/T3 9 Tf) /Rect [0 0 50 20] /P 4 0 R >>".into(),
        "<< /Type /StructTreeRoot /K [13 0 R 15 0 R] >>".into(),
        "<< /Type /StructElem /S /P /P 12 0 R /Pg 3 0 R /K 0 /ActualText (GoneWords) >>".into(),
        "<< /Type /Outlines /First 18 0 R /Last 18 0 R /Count 1 >>".into(),
        "<< /Type /StructElem /S /P /P 12 0 R /Pg 4 0 R /K 0 /ActualText (KeepWords) >>".into(),
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /CharProcs << /a 19 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1] >>".into(),
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /CharProcs << /a 20 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1] >>".into(),
        "<< /Title (There) /Parent 14 0 R /Dest [3 0 R /Fit] >>".into(),
        stream_of("", "1 0 d0 0 0 1 1 re f % UsedLetter"),
        stream_of("", "1 0 d0 0 0 1 1 re f % GoneLetter"),
    ]), None).unwrap();
    doc.arrange(&[1]).unwrap();
    let gone = ["GoneForm", "FirstText", "GoneValue", "GoneWords", "GoneLetter"];
    let stays = ["StaysForm", "Keep", "StaysValue", "KeepWords", "UsedLetter"];
    let again = added_to(&doc);
    for (at, doc) in [&doc, &again].into_iter().enumerate() {
        let copy = doc.clean().unwrap();
        let read = Doc::open(copy.clone(), None).unwrap();
        assert_eq!(read.pages().len(), 1);
        let text = plain(&read);
        gone.iter().for_each(|w| assert!(!holds(&text, w), "{w} is still there, {at}"));
        stays.iter().for_each(|w| assert!(holds(&text, w), "{w} is lost, {at}"));
    }
    // It is what the file holds that counts, also if nothing was changed.
    assert!(gone.iter().all(|w| holds(&plain(&again), w)));
}
/// All that leads on from a PDF's start, as one text.
fn plain(doc: &Doc) -> Vec<u8> {
    let (mut out, mut seen, mut next) = (vec![], std::collections::HashSet::new(), vec![Obj::Ref(doc.catalog().0, 0)]);
    while let Some(o) = next.pop() {
        match o {
            Obj::Ref(n, _) => if seen.insert(n) { next.push(doc.object(n)) },
            Obj::Array(a) => next.extend(a.iter().cloned()),
            Obj::Dict(d) => next.extend(d.iter().map(|v| v.1.clone())),
            Obj::Stream(s) => {
                out.extend(doc.data(&s).unwrap_or_default());
                next.extend(s.dict.iter().map(|v| v.1.clone()));
            }
            Obj::Str(s) => out.extend(s.iter().copied().chain([b'\n'])),
            _ => {}
        }
    }
    out
}
#[test]
fn a_clean_copy_knows_earlier_versions_of_a_page() {
    let parts = |text: &str| [
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Thumb 9 0 R /Resources << /Font << /F1 5 0 R >> >> >>".into(),
        stream_of("", &format!("/P << /MCID 0 >> BDC BT /F1 12 Tf 20 150 Td ({text}) Tj ET EMC /P << /MCID 1 >> BDC BT /F1 12 Tf 20 90 Td (Same) Tj ET EMC")),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
        "<< /Type /StructTreeRoot /K [7 0 R 8 0 R] >>".into(),
        "<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K 0 /ActualText (OldWords) >>".into(),
        "<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K 1 /ActualText (SameWords) >>".into(),
        stream_of("/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray", "T"),
    ];
    let mut doc = Doc::open(pdf_of(&parts("Old")), None).unwrap();
    // Another program writes the page's text with the same number.
    let Obj::Stream(new) = Doc::open(pdf_of(&parts("New")), None).unwrap().object(4) else { panic!() };
    let new = Doc::open(pdf_of(&parts("New")), None).unwrap().data(&new).unwrap();
    doc.set(4, Obj::stream(Dict::default(), &new).unwrap());
    let doc = added_to(&doc);
    let text = plain(&Doc::open(doc.clean().unwrap(), None).unwrap());
    assert!(!holds(&text, "OldWords") && holds(&text, "SameWords") && holds(&text, "New"));
    assert!(Doc::open(doc.clean().unwrap(), None).unwrap().pages()[0].dict.get("Thumb").is_null());
    // The words are for what is there now.
    let mut doc = doc;
    let now = doc.object(7).dict().with("ActualText", Obj::Str(b"NewWords"[..].into()));
    doc.set(7, now.into());
    let text = plain(&Doc::open(added_to(&doc).clean().unwrap(), None).unwrap());
    assert!(holds(&text, "NewWords") && holds(&text, "SameWords"));
}
#[test]
fn a_clean_copy_says_if_it_cannot_tell() {
    let parts = |filter: &str| pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /X 5 0 R >> >> >>".into(),
        stream_of(filter, "q Q"),
        stream_of("/Type /XObject /Subtype /Form /BBox [0 0 9 9]", "% Maybe"),
    ]);
    let clean = |filter: &str| Doc::open(parts(filter), None).unwrap().clean();
    assert!(!holds(&clean("").unwrap(), "Maybe"));
    assert!(clean("/Filter /Unknown").is_err());
}
#[test]
fn what_showed_a_removed_note_goes_with_it() {
    let look = "/Type /XObject /Subtype /Form /BBox [0 0 100 40]";
    let doc = Doc::open(pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] /Resources << /XObject << /A 6 0 R /B 7 0 R /C 8 0 R >> /Font << /F1 9 0 R >> >> >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [5 0 R 10 0 R] >>".into(),
        stream_of("", "q /B Do Q"),
        "<< /Type /Annot /Subtype /FreeText /Rect [0 0 100 40] /Contents (OneNote) /AP << /N 6 0 R >> >>".into(),
        stream_of(look, "BT /F1 12 Tf 10 10 Td (OneNote) Tj ET /C Do"),
        stream_of(look, "BT /F1 12 Tf 10 10 Td (PageForm) Tj ET"),
        stream_of(look, "BT /F1 12 Tf 10 10 Td (InsideOne) Tj ET"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        "<< /Type /Annot /Subtype /Stamp /Rect [0 0 100 40] /AP << /N 7 0 R >> >>".into(),
    ]), None).unwrap();
    let page = doc.pages()[0].clone();
    let check = |doc: &Doc, lost: bool| {
        let (data, whole) = doc.kept().unwrap();
        assert!(whole);
        for data in [data, doc.clean().unwrap()] {
            let text = plain(&Doc::open(data, None).unwrap());
            assert!(holds(&text, "PageForm"));
            assert!(["OneNote", "InsideOne"].iter().all(|w| holds(&text, w) != lost));
        }
    };
    let mut removed = doc.clone();
    edit::remove(&mut removed, &page, 5);
    check(&removed, true);
    // A note that only looks different now.
    let mut other = doc.clone();
    let new = other.add(Obj::stream(Dict::new([("Type", Obj::name("XObject")), ("Subtype", Obj::name("Form")), ("BBox", Obj::nums([0., 0., 9., 9.]))]), b"% New").unwrap());
    let note = other.object(5).dict().with("Contents", Obj::Str(b"Two"[..].into())).with("AP", Dict::new([("N", new)]).into());
    other.set(5, note.into());
    check(&other, true);
    // One that stays takes nothing with it.
    let mut stays = doc.clone();
    edit::remove(&mut stays, &page, 10);
    check(&stays, false);
}
#[test]
fn a_kind_of_text_is_no_name_in_a_list() {
    for (mark, used) in [("/Span << /MCID 0 >> BDC", false), ("/Span << /MCID 0 >> DP /Span BMC", false), ("/P /Span BDC", true), ("/P /Span DP /P BMC", true)] {
        let mut doc = Doc::open(pdf_of(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 200] /Resources << /Properties << /Span 7 0 R >> >> >>".into(),
            "<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>".into(),
            "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>".into(),
            stream_of("", "/P /Span BDC 20 20 40 40 re f EMC"),
            stream_of("", &format!("{mark} 50 50 10 10 re f EMC")),
            "<< /ActualText (OnlyOnFirst) >>".into(),
        ]), None).unwrap();
        doc.arrange(&[1]).unwrap();
        for data in [doc.kept().unwrap().0, doc.clean().unwrap()] {
            assert_eq!(holds(&plain(&Doc::open(data, None).unwrap()), "OnlyOnFirst"), used, "{mark}");
        }
    }
}
#[test]
fn a_closed_section_is_only_renamed_if_it_is_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let (toc, first) = notebook_of(dir.path(), &["A", "B"]);
    let (one, two) = (Password::new("one"), Password::new("two"));
    for s in &first {
        let data = onenote_write::section_file(s, Some(if s.name == "A" { &one } else { &two })).unwrap().0;
        fs::write(toc.with_file_name(format!("{}.one", s.name)), data).unwrap();
    }
    let mut read = onenote::open(&toc, Some(&two)).unwrap().unwrap();
    assert!(onenote::is_closed(&read[0]) && !onenote::is_closed(&read[1]));
    let rename = |read: &[onenote::Section], to: &str| {
        let kept: Vec<_> = read.iter().map(|s| {
            let mut section = s.clone();
            section.pages.iter_mut().for_each(|p| p.origin.clean = true);
            if onenote::is_closed(s) {
                section.name = to.into();
            }
            onenote_write::Kept { section, was: s.name.clone(), known: onenote_write::page_ids(s), closed: onenote::is_closed(s) }
        }).collect();
        onenote_write::write_in_place(&toc, &kept, Some(&two), false).map(|_| ()).map_err(|e| e.to_string())
    };
    let at = |n: &str| toc.with_file_name(format!("{n}.one"));
    // As it was opened, and again with its new name.
    rename(&read, "New").unwrap();
    read[0].name = "New".into();
    rename(&read, "Newer").unwrap();
    read[0].name = "Newer".into();
    assert!(at("Newer").is_file() && !at("A").exists() && !at("New").exists());
    let opened = onenote::open(&toc, Some(&one)).unwrap().unwrap();
    assert!(opened.iter().any(|s| s.name == "Newer" && s.pages[0].title == "Page of A"));
    // Other sections in its place, closed with the same password or not.
    let good = fs::read(at("Newer")).unwrap();
    let mut others = vec![onenote_write::section_file(&first[1], Some(&one)).unwrap().0, onenote_write::section_file(&first[1], None).unwrap().0];
    let mut changed = good.clone();
    *changed.last_mut().unwrap() ^= 1;
    others.push(changed);
    for other in others {
        fs::write(at("Newer"), &other).unwrap();
        assert!(rename(&read, "Last").unwrap_err().contains("Open the notebook again"));
        assert!(fs::read(at("Newer")).unwrap() == other && !at("Last").exists());
    }
    fs::write(at("Newer"), good).unwrap();
    rename(&read, "Last").unwrap();
}
#[test]
fn a_link_is_read_as_markdown_before_it_is_used() {
    let (_dir, root) = vault();
    let png = |w| tiny_skia::Pixmap::new(w, 10).unwrap().encode_png().unwrap();
    let pairs = [("R&amp;D #1", "R&D #1"), ("a&#35;b", "a#b"), ("$x$ #", "x #"), ("&copy; [1]", "\u{a9} [1]"), ("R&amp;D", "R&D"), ("a*b* #~~c~~", "ab #c")];
    for (i, (name, other)) in pairs.into_iter().enumerate().filter(|p| !cfg!(windows) || !p.1.0.contains('*')) {
        let note = obsidian::Note { path: root.join("n.md"), ..Default::default() };
        fs::write(root.join(".obsidian/app.json"), format!("{{\"attachmentFolderPath\":\"{name}\"}}")).unwrap();
        fs::create_dir_all(root.join(other)).unwrap();
        let (ours, theirs) = (png(32 + i as u32), png(64 + i as u32));
        fs::write(root.join(other).join("Chart$1$.png"), theirs).unwrap();
        let text = obsidian::save_new("Chart$1$", ".png", &ours, &note, &root).unwrap();
        for text in [text.clone(), format!("It costs $5 and {text} or $6 & `more`")] {
            let (_, read) = obsidian::read_note(&text, &note.path, &root, &obsidian::file_index(&root));
            assert_eq!(read.pictures.first().map(|p| p.0), Some(obsidian::hash(&ours)), "{text}");
        }
    }
}
#[cfg(unix)]
#[test]
fn a_rename_by_steps_leaves_what_others_put_there() {
    let dir = tempfile::tempdir().unwrap();
    let at = |n: &str| dir.path().join(n);
    let between = |f: Box<dyn FnOnce()>| swap::BEFORE_DONE.set(Some(f));
    let read = |n: &str| fs::read_to_string(at(n)).ok();
    // Another program replaces the new file, or writes to it.
    fs::write(at("a"), "ours").unwrap();
    for replace in [true, false] {
        let to = at("b");
        between(Box::new(move || {
            if replace {
                fs::remove_file(&to).unwrap();
            }
            fs::write(to, "theirs").unwrap();
        }));
        assert!(swap::rename_by_steps(&at("a"), &at("b")).unwrap_err().to_string().contains("both files"));
        assert!(read("a").unwrap() == "ours" && read("b").unwrap() == "theirs");
        fs::remove_file(at("b")).unwrap();
    }
    // It changes the old one: the copy goes, unless that isn't ours any more.
    let from = at("a");
    between(Box::new(move || fs::write(from, "changed").unwrap()));
    assert!(swap::rename_by_steps(&at("a"), &at("b")).is_err());
    assert!(read("a").unwrap() == "changed" && read("b").is_none());
    let (from, to) = (at("a"), at("b"));
    between(Box::new(move || {
        fs::write(from, "again").unwrap();
        fs::remove_file(&to).unwrap();
        fs::write(to, "theirs").unwrap();
    }));
    assert!(swap::rename_by_steps(&at("a"), &at("b")).is_err());
    assert!(read("a").unwrap() == "again" && read("b").unwrap() == "theirs");
    fs::remove_file(at("b")).unwrap();
    assert!(swap::rename_by_steps(&at("a"), &at("b")).unwrap() && read("b").unwrap() == "again" && read("a").is_none());
}

// ----- What the audit of the fourth revision found -----

/// A page with text, what that reads as and a small picture of it.
fn tagged_page() -> Doc {
    Doc::open(pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Thumb 8 0 R /PieceInfo << /App << /Private 9 0 R >> >> /Annots [10 0 R] /Resources << /Font << /F1 5 0 R >> /XObject << /Im 11 0 R >> >> >>".into(),
        stream_of("", "/P << /MCID 0 >> BDC BT /F1 12 Tf 20 150 Td (OldText) Tj ET EMC /P << /MCID 1 >> BDC BT /F1 12 Tf 20 90 Td (Same) Tj ET EMC /F << /MCID 2 >> BDC q 20 0 0 20 9 9 cm /Im Do Q EMC"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        "<< /Type /StructTreeRoot /K [7 0 R 12 0 R 13 0 R 14 0 R] >>".into(),
        "<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K 0 /ActualText (OldWords) /Alt (OldAlt) >>".into(),
        stream_of("/Width 8 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray", "OldThumb"),
        "<< /Notes (OldPrivate) >>".into(),
        "<< /Type /Annot /Subtype /Text /Rect [0 0 20 20] /Contents (OldNote) /P 3 0 R >>".into(),
        stream_of("/Type /XObject /Subtype /Image /Width 6 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray", "OldPic"),
        "<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K 1 /ActualText (SameWords) >>".into(),
        "<< /Type /StructElem /S /Figure /P 6 0 R /Pg 3 0 R /K 2 /Alt (OldFigure) >>".into(),
        "<< /Type /StructElem /S /Annot /P 6 0 R /Pg 3 0 R /K << /Type /OBJR /Obj 10 0 R >> /Alt (AboutNote) >>".into(),
    ]), None).unwrap()
}
fn other_text() -> Obj {
    Obj::stream(Dict::default(), b"/P << /MCID 0 >> BDC BT /F1 12 Tf 20 150 Td (NewText) Tj ET EMC /P << /MCID 1 >> BDC BT /F1 12 Tf 20 90 Td (Same) Tj ET EMC /F << /MCID 2 >> BDC q 20 0 0 20 9 9 cm /Im Do Q EMC").unwrap()
}
fn text_obj(s: &str) -> Obj {
    Obj::Str(s.as_bytes().into())
}
/// What a file saved as another has of these, one letter each: `+` if it is there.
fn left_of(doc: &Doc, words: &[&str]) -> String {
    let text = plain(&Doc::open(doc.clean().unwrap(), None).unwrap());
    words.iter().map(|w| if holds(&text, w) { '+' } else { '-' }).collect()
}
#[test]
fn old_words_go_however_they_were_written_again() {
    let all = ["OldWords", "OldAlt", "SameWords", "OldFigure", "AboutNote", "OldThumb", "OldPrivate"];
    // Nothing changed, or only what has nothing to do with it.
    let doc = tagged_page();
    assert_eq!(left_of(&doc, &all), "+++++++");
    let mut more = doc.clone();
    more.set(1, doc.object(1).dict().with("Lang", text_obj("en")).into());
    more.set(4, doc.object(4));
    assert_eq!(left_of(&added_to(&more), &all), "+++++++");
    let ways: [fn(&mut Doc); 7] = [
        |_| {},
        // The same again, in the same place or in another.
        |d| (1..15).filter(|n| *n != 4).for_each(|n| d.set(n, d.object(n))),
        |d| {
            let new = d.add(d.object(7));
            d.set(6, d.object(6).dict().with("K", Obj::list([new, Obj::Ref(12, 0), Obj::Ref(13, 0), Obj::Ref(14, 0)])).into());
        },
        |d| {
            let (a, b) = (d.add(d.object(8)), d.add(d.object(9)));
            d.set(3, d.object(3).dict().with("Thumb", a).with("PieceInfo", Dict::new([("App", Dict::new([("Private", b)]).into())]).into()).into());
        },
        // Words that are an object of their own now.
        |d| {
            let (a, b) = (d.add(text_obj("OldWords")), d.add(text_obj("OldAlt")));
            d.set(7, d.object(7).dict().with("ActualText", a).with("Alt", b).into());
        },
        // In the element that it is part of.
        |d| d.set(6, d.object(6).dict().with("K", Obj::list([d.object(7), Obj::Ref(12, 0), Obj::Ref(13, 0), Obj::Ref(14, 0)])).into()),
        |d| {
            let content = d.add(d.object(4));
            d.set(3, d.object(3).dict().with("Contents", Obj::list([content])).into());
        },
    ];
    for (i, way) in ways.into_iter().enumerate() {
        let mut d = doc.clone();
        d.set(4, other_text());
        way(&mut d);
        assert_eq!(left_of(&d, &all), "--+++--", "at once, {i}");
        assert_eq!(left_of(&added_to(&d), &all), "--+++--", "opened again, {i}");
        // Written again in a version of its own.
        let mut e = doc.clone();
        e.set(4, other_text());
        let mut e = added_to(&e);
        way(&mut e);
        assert_eq!(left_of(&added_to(&e), &all), "--+++--", "later, {i}");
    }
}
#[test]
fn what_tells_nothing_is_not_about_a_numbered_part() {
    // As LibreOffice writes a picture, which it draws outside of them.
    let all = ["OldWords", "SameWords", "OldFigure"];
    let mut doc = tagged_page();
    doc.set(13, doc.object(13).dict().with("K", Obj::Null).into());
    let doc = Doc::open(doc.clean().unwrap(), None).unwrap();
    let with = |content: &str| {
        let mut d = doc.clone();
        d.set(4, Obj::stream(Dict::default(), content.as_bytes()).unwrap());
        (left_of(&d, &all), left_of(&added_to(&d), &all))
    };
    let (a, b) = ("/P << /MCID 0 >> BDC BT /F1 12 Tf 20 150 Td", "Tj ET EMC /P << /MCID 1 >> BDC BT /F1 12 Tf 20 90 Td (Same) Tj ET EMC /F << /MCID 2 >> BDC q 20 0 0 20 9 9 cm /Im Do Q EMC");
    assert_eq!(with(&format!("{a} (NewText) {b}")), ("-++".into(), "-++".into()));
    assert_eq!(with(&format!("{a} (OldText) {b} 1 1 9 9 re f")), ("++-".into(), "++-".into()));
    // It did tell before.
    let mut d = tagged_page();
    d.set(4, other_text());
    d.set(7, d.object(7).dict().with("K", Obj::Null).into());
    assert_eq!((left_of(&d, &all), left_of(&added_to(&d), &all)), ("-++".into(), "-++".into()));
}
#[test]
fn new_words_stay_beside_old_ones() {
    let all = ["NewWords", "OldWords", "OldAlt", "NewThumb", "OldThumb", "OldPrivate"];
    let mut d = tagged_page();
    d.set(4, other_text());
    d.set(7, d.object(7).dict().with("ActualText", text_obj("NewWords")).into());
    let Obj::Stream(thumb) = d.object(8) else { panic!() };
    d.set(8, Obj::stream(thumb.dict.clone(), b"NewThumb").unwrap());
    assert_eq!(left_of(&added_to(&d), &all), "+--+--");
    // Made before the text was changed, they are old all the same.
    let mut d = tagged_page();
    d.set(7, d.object(7).dict().with("ActualText", text_obj("NewWords")).into());
    d.set(8, Obj::stream(thumb.dict.clone(), b"NewThumb").unwrap());
    let mut d = added_to(&d);
    d.set(4, other_text());
    assert_eq!(left_of(&added_to(&d), &all), "------");
}
#[test]
fn another_picture_or_note_takes_its_words_along() {
    let all = ["OldWords", "SameWords", "OldFigure", "AboutNote", "OldThumb"];
    let mut d = tagged_page();
    let Obj::Stream(pic) = d.object(11) else { panic!() };
    d.set(11, Obj::stream(pic.dict.clone(), b"NewPic").unwrap());
    assert_eq!((left_of(&d, &all), left_of(&added_to(&d), &all)), ("++-+-".into(), "++-+-".into()));
    let mut d = tagged_page();
    d.set(10, d.object(10).dict().with("Contents", text_obj("NewNote")).into());
    assert_eq!((left_of(&d, &all), left_of(&added_to(&d), &all)), ("+++--".into(), "+++--".into()));
    // Only moved.
    let mut d = tagged_page();
    d.set(10, d.object(10).dict().with("Rect", Obj::nums([5., 5., 25., 25.])).into());
    assert_eq!(left_of(&added_to(&d), &all), "++++-");
}
#[test]
fn every_earlier_version_counts() {
    let all = ["OldWords", "SameWords", "OldThumb"];
    let mut d = tagged_page();
    d.set(4, other_text());
    let mut data = added_to(&d).kept().unwrap().0;
    for i in 0..1200 {
        // As another program adds to it.
        let (at, before) = (data.len(), data.windows(9).rposition(|w| w == b"startxref").unwrap());
        let before: usize = std::str::from_utf8(&data[before + 9..]).unwrap().split_whitespace().next().unwrap().parse().unwrap();
        data.extend(format!("1 0 obj\n<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R /N {i} >>\nendobj\n").bytes());
        let list = data.len();
        data.extend(format!("xref\n1 1\n{at:010} 00000 n \ntrailer\n<< /Size 20 /Root 1 0 R /Prev {before} >>\nstartxref\n{list}\n%%EOF\n").bytes());
    }
    let started = std::time::Instant::now();
    assert_eq!(left_of(&Doc::open(data.clone(), None).unwrap(), &all), "-+-");
    assert!(started.elapsed().as_secs() < 20);
    // The way back to them is lost: that can't be told any more.
    let end = data.windows(6).rposition(|w| w == b"/Prev ").unwrap();
    data[end..end + 5].copy_from_slice(b"/Gone");
    assert!(Doc::open(data, None).unwrap().clean().is_err());
}
#[test]
fn a_section_that_cannot_be_read_is_not_renamed() {
    let dir = tempfile::tempdir().unwrap();
    let (toc, mut read) = notebook_of(dir.path(), &["A", "B"]);
    read[0].pages = vec![onenote::Page { origin: Default::default(), ..onenote::blank_page("Untitled page") }];
    assert!(onenote_write::page_ids(&read[0]).is_empty());
    let path = toc.with_file_name("A.one");
    let whole = fs::read(&path).unwrap();
    for other in [whole[..1024].to_vec(), whole] {
        fs::write(&path, &other).unwrap();
        assert!(renamed(&toc, &read, &["New", "B"]).unwrap_err().contains("isn't the section"));
        assert!(fs::read(&path).unwrap() == other && !toc.with_file_name("New.one").exists());
    }
}
#[test]
fn saving_as_another_pdf_leaves_out_what_it_had() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("a.pdf"), dir.path().join("b.pdf"));
    let mut d = tagged_page();
    d.set(4, other_text());
    let Obj::Ref(field, _) = d.add(Dict::new([("FT", Obj::name("Sig")), ("T", text_obj("s")), ("V", Dict::new([("Type", Obj::name("Sig"))]).into())]).into()) else { panic!() };
    let form = Dict::new([("SigFlags", 1.into()), ("Fields", Obj::list([Obj::Ref(field, 0)]))]);
    let plain_file = added_to(&d).kept().unwrap().0;
    d.set(1, d.object(1).dict().with("AcroForm", form.into()).into());
    let signed_file = added_to(&d).kept().unwrap().0;
    let old = ["OldText", "OldWords", "OldThumb"];
    let has = |p: &Path| old.map(|w| holds(&fs::read(p).unwrap(), w) || holds(&plain(&Doc::open(fs::read(p).unwrap(), None).unwrap()), w));
    for (file, signed) in [(plain_file, false), (signed_file, true)] {
        fs::write(&from, &file).unwrap();
        let drafts = tempfile::tempdir().unwrap();
        let mut v = load_pdf(&from, Some(drafts.path().into()));
        // Saved as another it is written anew, whatever was changed.
        assert!(!v.signed(false) && v.signed(true) == signed);
        v.save(Some(&to)).unwrap();
        assert_eq!(has(&to), [false; 3]);
        assert!(fs::read(&from).unwrap() == file && has(&from) == [true; 3]);
        // What is changed after that is saved to the new one, which stays so.
        v.command(Cmd::TurnRight);
        assert!(v.dirty() && !v.signed(false));
        v.save(None).unwrap();
        assert_eq!(has(&to), [false; 3]);
        assert_eq!(Doc::open(fs::read(&to).unwrap(), None).unwrap().pages()[0].turn, 90);
        v.command(Cmd::TurnRight);
        // Nor does the copy that is kept in case of a crash have it.
        v.keep(true);
        let kept = fs::read_dir(drafts.path()).unwrap().flatten().filter_map(|e| fs::read(e.path()).ok()).max_by_key(Vec::len).unwrap();
        let at = kept.windows(5).position(|w| w == b"%PDF-").unwrap();
        let text = plain(&Doc::open(kept[at..].to_vec(), None).unwrap());
        assert!(holds(&text, "NewText") && old.iter().all(|w| !holds(&text, w)));
        assert!(v.finish().is_ok());
        assert_eq!(has(&to), [false; 3]);
        fs::remove_file(&to).unwrap();
    }
}

#[test]
fn the_ribbon_for_a_pdf_has_each_tool_once() {
    for w in [700, 816, 1026, 1080, 1900] {
        let mut all = vec![];
        crate::shared::pdf_ribbon_boxes(w, |id, x, y, width, h| all.push((id, x, y, x + width, y + h)));
        let mut names: Vec<_> = all.iter().map(|b| b.0).collect();
        let mut slots: Vec<_> = pdf::view::RIBBON.iter().map(|s| s.0).collect();
        names.sort_unstable();
        slots.sort_unstable();
        assert_eq!(names, slots);
        for (i, a) in all.iter().enumerate() {
            assert!(a.1 >= 0 && a.3 <= w && a.3 - a.1 >= 20 && a.2 >= 42 && a.4 <= 123, "{a:?} in {w}");
            assert!(all[i + 1..].iter().all(|b| a.3 <= b.1 || b.3 <= a.1 || a.4 <= b.2 || b.4 <= a.2), "{a:?} in {w}");
        }
    }
    assert!(!pdf::view::RIBBON.iter().any(|s| s.1 == Cmd::Use(pdf::view::Tool::Select)));
}

// ----- Encryption of PDFs -----

#[test]
fn a_pdf_can_be_encrypted_and_opened_again() {
    let (one, two) = (Password::new("one"), Password::new("zwei \u{e4}"));
    let open = |data: &[u8], p: Option<&Password>| Doc::open(data.to_vec(), p);
    let words = ["OldText", "OldWords", "OldNote", "OldPrivate"];
    let has = |doc: &Doc| words.iter().all(|w| holds(&plain(doc), w));
    let look = |doc: &Doc| Engine::new().unwrap().page(doc, &doc.pages()[0], 1.).unwrap().0.data().to_vec();
    let mut doc = tagged_page();
    assert!(!doc.is_locked() && doc.is_owned() && doc.lock(None).is_ok() && !doc.is_relocked());
    doc.lock(Some(&one)).unwrap();
    for (data, whole) in [doc.kept().unwrap(), doc.copied().unwrap()] {
        assert!(whole && words.iter().all(|w| !holds(&data, w)));
        assert_eq!(open(&data, None).err().as_deref(), Some(crypt::LOCKED));
        assert_eq!(open(&data, Some(&two)).err().as_deref(), Some(crypt::WRONG));
        let mut again = open(&data, Some(&one)).unwrap();
        assert!(has(&again) && again.is_locked() && again.is_owned() && !again.is_relocked() && look(&again) == look(&doc));
        // Saved as it is, it keeps its password.
        again.set(7, again.object(7).dict().with("Alt", text_obj("More")).into());
        let same = again.kept().unwrap().0;
        assert!(open(&same, None).is_err() && holds(&plain(&open(&same, Some(&one)).unwrap()), "More"));
        // Another password, and none.
        again.lock(Some(&two)).unwrap();
        let other = again.kept().unwrap().0;
        assert!(open(&other, Some(&one)).is_err());
        let mut other = open(&other, Some(&two)).unwrap();
        assert!(words.iter().filter(|w| **w != "OldAlt").all(|w| holds(&plain(&other), w)) && look(&other) == look(&doc));
        other.lock(None).unwrap();
        assert!(!other.is_locked());
        let none = open(&other.kept().unwrap().0, None).unwrap();
        assert!(has(&none) && !none.is_locked() && look(&none) == look(&doc));
    }
}
#[test]
fn a_packed_part_ends_where_it_says() {
    // Some programs write nothing between the data and its end, and the data
    // can end like a line does.
    let inner = b"9 0 << /Title (Whole) /Last (End) >> % the end";
    for end in ["\n", "\r", "\r\n"] {
        for length in ["direct", "8 0 R"] {
            let pack = [&inner[..], end.as_bytes()].concat();
            let mut out = b"%PDF-1.5\n".to_vec();
            let mut at = vec![];
            let size = if length == "direct" { pack.len().to_string() } else { length.into() };
            for (i, part) in ["<< /Type /Catalog /Pages 2 0 R /Info2 9 0 R >>".to_owned(), "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 9 9] >>".into(), "<< /Type /Page /Parent 2 0 R >>".into(), format!("{}", pack.len())].into_iter().enumerate() {
                at.push(([1, 2, 3, 8][i], out.len()));
                out.extend(format!("{} 0 obj\n{part}\nendobj\n", [1, 2, 3, 8][i]).bytes());
            }
            at.push((7, out.len()));
            out.extend(format!("7 0 obj\n<< /Type /ObjStm /N 1 /First 4 /Length {size} >>\nstream\n").bytes());
            out.extend_from_slice(&pack);
            out.extend_from_slice(b"endstream\nendobj\n");
            let list = out.len();
            at.push((10, list));
            let rows: Vec<u8> = (0..11u32).flat_map(|n| match at.iter().find(|a| a.0 == n) {
                Some(a) => [&[1][..], &(a.1 as u32).to_be_bytes(), &[0]].concat(),
                None if n == 9 => [&[2][..], &7u32.to_be_bytes(), &[0]].concat(),
                None => vec![0; 6],
            }).collect();
            out.extend(format!("10 0 obj\n<< /Type /XRef /Size 11 /W [1 4 1] /Root 1 0 R /Length {} >>\nstream\n", rows.len()).bytes());
            out.extend(rows);
            out.extend(format!("\nendstream\nendobj\nstartxref\n{list}\n%%EOF\n").bytes());
            let doc = Doc::open(out, None).unwrap();
            assert_eq!(doc.packed_size(9), Some(pack.len()), "{end:?} {length}");
            assert_eq!(doc.object(9).dict().get("Last").string(), "End");
        }
    }
}
/// The same file, as if its owner had another password.
fn restricted(mut data: Vec<u8>) -> Vec<u8> {
    let at = data.windows(4).position(|w| w == b"/O <").unwrap() + 4;
    data[at..at + 8].copy_from_slice(b"00000000");
    data
}
#[test]
fn only_the_owner_changes_the_encryption_of_a_pdf() {
    let p = Password::new("user");
    let mut doc = tagged_page();
    doc.lock(Some(&p)).unwrap();
    let data = restricted(doc.kept().unwrap().0);
    let mut doc = Doc::open(data, Some(&p)).unwrap();
    assert!(doc.is_locked() && !doc.is_owned());
    assert!(doc.lock(None).is_err() && doc.lock(Some(&p)).is_err() && doc.own(&p).is_err() && doc.own(&Password::new("")).is_err());
    assert!(!doc.is_relocked() && !doc.is_owned());
}
#[test]
fn what_says_that_it_is_not_encrypted_stays_readable() {
    let doc = Doc::open(pdf_of(&[
        "<< /Type /Catalog /Pages 2 0 R /Metadata 5 0 R >>".into(),
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 200 200] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".into(),
        stream_of("/Filter [/Crypt] /DecodeParms [<< /Name /Identity >>]", "q Q % OwnWay"),
        stream_of("/Type /Metadata /Subtype /XML", "<x>About</x>"),
    ]), None).unwrap();
    let p = Password::new("p");
    let mut locked = doc.clone();
    locked.lock(Some(&p)).unwrap();
    let data = locked.kept().unwrap().0;
    assert!(!holds(&data, "OwnWay") && !holds(&data, "About") && !holds(&data, "Crypt]"));
    let mut again = Doc::open(data, Some(&p)).unwrap();
    assert!(holds(&plain(&again), "OwnWay") && holds(&plain(&again), "About"));
    again.lock(None).unwrap();
    let text = plain(&Doc::open(again.kept().unwrap().0, None).unwrap());
    assert!(holds(&text, "OwnWay") && holds(&text, "About"));
}
#[test]
fn encryption_of_an_open_pdf_is_a_change_like_others() {
    let dir = tempfile::tempdir().unwrap();
    let (at, drafts) = (dir.path().join("a.pdf"), dir.path().join("drafts"));
    fs::create_dir(&drafts).unwrap();
    let file = tagged_page().kept().unwrap().0;
    fs::write(&at, &file).unwrap();
    let (one, two) = (Password::new("one"), Password::new("two"));
    let open = |p: Option<&Password>| Doc::open(fs::read(&at).unwrap(), p);
    let mut v = load_pdf(&at, Some(drafts.clone()));
    v.lock(Some(&one)).unwrap();
    assert!(v.locked() && v.dirty());
    v.command(Cmd::Undo);
    assert!(!v.locked() && !v.dirty());
    v.command(Cmd::Redo);
    assert!(v.locked() && v.dirty());
    // After a crash the unsaved changes ask for their own password.
    v.command(Cmd::TurnRight);
    v.keep(true);
    drop(v);
    let text = fs::read_dir(&drafts).unwrap().flatten().filter_map(|e| fs::read(e.path()).ok()).max_by_key(Vec::len).unwrap();
    assert!(!holds(&text, "OldText"));
    let asks = |v: &View| v.todo.iter().any(|t| matches!(t, pdf::view::Do::Draft));
    let mut v = load_pdf(&at, Some(drafts.clone()));
    assert!(asks(&v) && !v.dirty() && !v.locked());
    // Left for later, and not lost by using the file in the meantime.
    v.keep(true);
    v.open_draft(None).unwrap();
    v.finish().unwrap();
    drop(v);
    let mut v = load_pdf(&at, Some(drafts.clone()));
    assert!(asks(&v) && v.open_draft(Some(&two)).is_err() && !v.dirty());
    v.open_draft(Some(&one)).unwrap();
    assert!(v.dirty() && v.locked());
    v.save(None).unwrap();
    assert!(open(None).is_err() && open(Some(&one)).unwrap().pages()[0].turn == 90);
    assert!(fs::read_dir(&drafts).unwrap().flatten().all(|e| fs::read(e.path()).map_or(true, |d| d.len() < 100)));
    // The next changes are saved with it, and undoing goes back to none.
    v.command(Cmd::TurnRight);
    v.save(None).unwrap();
    assert!(open(None).is_err() && open(Some(&one)).unwrap().pages()[0].turn == 180);
    v.lock(Some(&two)).unwrap();
    v.save(None).unwrap();
    assert!(open(Some(&one)).is_err() && open(Some(&two)).is_ok());
    v.lock(None).unwrap();
    v.save(None).unwrap();
    assert!(open(None).unwrap().pages()[0].turn == 180 && !v.locked() && !v.dirty());
    v.command(Cmd::Undo);
    v.save(None).unwrap();
    assert!(v.locked() && open(Some(&two)).is_ok() && open(None).is_err());
}
#[test]
fn a_signed_pdf_is_encrypted_after_a_question() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("a.pdf");
    let mut d = tagged_page();
    let Obj::Ref(field, _) = d.add(Dict::new([("FT", Obj::name("Sig")), ("T", text_obj("s")), ("V", Dict::new([("Type", Obj::name("Sig"))]).into())]).into()) else { panic!() };
    d.set(1, d.object(1).dict().with("AcroForm", Dict::new([("SigFlags", 1.into()), ("Fields", Obj::list([Obj::Ref(field, 0)]))]).into()).into());
    fs::write(&at, d.kept().unwrap().0).unwrap();
    let mut v = load_pdf(&at, None);
    let p = Password::new("p");
    v.lock(Some(&p)).unwrap();
    assert!(v.signed(false) && v.sign_question(false).1.contains("written anew"));
    v.save(None).unwrap();
    let data = fs::read(&at).unwrap();
    assert!(!holds(&data, "OldText") && Doc::open(data.clone(), None).is_err() && Doc::open(data, Some(&p)).is_ok());
    // It isn't asked again.
    v.command(Cmd::TurnRight);
    assert!(v.dirty() && !v.signed(false));
}
