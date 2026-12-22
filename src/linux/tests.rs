//! Editor tests on a real GTK buffer. They need a display (for example
//! `xvfb-run cargo test`) and are skipped without one. GTK must be used from
//! one thread, so the workflows run in a single test.
use crate::{
    edit::{Editor, Item, BOLD, ITALIC},
    files::{self, Content},
    odt::{Block, Font, Paragraph, Text},
    preserve,
};
use gtk::{glib, prelude::*};

fn pump() {
    let ctx = glib::MainContext::default();
    for _ in 0..50 {
        while ctx.iteration(false) {}
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
fn text(doc: &Text) -> String {
    crate::edit::plain_text(doc)
}
fn para(doc: &Text, i: usize) -> &Paragraph {
    match &doc[i] {
        Block::Para(p) => p,
        b => panic!("block {i} is not a paragraph: {b:?}"),
    }
}
fn type_text(e: &Editor, s: &str) {
    for c in s.chars() {
        e.buffer.begin_user_action();
        e.buffer.insert_at_cursor(&c.to_string());
        e.buffer.end_user_action();
    }
}

#[test]
fn editor_workflows() {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("skipped: no display");
        return;
    }
    gtk::init().unwrap();
    super::style::install();
    round_trip_is_stable();
    typing_inherits_format_and_undoes();
    formatting_and_history();
    paragraphs_and_lists();
    tables();
    links_and_find();
    original_layout_is_kept();
    rich_text_files();
    clipboard();
    pictures();
    printing();
    embedded_files();
    files_by_content();
    prompt_answers_once();
    notebook_edits();
    notebook_pictures();
    free_pictures();
    jxl_pictures();
    let application = gtk::Application::new(
        Some("io.github.arcana42.WordpadPlusPlus.Tests"),
        gtk::gio::ApplicationFlags::NON_UNIQUE,
    );
    application.register(None::<&gtk::gio::Cancellable>).unwrap();
    super::window::remembered_settings(&application);
    super::window::utf8_files_and_versions(&application);
    super::window::drawing_on_the_page(&application);
}

/// On notebook pages a picture can be placed anywhere on the page: it
/// leaves the text, shows over the page where it was put, moves, undoes,
/// deletes, follows the zoom, and keeps its place in each OneNote format.
fn free_pictures() {
    use crate::onenote::{Page, Section};
    let line = |t: &str| {
        let mut p = Paragraph::default();
        p.runs.push((crate::odt::Font::default(), t.to_owned()));
        p
    };
    let png = {
        let mut pixmap = tiny_skia::Pixmap::new(120, 80).unwrap();
        pixmap.fill(tiny_skia::Color::from_rgba8(30, 90, 200, 255));
        pixmap.encode_png().unwrap()
    };
    let mut with_picture = line("Picture here");
    let mut pic = crate::pages::picture(png.clone(), false).unwrap();
    pic.width = 1800;
    pic.height = 1200;
    with_picture.extra.images.push(pic);
    let show = |blocks: Vec<Block>| {
        let e = Editor::new(Content::Document(blocks)).unwrap();
        e.set_free_pictures(true);
        let window = gtk::Window::new();
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&e.view));
        window.set_child(Some(&scroll));
        window.set_default_size(800, 600);
        window.present();
        pump();
        e.sync_floats();
        pump();
        (e, window)
    };
    let text = |e: &Editor| {
        let (a, b) = e.buffer.bounds();
        e.buffer.slice(&a, &b, true).to_string()
    };
    let placeholder = |e: &Editor| text(e).chars().position(|c| c == '\u{fffc}').map(|i| i as i32);
    let placed = |doc: &[Block]| -> Vec<(i32, i32)> {
        doc.iter()
            .filter_map(|b| match b { Block::Para(p) => Some(&p.extra.images), _ => None })
            .flatten()
            .filter_map(|p| p.at)
            .collect()
    };
    // Where the floating pictures are drawn, in buffer pixels, with size.
    let shown = |e: &Editor| -> Vec<(i32, i32, i32, i32)> {
        e.sync_floats();
        pump();
        e.float_boxes()
    };
    let expect = |e: &Editor, at: (i32, i32)| {
        let z = e.zoom();
        let x = 22 + (at.0 as f64 / 15. * z).round() as i32;
        let y = (at.1 as f64 / 15. * z).round() as i32;
        let (w, h) = ((1800. / 15. * z).round() as i32, (1200. / 15. * z).round() as i32);
        (x, y, w, h)
    };

    let (e, window) = show(vec![Block::Para(line("Top")), Block::Para(with_picture), Block::Para(line("Bottom"))]);
    assert!(shown(&e).is_empty(), "a picture in the text is not placed");
    let height = e.view.line_yrange(&e.buffer.end_iter()).0;
    // Drag it out of the text: it is placed where it was dropped.
    let off = placeholder(&e).unwrap();
    e.place_picture(off, Some((2880, 1440)));
    assert_eq!(placed(&e.document()), [(2880, 1440)]);
    assert_eq!(shown(&e), [expect(&e, (2880, 1440))]);
    assert!(e.view.line_yrange(&e.buffer.end_iter()).0 < height, "the text closes up");
    // Move it again: one picture, at the new place.
    e.place_picture(placeholder(&e).unwrap(), Some((4320, 720)));
    assert_eq!(shown(&e), [expect(&e, (4320, 720))]);
    // Undo and redo step through the moves.
    e.undo();
    assert_eq!(shown(&e), [expect(&e, (2880, 1440))]);
    e.undo();
    assert!(shown(&e).is_empty(), "back in the text");
    assert!(placed(&e.document()).is_empty());
    e.redo();
    e.redo();
    assert_eq!(shown(&e), [expect(&e, (4320, 720))]);
    // The picture follows the zoom.
    e.set_zoom(2.);
    pump();
    assert_eq!(shown(&e), [expect(&e, (4320, 720))]);
    e.set_zoom(1.);
    pump();
    // A placed picture just moved is chosen. Typing does not delete it: it
    // lets it go. Delete removes a chosen one; undo brings it back.
    e.place_picture(placeholder(&e).unwrap(), Some((4320, 720)));
    assert!(e.has_chosen());
    assert!(!e.float_key(gtk::gdk::Key::a, false), "a letter is typed as usual");
    assert!(!e.has_chosen());
    assert_eq!(shown(&e).len(), 1, "typing keeps the picture");
    e.place_picture(placeholder(&e).unwrap(), Some((4320, 720)));
    assert!(e.float_key(gtk::gdk::Key::Delete, false));
    assert!(shown(&e).is_empty(), "Delete removes the chosen picture");
    e.undo();
    assert_eq!(shown(&e), [expect(&e, (4320, 720))]);
    // Selected in the text and deleted, it goes; undo brings it back.
    let off = placeholder(&e).unwrap();
    e.select(off, off + 1);
    e.view.emit_delete_from_cursor(gtk::DeleteType::Chars, 1);
    assert!(shown(&e).is_empty(), "deleted");
    e.undo();
    assert_eq!(shown(&e), [expect(&e, (4320, 720))]);
    let doc = e.document();
    window.destroy();

    // Saved and opened again, in each OneNote format, it is where it was.
    let dir = tempfile::tempdir().unwrap();
    for ext in ["one", "onetoc2", "onepkg"] {
        let sections = vec![Section {
            name: "Free".into(),
            color: None,
            pages: vec![Page { title: "Free page".into(), level: 1, blocks: doc.clone() }],
        }];
        let opened = crate::onenote_write::save_as(&dir.path().join(format!("Free {ext}.{ext}")), ext, &sections).unwrap();
        let back = crate::onenote::open(&opened).unwrap().unwrap();
        let blocks = back.into_iter().flat_map(|s| s.pages).next().unwrap().blocks;
        assert_eq!(placed(&blocks), [(4320, 720)], "{ext}");
        let (e, window) = show(blocks);
        assert_eq!(shown(&e), [expect(&e, (4320, 720))], "{ext}: shown where it was");
        assert!(text(&e).contains("Picture here") && text(&e).contains("Bottom"), "{ext}");
        window.destroy();
    }
}

/// Creates pictures on a OneNote page (one drawn with the Draw dialog's pen,
/// one as if inserted from a file), moves them (to the other side, and by
/// cut and paste into another paragraph) and resizes one. Saves the page in
/// each OneNote format and opens it again; then moves the pictures again on
/// the reopened page, saves, and opens it once more.
fn notebook_pictures() {
    use crate::onenote::{Page, Section};
    let line = |t: &str| {
        let mut p = Paragraph::default();
        p.runs.push((crate::odt::Font::default(), t.to_owned()));
        Block::Para(p)
    };
    // A drawing, made the way the Draw dialog makes it, and a file picture.
    let strokes: Vec<super::dialogs::Stroke> = vec![
        (0xc00000, 3.0, vec![(20., 20.), (180., 100.), (300., 40.)]),
        (0x1254b8, 3.0, vec![(40., 150.), (260., 150.)]),
    ];
    let drawn = super::dialogs::sketch_png(&strokes, 320, 180).unwrap();
    let file = {
        let mut pixmap = tiny_skia::Pixmap::new(90, 60).unwrap();
        pixmap.fill(tiny_skia::Color::from_rgba8(34, 177, 76, 255));
        pixmap.encode_png().unwrap()
    };
    assert_ne!(drawn, file);

    // Shows `blocks` in an editor in a window.
    let show = |blocks: Vec<Block>| {
        let e = Editor::new(Content::Document(blocks)).unwrap();
        let window = gtk::Window::new();
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&e.view));
        window.set_child(Some(&scroll));
        window.set_default_size(800, 600);
        window.present();
        pump();
        (e, window)
    };
    // The cursor at the end of the paragraph with this text.
    let cursor_at = |e: &Editor, text: &str| {
        // Count in the buffer's text, where each picture is one character.
        let (a, b) = e.buffer.bounds();
        let all = e.buffer.slice(&a, &b, true).to_string();
        let at = all.find(text).expect(text) + text.len();
        let at = all[..at].chars().count() as i32;
        e.select(at, at);
    };
    // Every picture in the buffer, by offset and picture.
    let pictures = |e: &Editor| {
        let mut out = vec![];
        let mut it = e.buffer.start_iter();
        loop {
            if let Some(p) = it.paintable().and_then(|p| p.downcast::<super::widgets::Picture>().ok()) {
                out.push((it.offset(), p.picture().unwrap()));
            }
            if !it.forward_char() {
                break;
            }
        }
        out
    };
    // Cuts the picture at `at` and pastes it at the end of `text`.
    let move_to = |e: &Editor, at: i32, text: &str| {
        e.select(at, at + 1);
        e.view.emit_cut_clipboard();
        pump();
        cursor_at(e, text);
        e.paste(false);
        pump();
    };
    // The page as a list: "text" for paragraphs, and "drawn"/"file" with
    // "(right)" for pictures, in order, with pictures placed after a
    // paragraph's text after it.
    let outline = |doc: &[Block]| -> Vec<String> {
        let mut out = vec![];
        for b in doc {
            let Block::Para(p) = b else { continue };
            let name = |pic: &crate::layout::Picture| {
                let what = if *pic.data == *drawn { "drawn" } else if *pic.data == *file { "file" } else { "other" };
                format!("{what}{}", if pic.right { " (right)" } else { "" })
            };
            for (i, pic) in p.extra.images.iter().enumerate() {
                if !crate::layout::trails(p, i) {
                    out.push(name(pic));
                }
            }
            let t: String = p.runs.iter().map(|r| r.1.as_str()).collect();
            if !t.trim().is_empty() {
                out.push(t);
            }
            for (i, pic) in p.extra.images.iter().enumerate() {
                if crate::layout::trails(p, i) {
                    out.push(name(pic));
                }
            }
        }
        out
    };
    let size_of = |doc: &[Block], data: &[u8]| {
        doc.iter()
            .filter_map(|b| match b { Block::Para(p) => Some(&p.extra.images), _ => None })
            .flatten()
            .find(|p| *p.data == *data)
            .map(|p| (p.width, p.height))
            .unwrap()
    };
    let dir = tempfile::tempdir().unwrap();
    let save_and_open = |name: &str, ext: &str, blocks: Vec<Block>| -> Vec<Block> {
        let sections = vec![Section {
            name: "Pictures".into(),
            color: None,
            pages: vec![Page { title: "Moved pictures".into(), level: 1, blocks }],
        }];
        let opened = crate::onenote_write::save_as(&dir.path().join(format!("{name} {ext}.{ext}")), ext, &sections).unwrap();
        let back = crate::onenote::open(&opened).unwrap().unwrap();
        let page = back.into_iter().flat_map(|s| s.pages).find(|p| p.title == "Moved pictures").unwrap();
        // Drop the title and date lines that the reader adds.
        page.blocks
            .into_iter()
            .filter(|b| !matches!(b, Block::Para(p) if p.runs.first().is_some_and(|r| r.1 == "Moved pictures" || r.0.color == Some(0x767676))))
            .collect()
    };

    for ext in ["one", "onetoc2", "onepkg"] {
        // Create: the drawing goes in "Intro", the file picture in "End".
        let (e, window) = show(vec![line("Intro"), line("Middle"), line("End")]);
        cursor_at(&e, "Intro");
        assert!(e.insert_picture(crate::pages::picture(drawn.clone(), false).unwrap()));
        cursor_at(&e, "End");
        assert!(e.insert_picture(crate::pages::picture(file.clone(), false).unwrap()));
        assert_eq!(pictures(&e).len(), 2);
        // Move the drawing to the right side, as Switch picture side does.
        let (at, mut pic) = pictures(&e).into_iter().find(|(_, p)| *p.data == *drawn).unwrap();
        pic.right = !pic.right;
        e.replace_picture(at, Some(pic));
        // Move the file picture from "End" up to after "Middle", and make it larger.
        let (at, _) = pictures(&e).into_iter().find(|(_, p)| *p.data == *file).unwrap();
        move_to(&e, at, "Middle");
        let (at, mut pic) = pictures(&e).into_iter().find(|(_, p)| *p.data == *file).unwrap();
        pic.width = pic.width * 5 / 4;
        pic.height = pic.height * 5 / 4;
        let larger = (pic.width, pic.height);
        e.replace_picture(at, Some(pic));
        let edited = e.document();
        assert_eq!(outline(&edited), ["drawn (right)", "Intro", "Middle", "file", "End"], "{ext}: in the editor");
        window.destroy();

        // Save and open again: the pictures are where they were moved to.
        let back = save_and_open("First", ext, edited);
        assert_eq!(outline(&back), ["drawn (right)", "Intro", "Middle", "file", "End"], "{ext}: reopened");
        assert_eq!(size_of(&back, &file), larger, "{ext}: the larger size is kept");

        // Move them again on the reopened page: the drawing back to the left
        // and down after "End"; the file picture up to after "Intro".
        let (e, window) = show(back);
        let (at, mut pic) = pictures(&e).into_iter().find(|(_, p)| *p.data == *drawn).unwrap();
        pic.right = false;
        e.replace_picture(at, Some(pic));
        let (at, _) = pictures(&e).into_iter().find(|(_, p)| *p.data == *drawn).unwrap();
        move_to(&e, at, "End");
        let (at, _) = pictures(&e).into_iter().find(|(_, p)| *p.data == *file).unwrap();
        move_to(&e, at, "Intro");
        let edited = e.document();
        assert_eq!(outline(&edited), ["Intro", "file", "Middle", "End", "drawn"], "{ext}: moved again");
        window.destroy();
        let back = save_and_open("Second", ext, edited);
        assert_eq!(outline(&back), ["Intro", "file", "Middle", "End", "drawn"], "{ext}: reopened again");
        assert_eq!(size_of(&back, &file), larger, "{ext}: still the larger size");
    }
}

/// Edits a OneNote page in the editor: changes text, deletes a picture and
/// a table, adds a picture and a table. Saves the page in each OneNote format
/// and as an Obsidian vault, opens each again, and checks the edits are there.
fn notebook_edits() {
    use crate::odt::Table;
    use crate::onenote::{Page, Section};
    let line = |t: &str| {
        let mut p = Paragraph::default();
        p.runs.push((crate::odt::Font::default(), t.to_owned()));
        p
    };
    let png = crate::raster::png_for_tests();
    let mut picture = Paragraph::default();
    picture.extra.images.push(crate::pages::picture(png.clone(), false).unwrap());
    let old_table = Table {
        widths: vec![1440, 1440],
        rows: vec![vec![vec![line("old a")], vec![line("old b")]]],
    };
    let blocks = vec![
        Block::Para(line("Keep this")),
        Block::Para(line("Change me")),
        Block::Para(picture),
        Block::Table(old_table),
        Block::Para(line("End")),
    ];
    let e = Editor::new(Content::Document(blocks)).unwrap();
    let window = gtk::Window::new();
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_child(Some(&e.view));
    window.set_child(Some(&scroll));
    window.set_default_size(800, 600);
    window.present();
    pump();
    // Change text.
    assert_eq!(e.replace_all("Change me", "Changed text"), 1);
    // Delete the picture.
    let at = {
        let mut it = e.buffer.start_iter();
        let mut found = None;
        loop {
            if it.paintable().is_some() {
                found = Some(it.offset());
                break;
            }
            if !it.forward_char() {
                break;
            }
        }
        found.expect("picture in the buffer")
    };
    e.replace_picture(at, None);
    assert!(!e.document().iter().any(|b| matches!(b, Block::Para(p) if !p.extra.images.is_empty())));
    // Delete the table.
    let t = crate::edit::table_offsets_for_tests(&e)[0];
    e.action(|| {
        let mut a = e.buffer.iter_at_offset(t);
        let mut b = e.buffer.iter_at_offset(t + 1);
        e.buffer.delete(&mut a, &mut b);
    });
    assert!(!e.document().iter().any(|b| matches!(b, Block::Table(_))));
    // Add a picture and a table at the end.
    let end = e.buffer.end_iter().offset();
    e.select(end, end);
    assert!(e.insert_picture(crate::pages::picture(png, false).unwrap()));
    e.insert_table(3, 2);
    pump();
    let cells = crate::edit::cells_for_tests(&e);
    assert_eq!(cells.len(), 6);
    type_text(&cells[0], "new a");
    type_text(&cells[5], "new f");
    let edited = e.document();
    let sections = vec![Section {
        name: "Edits".into(),
        color: None,
        pages: vec![Page { title: "Edited page".into(), level: 1, blocks: edited }],
    }];
    let check = |what: &str, sections: &[Section]| {
        let page = sections.iter().flat_map(|s| &s.pages).find(|p| p.title == "Edited page")
            .unwrap_or_else(|| panic!("{what}: page missing"));
        let doc = &page.blocks;
        let all = text(doc);
        for want in ["Keep this", "Changed text", "End", "new a", "new f"] {
            assert!(all.contains(want), "{what}: {want} missing from {all:?}");
        }
        for gone in ["Change me", "old a", "old b"] {
            assert!(!all.contains(gone), "{what}: {gone} still in {all:?}");
        }
        let pictures: usize = doc.iter().map(|b| match b { Block::Para(p) => p.extra.images.len(), _ => 0 }).sum();
        assert_eq!(pictures, 1, "{what}: one picture, the new one");
        let tables: Vec<&Table> = doc.iter().filter_map(|b| match b { Block::Table(t) => Some(t), _ => None }).collect();
        assert_eq!(tables.len(), 1, "{what}: one table, the new one");
        assert_eq!((tables[0].rows.len(), tables[0].rows[0].len()), (2, 3), "{what}: 2 rows of 3");
    };
    let dir = tempfile::tempdir().unwrap();
    for ext in ["one", "onetoc2", "onepkg", "vault"] {
        let path = dir.path().join(format!("Saved {ext}.{ext}"));
        let opened = crate::onenote_write::save_as(&path, ext, &sections).unwrap();
        let back = match ext {
            "vault" => crate::obsidian::open(&opened).unwrap().unwrap().sections,
            _ => crate::onenote::open(&opened).unwrap().unwrap(),
        };
        check(ext, &back);
        // Reopen what was read and save it again: nothing is lost on the way.
        if ext != "vault" {
            let again = dir.path().join(format!("Again {ext}.{ext}"));
            let opened = crate::onenote_write::save_as(&again, ext, &back).unwrap();
            check(&format!("{ext} twice"), &crate::onenote::open(&opened).unwrap().unwrap());
        }
    }
    window.destroy();
}

/// Choosing a button in "Save changes?" reports that button only. Closing a
/// GtkDialog emits a second response, which used to cancel New and Open.
fn prompt_answers_once() {
    let parent = gtk::Window::new();
    let answers = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let a = answers.clone();
    let d = super::dialogs::ask(
        &parent,
        "Save changes to Untitled?",
        None,
        &["Save", "Don't save", "Cancel"],
        0,
        move |r| a.borrow_mut().push(r),
    );
    #[allow(deprecated)]
    d.response(gtk::ResponseType::Other(1));
    assert_eq!(*answers.borrow(), vec![Some(1)]);
    parent.destroy();
}

/// Documents open by content, whatever they are called, and save back in
/// the format they were read as.
fn files_by_content() {
    use super::open;
    let dir = tempfile::tempdir().unwrap();
    let e = Editor::new(Content::Plain("Quarterly report".into())).unwrap();
    e.select(0, 9);
    e.toggle(BOLD);
    let doc = e.document();
    let path = dir.path().join("report");
    open::save(&path, "docx", Content::Document(doc.clone())).unwrap();
    let (content, package, kind) = open::open(&path).unwrap();
    assert_eq!(kind, "docx");
    assert!(package.is_some());
    let back = Editor::new(content).unwrap();
    assert_eq!(para(&back.document(), 0).runs, para(&doc, 0).runs);

    let notes = dir.path().join("notes.md");
    std::fs::write(&notes, b"Caf\xe9 \x93menu\x94\n").unwrap();
    let (content, _, kind) = open::open(&notes).unwrap();
    assert_eq!(kind, "txt");
    let e = Editor::new(content).unwrap();
    assert!(e.visible_text().starts_with("Café “menu”"));

    let legacy = dir.path().join("letter.doc");
    std::fs::write(&legacy, crate::linux::rtf::encode(&doc)).unwrap();
    assert_eq!(open::open(&legacy).unwrap().2, "rtf");
}

fn embedded_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Example.txt");
    std::fs::write(&path, b"test-1234").unwrap();
    let e = Editor::new(Content::Plain("See ".into())).unwrap();
    e.select(4, 4);
    let (label, attachment) = super::package::embed(&path).unwrap();
    assert_eq!(label, "[Example.txt]");
    e.insert_attachment(&label, attachment);
    let objects = e.objects();
    assert_eq!(objects.len(), 1);
    assert_eq!(objects[0].2, "[Example.txt]");
    let doc = e.document();
    let file = para(&doc, 0).runs[1].0.attachment.clone().unwrap();
    assert_eq!(file.class, "Package");
    assert!(file.data.windows(9).any(|b| b == b"test-1234"));
    // DOCX and ODT carry the package; RTF carries it as an OLE object.
    for (ext, part) in [
        ("docx", "word/embeddings/oleObject1.bin"),
        ("odt", "Object 1"),
    ] {
        use std::io::Read;
        let bytes = if ext == "docx" {
            crate::docx::encode(&doc).unwrap()
        } else {
            crate::odt::encode(&doc).unwrap()
        };
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let mut data = vec![];
        zip.by_name(part).unwrap().read_to_end(&mut data).unwrap();
        assert_eq!(data, file.data);
    }
    let Content::Rich(rtf) = e.export_for("rtf").unwrap() else {
        panic!()
    };
    assert!(String::from_utf8_lossy(&rtf).contains("\\objclass Package"));
    let back = Editor::new(Content::Rich(rtf)).unwrap();
    let objects = back.objects();
    assert_eq!(objects.len(), 1);
    let doc = back.document();
    let again = para(&doc, 0)
        .runs
        .iter()
        .find_map(|r| r.0.attachment.clone())
        .unwrap();
    assert_eq!(
        super::package::native_of(&again.data),
        super::package::native_of(&file.data)
    );
}

fn pictures() {
    let e = Editor::new(Content::Plain("Caption".into())).unwrap();
    let pic = crate::pages::picture(crate::raster::png_for_tests(), false).unwrap();
    assert!(e.insert_picture(pic.clone()));
    let doc = e.document();
    assert_eq!(para(&doc, 0).extra.images.len(), 1);
    assert_eq!(para(&doc, 0).runs[0].1, "Caption");
    let (at, p) = e.pictures_here().pop().unwrap();
    let mut moved = p.picture().unwrap();
    moved.right = true;
    e.replace_picture(at, Some(moved));
    assert!(para(&e.document(), 0).extra.images[0].right);
    e.replace_picture(at, None);
    assert!(para(&e.document(), 0).extra.images.is_empty());
    e.undo();
    assert!(para(&e.document(), 0).extra.images[0].right);
    // Pictures survive DOCX, ODT and RTF.
    for ext in ["docx", "odt", "rtf"] {
        let content = e.export_for(ext).unwrap();
        let bytes = match &content {
            Content::Document(d) if ext == "docx" => crate::docx::encode(d).unwrap(),
            Content::Document(d) => crate::odt::encode(d).unwrap(),
            Content::Rich(b) => b.clone(),
            _ => unreachable!(),
        };
        let (back, _) = files::decode(bytes, ext).unwrap();
        let e2 = Editor::new(back).unwrap();
        assert_eq!(para(&e2.document(), 0).extra.images.len(), 1, "{ext}");
    }
}

fn printing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("print.pdf");
    let op = super::preview::operation(&super::tests_samples::showcase(), "test").unwrap();
    op.set_export_filename(&path);
    op.run(gtk::PrintOperationAction::Export, None::<&gtk::Window>)
        .unwrap();
    let data = std::fs::read(&path).unwrap();
    assert!(data.starts_with(b"%PDF") && data.len() > 10_000);
}

fn round_trip_is_stable() {
    let sample = super::tests_samples::showcase();
    let e = Editor::new(Content::Document(sample.clone())).unwrap();
    let doc = e.document();
    assert_eq!(doc, e.document(), "capture is deterministic");
    assert_eq!(text(&doc), text(&sample));
    assert!(!e.dirty());
    // Paragraph formats, lists, pictures and nested tables survive.
    assert_eq!(para(&doc, 0).layout.rule, 2);
    assert_eq!(para(&doc, 2).layout.list, 1);
    assert_eq!(para(&doc, 4).layout.list, 2);
    let pic = doc
        .iter()
        .find_map(|b| match b {
            Block::Para(p) if !p.extra.images.is_empty() => Some(p),
            _ => None,
        })
        .unwrap();
    assert_eq!(pic.extra.images.len(), 1);
    let Some(Block::Table(t)) = doc.iter().rev().find(|b| matches!(b, Block::Table(_))) else {
        panic!()
    };
    assert_eq!(t.widths, [4000, 5000]);
    assert!(t.rows[0][1][0].extra.nested.is_some());
    // DOCX and ODT written from the editor open again with the same text.
    for ext in ["docx", "odt"] {
        let bytes = if ext == "docx" {
            crate::docx::encode(&doc).unwrap()
        } else {
            crate::odt::encode(&doc).unwrap()
        };
        let (Content::Document(back), _) = files::decode(bytes, ext).unwrap() else {
            panic!()
        };
        let e2 = Editor::new(Content::Document(back)).unwrap();
        let words = |d: &Text| {
            text(d)
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(words(&e2.document()), words(&doc), "{ext}");
    }
}

fn typing_inherits_format_and_undoes() {
    let mut p = Paragraph::default();
    p.runs.push((
        Font {
            effects: BOLD,
            size: 280,
            ..Default::default()
        },
        "Bold".into(),
    ));
    p.layout.align = 3;
    let e = Editor::new(Content::Document(vec![Block::Para(p)])).unwrap();
    let end = e.buffer.end_iter();
    e.buffer.place_cursor(&end);
    type_text(&e, " text");
    let doc = e.document();
    assert_eq!(
        para(&doc, 0).runs.len(),
        1,
        "typed text takes the format before it"
    );
    assert_eq!(para(&doc, 0).runs[0].1, "Bold text");
    assert!(e.dirty());
    // Enter starts a paragraph with the same layout.
    type_text(&e, "\nNext");
    let doc = e.document();
    assert_eq!(doc.len(), 2);
    assert_eq!(para(&doc, 1).layout.align, 3);
    assert_eq!(para(&doc, 1).runs[0].0.effects, BOLD);
    // Consecutive typing is one undo step.
    e.undo();
    assert_eq!(text(&e.document()), "Bold text\n");
    e.undo();
    assert_eq!(text(&e.document()), "Bold text");
    e.undo();
    assert_eq!(text(&e.document()), "Bold");
    e.redo();
    e.redo();
    assert_eq!(text(&e.document()), "Bold text\n");
    // Deleting formatted text and undoing restores the formatting exactly.
    let before = e.document();
    e.action(|| {
        let (mut a, mut b) = e.buffer.bounds();
        a.forward_chars(2);
        b.backward_chars(1);
        e.buffer.delete(&mut a, &mut b);
    });
    assert_eq!(text(&e.document()), "Bo\n");
    e.undo();
    assert_eq!(e.document(), before);
}

fn formatting_and_history() {
    let e = Editor::new(Content::Plain("alpha beta gamma".into())).unwrap();
    e.select(6, 10);
    e.toggle(BOLD);
    e.toggle(ITALIC);
    let doc = e.document();
    let runs = &para(&doc, 0).runs;
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[1].1, "beta");
    assert_eq!(runs[1].0.effects, BOLD | ITALIC);
    assert!(e.active_effect(BOLD));
    e.undo();
    assert_eq!(para(&e.document(), 0).runs[1].0.effects, BOLD);
    e.undo();
    assert_eq!(para(&e.document(), 0).runs.len(), 1);
    e.redo();
    assert_eq!(para(&e.document(), 0).runs[1].0.effects, BOLD);
    e.select(0, 16);
    e.set_face("Arial");
    e.set_size(14.);
    e.set_color(Some(0xff0000));
    e.set_highlight(Some(0xffff00));
    let doc = e.document();
    assert!(para(&doc, 0).runs.iter().all(|r| r.0.face == "Arial"
        && r.0.size == 280
        && r.0.color == Some(0xff0000)
        && r.0.back == Some(0xffff00)));
    e.clear_format();
    assert_eq!(para(&e.document(), 0).runs.len(), 1);
    assert_eq!(para(&e.document(), 0).runs[0].0, Font::default());
    // A format chosen at the caret applies to the next typed text.
    let end = e.buffer.end_iter();
    e.buffer.place_cursor(&end);
    e.toggle(BOLD);
    type_text(&e, "!");
    let doc = e.document();
    assert_eq!(
        para(&doc, 0).runs.last().unwrap(),
        &(
            Font {
                effects: BOLD,
                ..Default::default()
            },
            "!".into()
        )
    );
    e.heading(1);
    assert!(para(&e.document(), 0)
        .runs
        .iter()
        .all(|r| r.0.size == 480 && r.0.effects & BOLD != 0));
}

fn paragraphs_and_lists() {
    let e = Editor::new(Content::Plain("one\ntwo\nthree".into())).unwrap();
    e.select(0, 7);
    e.list(2);
    e.align(2);
    e.spacing(1.5);
    e.indent(360);
    let doc = e.document();
    for i in 0..2 {
        let l = &para(&doc, i).layout;
        assert_eq!((l.list, l.align, l.left + l.first), (2, 2, 360));
        assert_eq!(l.leading, crate::odt::Leading::Multiple(360));
    }
    assert_eq!(para(&doc, 2).layout.list, 0);
    e.list(0);
    assert_eq!(para(&e.document(), 0).layout.list, 0);
    assert_eq!(para(&e.document(), 0).layout.first, 0);
    e.paragraph_settings([720, 360, -360, 120, 240], vec![1440, 2880]);
    let l = para(&e.document(), 1).layout.clone();
    assert_eq!(
        (l.left, l.right, l.first, l.before, l.after),
        (720, 360, -360, 120, 240)
    );
    assert_eq!(l.tabs.len(), 2);
    // Joining two paragraphs keeps the layout of the first.
    let mut a = e.buffer.iter_at_offset(3);
    let mut b = e.buffer.iter_at_offset(4);
    e.action(|| e.buffer.delete(&mut a, &mut b));
    let doc = e.document();
    assert_eq!(doc.len(), 2);
    assert_eq!(text(&doc), "onetwo\nthree");
    assert_eq!(para(&doc, 0).layout.right, 360);
    e.select(0, 0);
    assert!(e.insert_rule());
    let doc = e.document();
    assert_eq!(para(&doc, 1).layout.rule, 2);
    // Soft line breaks are kept inside a paragraph.
    let e = Editor::new(Content::Document(vec![Block::Para(Paragraph {
        runs: vec![(Font::default(), "a\u{b}b".into())],
        ..Default::default()
    })]))
    .unwrap();
    assert_eq!(para(&e.document(), 0).runs[0].1, "a\u{b}b");
}

fn tables() {
    let e = Editor::new(Content::Document(crate::structure::sample())).unwrap();
    let window = gtk::Window::new();
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_child(Some(&e.view));
    window.set_child(Some(&scroll));
    window.set_default_size(800, 600);
    window.present();
    pump();
    let table = |e: &Editor| match e
        .document()
        .into_iter()
        .find(|b| matches!(b, Block::Table(_)))
    {
        Some(Block::Table(t)) => t,
        _ => panic!("no table"),
    };
    assert_eq!(table(&e).rows.len(), 3);
    // Focus a cell and add a row below it.
    let cell = e.active();
    assert!(cell == e);
    let cells = crate::edit::cells_for_tests(&e);
    assert_eq!(cells.len(), 9);
    cells[4].view.grab_focus();
    pump();
    assert!(e.inside_table());
    type_text(&cells[4], " (edited)");
    assert_eq!(table(&e).rows[1][1][0].runs[0].1, "7:15 AM (edited)");
    assert!(e.dirty());
    e.table_action("row-below").unwrap();
    assert_eq!(table(&e).rows.len(), 4);
    e.table_action("col-right").unwrap();
    assert_eq!(table(&e).rows[0].len(), 4);
    assert_eq!(table(&e).widths.len(), 4);
    e.undo();
    assert_eq!(table(&e).rows[0].len(), 3);
    e.undo();
    assert_eq!(table(&e).rows.len(), 3);
    assert_eq!(table(&e).rows[1][1][0].runs[0].1, "7:15 AM (edited)");
    // A new table goes after the current paragraph, with a paragraph after it.
    let e2 = Editor::new(Content::Plain("Intro".into())).unwrap();
    e2.insert_table(2, 2);
    let doc = e2.document();
    assert!(matches!(&doc[1], Block::Table(t) if t.rows.len() == 2 && t.rows[0].len() == 2));
    assert!(matches!(doc.last(), Some(Block::Para(_))));
    // Deleting a table and undoing brings back its contents.
    let before = e.document();
    let at = crate::edit::table_offsets_for_tests(&e)[0];
    e.action(|| {
        let mut a = e.buffer.iter_at_offset(at);
        let mut b = e.buffer.iter_at_offset(at + 1);
        e.buffer.delete(&mut a, &mut b);
    });
    assert!(!e.document().iter().any(|b| matches!(b, Block::Table(_))));
    e.undo();
    assert_eq!(e.document(), before);
    window.destroy();
}

fn links_and_find() {
    let e = Editor::new(Content::Plain("See the site today".into())).unwrap();
    e.select(8, 12);
    e.set_link("site", Some("https://example.com"));
    let doc = e.document();
    let runs = &para(&doc, 0).runs;
    assert_eq!(runs[1].1, "site");
    assert_eq!(runs[1].0.link.as_deref(), Some("https://example.com"));
    // Typing after a link does not extend it.
    e.select(12, 12);
    type_text(&e, "s");
    assert_eq!(para(&e.document(), 0).runs[1].1, "site");
    e.select(9, 9);
    let (_, _, label, url) = e.link_here().unwrap();
    assert_eq!(
        (label.as_str(), url.as_str()),
        ("site", "https://example.com")
    );
    e.set_link("site", None);
    assert!(para(&e.document(), 0)
        .runs
        .iter()
        .all(|r| r.0.link.is_none()));
    e.select(0, 0);
    assert!(e.find("TODAY", None));
    assert_eq!(e.selection(), (14, 19));
    assert!(e.find("the", Some("a")));
    assert_eq!(e.replace_all("e", "E"), 4);
    assert_eq!(text(&e.document()), "SEE thE sitEs today");
}

fn original_layout_is_kept() {
    let doc = crate::structure::sample();
    for ext in ["docx", "odt"] {
        let bytes = if ext == "docx" {
            crate::docx::encode(&doc).unwrap()
        } else {
            crate::odt::encode(&doc).unwrap()
        };
        let (content, package) = files::decode(bytes.clone(), ext).unwrap();
        let e = Editor::new(content).unwrap();
        let source = preserve::Source {
            ext: ext.into(),
            bytes: package.unwrap(),
            baseline: Some(e.document()),
        };
        assert_eq!(
            source.save(&e.document()).unwrap(),
            bytes,
            "{ext} unchanged"
        );
        let cells = crate::edit::cells_for_tests(&e);
        let cell = &cells[3];
        cell.select(0, cell.buffer.char_count());
        cell.insert_text("Blue & café ridge");
        let patched = source
            .save(&e.document())
            .unwrap_or_else(|| panic!("{ext} patch"));
        let (Content::Document(out), _) = files::decode(patched, ext).unwrap() else {
            panic!()
        };
        assert!(text(&out).contains("Blue & café ridge"));
        e.select(0, 5);
        e.toggle(ITALIC);
        assert!(
            source.save(&e.document()).is_none(),
            "{ext} formatting needs a rebuild"
        );
    }
}

fn rich_text_files() {
    let e = Editor::new(Content::Document(super::tests_samples::showcase())).unwrap();
    let Content::Rich(rtf) = e.export_for("rtf").unwrap() else {
        panic!()
    };
    let e2 = Editor::new(Content::Rich(rtf)).unwrap();
    let a = text(&e.document());
    let b = text(&e2.document());
    assert_eq!(
        a.replace('\t', " ").split_whitespace().collect::<Vec<_>>(),
        b.replace('\t', " ").split_whitespace().collect::<Vec<_>>()
    );
    let Content::Plain(t) = e.export_for("txt").unwrap() else {
        panic!()
    };
    assert!(t.starts_with("Field notes\nThe morning light"));
}

fn clipboard() {
    let e = Editor::new(Content::Document(super::tests_samples::showcase())).unwrap();
    let window = gtk::Window::new();
    window.set_child(Some(&e.view));
    window.present();
    pump();
    // Copy the heading and the first paragraph, then paste at the end.
    let end = e.buffer.iter_at_line(2).unwrap().offset();
    e.select(0, end);
    e.view.emit_copy_clipboard();
    pump();
    let last = e.buffer.end_iter();
    e.buffer.place_cursor(&last);
    e.paste(false);
    pump();
    let doc = e.document();
    let n = doc.len();
    let joined: String = para(&doc, n - 2)
        .runs
        .iter()
        .map(|r| r.1.as_str())
        .collect();
    assert_eq!(joined, "The end.Field notes");
    assert_eq!(
        para(&doc, n - 2).runs[1].0.size,
        440,
        "pasted text keeps its format"
    );
    assert_eq!(
        para(&doc, n - 1).runs[0].1,
        "The morning light reached the ridge just after seven."
    );
    // Paste text only drops the formatting.
    e.paste(true);
    pump();
    let doc = e.document();
    let last = para(&doc, doc.len() - 1);
    assert!(last.runs.iter().all(|r| r.0.effects & BOLD == 0));
    let _ = Item::Para(Paragraph::default());
    window.destroy();
}

/// Open one document as the window does: read, show in an editor, capture,
/// and convert to every format. Set WORDPADPP_CHECK to its path.
#[test]
#[ignore = "checks one document from WORDPADPP_CHECK"]
fn open_document() {
    let Some(path) = std::env::var_os("WORDPADPP_CHECK") else { return };
    gtk::init().unwrap();
    super::style::install();
    let path = std::path::PathBuf::from(path);
    let (content, package) = match super::open::open(&path).map(|(c, p, _)| (c, p)) {
        Ok(v) => v,
        Err(e) => {
            println!("READ-ERROR {e}");
            return;
        }
    };
    let e = match Editor::new(content) {
        Ok(e) => e,
        Err(err) => {
            println!("EDITOR-ERROR {err}");
            return;
        }
    };
    let window = gtk::Window::new();
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_child(Some(&e.view));
    window.set_child(Some(&scroll));
    window.set_default_size(800, 900);
    window.present();
    pump();
    let doc = e.document();
    assert_eq!(doc, e.document());
    if let Some(bytes) = package {
        let ext = files::extension(&path);
        let source = preserve::Source { ext, bytes, baseline: Some(doc.clone()) };
        let _ = source.save(&doc);
    }
    // The words read, for comparing with another reader, and the words
    // read back after saving as each format, which should be the same.
    let words = |doc: &[Block]| -> Vec<String> {
        crate::edit::plain_text(doc).split_whitespace().map(str::to_owned).collect()
    };
    let read = words(&doc);
    if let Some(out) = std::env::var_os("WORDPADPP_TEXT") {
        std::fs::write(out, read.join(" ")).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    for ext in ["docx", "odt", "rtf", "txt"] {
        let content = e.export_for(ext).unwrap();
        let out = dir.path().join(format!("out.{ext}"));
        if let Err(err) = files::save(&out, content) {
            println!("SAVE-ERROR {ext} {err}");
            continue;
        }
        if ext != "txt" {
            match super::open::open(&out) {
                Ok((files::Content::Document(back), ..)) if words(&back) != read => {
                    let back = words(&back);
                    let at = read.iter().zip(&back).position(|(a, b)| a != b).unwrap_or(read.len().min(back.len()));
                    println!(
                        "ROUNDTRIP-{} {} words, {} back; first difference at {at}: {:?} / {:?}",
                        ext.to_uppercase(),
                        read.len(),
                        back.len(),
                        read.get(at..at + 4),
                        back.get(at..at + 4),
                    );
                }
                Ok(_) => {}
                Err(err) => println!("REOPEN-ERROR {ext} {err}"),
            }
        }
    }
    let _ = super::preview::paginate(&doc).map_err(|err| println!("PAGES-ERROR {err}"));
    window.destroy();
    println!("OK");
}

/// A JPEG XL picture shows as PNG in the editor, keeps its original through
/// editing, and ODT stores the original.
fn jxl_pictures() {
    let line = |t: &str| {
        let mut p = Paragraph::default();
        p.runs.push((crate::odt::Font::default(), t.to_owned()));
        Block::Para(p)
    };
    let e = Editor::new(Content::Document(vec![line("Before"), line("After")])).unwrap();
    let window = gtk::Window::new();
    window.set_child(Some(&e.view));
    window.present();
    pump();
    e.buffer.place_cursor(&e.buffer.start_iter());
    assert!(e.insert_picture(crate::pages::picture(crate::jxl::tests::SAMPLE.to_vec(), false).unwrap()));
    let images = |doc: &Text| -> Vec<crate::layout::Picture> {
        doc.iter()
            .filter_map(|b| match b {
                Block::Para(p) => Some(p.extra.images.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    };
    let doc = e.document();
    let pics = images(&doc);
    assert_eq!(pics.len(), 1);
    assert_eq!(pics[0].original.as_deref(), Some(crate::jxl::tests::SAMPLE));
    let odt = crate::odt::encode(&doc).unwrap();
    let back = images(&crate::odt::decode(&odt).unwrap());
    assert_eq!(back[0].original.as_deref(), Some(crate::jxl::tests::SAMPLE));
    window.destroy();
}
