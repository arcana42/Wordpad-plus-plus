use super::*;
use odt::{Block, Font, Paragraph, Table};
use std::io::Write;

// A small deterministic RGB fixture to exercise the real PNG decoder.
fn image() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |name: &[u8], data: &[u8]| {
        bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut crc = u32::MAX;
        for &b in name.iter().chain(data) {
            bytes.push(b);
            crc ^= b as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
            }
        }
        bytes.extend_from_slice(&(!crc).to_be_bytes());
    };
    let mut header = vec![];
    for d in [480u32, 360] {
        header.extend_from_slice(&d.to_be_bytes());
    }
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &header);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    for y in 0i32..360 {
        let mut row = vec![0];
        for x in 0i32..480 {
            let color = if y > 265 + (x as f32 * 0.013).sin().mul_add(34., 0.) as i32 {
                [19, 50, 79]
            } else if y > 129 + (x - 136).abs() / 2 {
                [29, 94, 124]
            } else if y > 107 + (x - 339).abs() * 7 / 10 {
                [89, 153, 173]
            } else if (x - 238).pow(2) + (y - 103).pow(2) < 47 * 47 {
                [255, 239, 172]
            } else {
                [119 + (y / 3) as u8, 174 + (y / 5) as u8, 222]
            };
            row.extend_from_slice(&color);
        }
        z.write_all(&row).unwrap();
    }
    chunk(b"IDAT", &z.finish().unwrap());
    chunk(b"IEND", &[]);
    bytes
}
fn para(s: &str, pt: i32, bold: bool) -> Paragraph {
    let mut p = Paragraph::default();
    p.layout.align = 1;
    p.layout.after = 140;
    p.runs.push((
        Font {
            face: "Segoe UI".into(),
            size: pt * 20,
            color: Some(if bold { 0x1758a1 } else { 0x20334c }),
            effects: if bold { 1 } else { 0 },
            ..Default::default()
        },
        s.into(),
    ));
    p
}
fn example() -> odt::Text {
    let mut title = para("A morning on Cedar Ridge", 25, true);
    title.layout.rule = 2;
    title.layout.after = 300;
    let mut intro = para("The first overlook", 15, true);
    intro.extra.columns = Some(layout::Columns::new(2, 440));
    let mut body=para("We left the trailhead at dawn. A thin layer of mist hung above the lake, and the first sunlight touched the far side of the ridge.",11,false);
    body.extra
        .images
        .push(pages::picture(image(), true).unwrap());
    let grid = Table {
        widths: vec![1, 1],
        rows: vec![
            vec![vec![para("Stop", 9, true)], vec![para("Time", 9, true)]],
            vec![vec![para("Lake", 9, false)], vec![para("9:30", 9, false)]],
        ],
    };
    let table = Table {
        widths: vec![2, 3],
        rows: vec![
            vec![
                vec![para("Route", 10, true)],
                vec![para("Field log", 10, true)],
            ],
            vec![
                vec![para("East trail", 10, false)],
                vec![layout::nested(grid), Paragraph::default()],
            ],
        ],
    };
    vec![Block::Para(title),Block::Para(intro),Block::Para(body),
 Block::Para(para("At the bend, the trail passes under a stand of tall red cedars. Follow the blue markers to the footbridge and keep left at the fork.",11,false)),
 Block::Para(para("Along the shoreline",15,true)),
 Block::Para(para("The lower path follows the lake for half a mile. We stopped at the water’s edge to record the time and check our route.",11,false)),
 Block::Table(table),
 Block::Para(para("Return by the west path for a gentler climb. Allow another hour to reach the trailhead.",11,false))]
}
#[test]
fn complex_office_edit_and_pdf() {
    let _guard = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        OleInitialize(null());
        LoadLibraryW(w!("Msftedit.dll"));
        let h = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            800,
            600,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        let app = App::create(h).unwrap();
        for ext in ["docx", "odt"] {
            let path = PathBuf::from(format!("target/Cedar Ridge.{ext}"));
            files::save(&path, Content::Document(example())).unwrap();
            let (content, bytes) = files::open(&path).unwrap();
            app.install(Some(path.clone()), content, bytes);
            let edit = app.edit.get();
            let Content::Document(initial) = app.capture(ext).unwrap() else {
                panic!()
            };
            assert_eq!(
                layout::head(&initial[1])
                    .unwrap()
                    .extra
                    .columns
                    .unwrap()
                    .count,
                2
            );
            assert_eq!(layout::head(&initial[2]).unwrap().extra.images.len(), 1);
            assert!(edit.find("9:30", None));
            edit.find("9:30", Some("9:45"));
            let Content::Document(after) = app.capture(ext).unwrap() else {
                panic!()
            };
            let Block::Table(t) = &after[6] else { panic!() };
            let saved = app
                .source
                .borrow()
                .as_ref()
                .unwrap()
                .save(&after)
                .expect("patch in a nested cell");
            files::write_package(&path, &saved).unwrap();
            let reopened = if ext == "docx" {
                docx::decode(&saved)
            } else {
                odt::decode(&saved)
            }
            .unwrap();
            let Block::Table(outer) = &reopened[6] else {
                panic!()
            };
            assert_eq!(
                outer.rows[1][1][0].extra.nested.as_ref().unwrap().rows[1][1][0].runs[0].1,
                "9:45"
            );
            let inner = t.rows[1][1][0].extra.nested.as_ref().unwrap();
            assert_eq!(inner.rows[1][1][0].runs[0].1, "9:45");
            let other = if ext == "odt" {
                docx::decode(&docx::encode(&after).unwrap())
            } else {
                odt::decode(&odt::encode(&after).unwrap())
            }
            .unwrap();
            let Block::Table(t) = &other[6] else { panic!() };
            assert_eq!(
                t.rows[1][1][0].extra.nested.as_ref().unwrap().rows[1][1][0].runs[0].1,
                "9:45"
            );
            let mut canvas = pages::Canvas::new().unwrap();
            let pages = pages::paginate(&mut canvas, &other).unwrap();
            assert_eq!(pages.len(), 1);
            assert!(pages[0]
                .iter()
                .any(|op| op.x > pages::W / 2 && matches!(op.kind, pages::Kind::Text(..))));
            assert!(pages[0]
                .iter()
                .any(|op| matches!(op.kind, pages::Kind::Image(_))));
            files::save(
                &PathBuf::from("target/Cedar Ridge.pdf"),
                app.capture("pdf").unwrap(),
            )
            .unwrap();
        }
        let doc = structure::sample();
        app.install(None, Content::Document(doc), None);
        let e = app.edit.get();
        assert!(e.find("Cedar ridge", None));
        let Block::Table(inner) = structure::table(2, 2) else {
            panic!()
        };
        let text = app.objects.borrow_mut().new_grid(inner).unwrap();
        e.add_nested(&text).unwrap();
        let Content::Document(new_doc) = app.capture("docx").unwrap() else {
            panic!()
        };
        let Block::Table(t) = &new_doc[3] else {
            panic!()
        };
        assert_eq!(t.rows[1][0][1].extra.nested.as_ref().unwrap().rows.len(), 2);
        DestroyWindow(h);
        DeleteObject(app.small_font);
        OleUninitialize();
    }
}
#[test]
fn multiple_pages() {
    let mut doc = example();
    for i in 0..125 {
        doc.push(Block::Para(para(
            &format!("Observation {i}. The weather stayed clear along the ridge."),
            11,
            false,
        )));
    }
    let mut c = pages::Canvas::new().unwrap();
    let pages = pages::paginate(&mut c, &doc).unwrap();
    assert!(pages.len() >= 3);
    assert!(pages
        .last()
        .unwrap()
        .iter()
        .any(|o| matches!(&o.kind,pages::Kind::Text(_,s) if s.contains("124."))));
    std::fs::write("target/long.pdf", pdf::encode(&doc).unwrap()).unwrap();
}

#[test]
#[ignore = "Independent layout interoperability check"]
fn layout_interop() {
    for ext in ["docx", "odt"] {
        let bytes = if ext == "docx" {
            docx::encode(&example())
        } else {
            odt::encode(&example())
        }
        .unwrap();
        let other = if ext == "docx" { "odt" } else { "docx" };
        let converted = files::convert(&bytes, ext, other).unwrap();
        let mut doc = if other == "docx" {
            docx::decode(&converted)
        } else {
            odt::decode(&converted)
        }
        .unwrap();
        let mut objs = layout::Objects::default();
        objs.project(&mut doc).unwrap();
        assert!(
            objs.entries.iter().any(|p| p.nested.is_some()),
            "{ext} nested table"
        );
        assert!(
            objs.entries.iter().any(|p| !p.images.is_empty()),
            "{ext} picture"
        );
        assert!(
            objs.entries
                .iter()
                .any(|p| p.columns.is_some_and(|c| c.count == 2)),
            "{ext} columns"
        );
    }
}
#[test]
fn black_rules_in_office_and_pdf() {
    use std::io::{Cursor, Read};
    let doc = vec![structure::rule()];
    for (bytes, part, color) in [
        (odt::encode(&doc).unwrap(), "content.xml", "solid #000000"),
        (
            docx::encode(&doc).unwrap(),
            "word/document.xml",
            r#"w:color="000000""#,
        ),
    ] {
        let mut xml = String::new();
        zip::ZipArchive::new(Cursor::new(bytes))
            .unwrap()
            .by_name(part)
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(xml.contains(color), "{part}");
    }
    let mut canvas = pages::Canvas::new().unwrap();
    let page = pages::paginate(&mut canvas, &doc).unwrap().remove(0);
    let rule = page
        .iter()
        .find(|op| matches!(op.kind, pages::Kind::Rule))
        .unwrap();
    canvas.render(&page).unwrap();
    let pos = ((rule.y * pages::W + rule.x + 5) * 3) as usize;
    assert_eq!(&canvas.pixels()[pos..pos + 3], &[0, 0, 0]);
}

#[test]
fn embedded_pictures_in_nested_rows() {
    unsafe {
        scroll::with_editor(|app| {
            let mut photo = Paragraph::default();
            photo
                .extra
                .images
                .push(pages::picture(image(), false).unwrap());
            let inner = Table {
                widths: vec![1],
                rows: vec![vec![vec![photo; 12]]],
            };
            let outer = Table {
                widths: vec![1],
                rows: vec![vec![vec![layout::nested(inner)]]],
            };
            app.install(None, Content::Document(vec![Block::Table(outer)]), None);
            let e = app.edit.get();
            assert_eq!(
                e.raw_text()
                    .unwrap()
                    .iter()
                    .filter(|v| **v == 0xfffc)
                    .count(),
                12
            );
            let mut canvas = pages::Canvas::new().unwrap();
            e.msg(WM_PRINTCLIENT, canvas.dc as _, PRF_CLIENT as _);
            GdiFlush();
            let color = GetPixel(canvas.dc, 75, 111);
            assert_ne!(color, 0xffffff);
            app.command(DARK);
            e.msg(WM_PRINTCLIENT, canvas.dc as _, PRF_CLIENT as _);
            GdiFlush();
            assert_eq!(GetPixel(canvas.dc, 75, 111), color);
            let Content::Document(doc) = app.capture("docx").unwrap() else {
                panic!()
            };
            assert!(matches!(doc[0], Block::Table(_)));
            let pages = pages::paginate(&mut canvas, &doc).unwrap();
            assert!(pages.len() > 1);
            assert_eq!(
                pages
                    .iter()
                    .flatten()
                    .filter(|o| matches!(o.kind, pages::Kind::Image(_)))
                    .count(),
                12
            );
        })
    }
}

// Optional, read-only check on a local document. No report contents are logged.
#[test]
#[ignore]
fn user_fixture() {
    let Some(path) = std::env::var_os("WORDPAD_DOCX_TEST").map(PathBuf::from) else {
        return;
    };
    unsafe {
        scroll::with_editor(|app| {
            let (content, bytes) = files::open(&path).unwrap();
            let original = bytes.as_ref().unwrap().clone();
            app.install(Some(path.clone()), content, bytes);
            let e = app.edit.get();
            let count = e
                .raw_text()
                .unwrap()
                .into_iter()
                .filter(|v| *v == 0xfffc)
                .count();
            eprintln!("Editor pictures {count}, OLE {}", tools::has_objects(e));
            let Content::Document(got) = app.capture("docx").unwrap() else {
                panic!()
            };
            let mut c = pages::Canvas::new().unwrap();
            let pages = pages::paginate(&mut c, &got).unwrap();
            let images = pages
                .iter()
                .flatten()
                .filter(|o| matches!(o.kind, pages::Kind::Image(_)))
                .count();
            eprintln!("Preview pages {}, pictures {images}", pages.len());

            assert_eq!(count, images);
            for page in &pages {
                c.render(page).unwrap();
            }
            let bytes = app.source.borrow().as_ref().unwrap().save(&got).unwrap();
            assert!(bytes == original);
            e.msg(EM_SETSEL, 0, 0);
            e.msg(EM_REPLACESEL, 1, wide("Test edit ").as_ptr() as _);
            let Content::Document(edited) = app.capture("docx").unwrap() else {
                panic!()
            };
            let rebuilt = docx::encode(&edited).unwrap();
            fn media(data: &[u8]) -> Vec<Vec<u8>> {
                use std::io::{Cursor, Read};
                let mut z = zip::ZipArchive::new(Cursor::new(data)).unwrap();
                let mut all = vec![];
                for i in 0..z.len() {
                    let mut f = z.by_index(i).unwrap();
                    if f.name().starts_with("word/media/") {
                        let mut b = vec![];
                        f.read_to_end(&mut b).unwrap();
                        all.push(b);
                    }
                }
                all.sort();
                all
            }
            let before = media(&original);
            assert_eq!(count, before.len());
            assert!(media(&rebuilt) == before);
            let dir = tempfile::tempdir().unwrap();
            let copy = dir.path().join("roundtrip.docx");
            files::write_package(&copy, &rebuilt).unwrap();
            let (data, bytes) = files::open(&copy).unwrap();
            app.install(Some(copy), data, bytes);
            assert_eq!(
                app.edit
                    .get()
                    .raw_text()
                    .unwrap()
                    .iter()
                    .filter(|v| **v == 0xfffc)
                    .count(),
                count
            );
            assert!(std::fs::read(path).unwrap() == original);
            eprintln!(
                "All {count} pictures rendered, saved and reopened with identical media bytes"
            );
        })
    }
}

#[test]
fn insert_and_remove_image() {
    unsafe {
        scroll::with_editor(|app| {
            let e = app.edit.get();
            SetWindowTextW(e.0, wide("Caption").as_ptr());
            let mut entry = layout::Extra::default();
            entry.images.push(pages::picture(image(), false).unwrap());
            app.update_pictures(entry).unwrap();
            assert_eq!(e.raw_text().unwrap()[0], 0xfffc);
            assert!(tools::embedded_objects(app).is_empty());
            let Content::Document(doc) = app.capture("docx").unwrap() else {
                panic!()
            };
            assert_eq!(layout::head(&doc[0]).unwrap().extra.images.len(), 1);
            app.update_pictures(layout::Extra::default()).unwrap();
            assert_eq!(window_text(e.0), "Caption");
        })
    }
}
#[test]
fn running_content() {
    unsafe {
        scroll::with_editor(|app| {
            let mut parts = margins::Parts::default();
            let line = |s: &str| Arc::new(vec![Block::Para(para(s, 10, true))]);
            parts.header[0] = Some(line("Normal"));
            parts.header[1] = Some(line("Opening"));
            parts.header[2] = Some(line("Even"));
            let mut doc = vec![Block::Para(para("Body", 12, false)); 120];
            layout::head_mut(&mut doc[0]).unwrap().extra.margins = Some(parts.into());
            for ext in ["odt", "docx"] {
                let bytes = if ext == "odt" {
                    odt::encode(&doc)
                } else {
                    docx::encode(&doc)
                }
                .unwrap();
                let data = if ext == "odt" {
                    odt::decode(&bytes)
                } else {
                    docx::decode(&bytes)
                }
                .unwrap();
                app.install(
                    Some(format!("running.{ext}").into()),
                    Content::Document(data),
                    Some(bytes),
                );
                assert!(!window_text(app.edit.get().0).contains("Opening"));
                assert_eq!(app.objects.borrow().header.as_ref().unwrap().0, "Opening");
                let Content::Document(got) = app.capture(ext).unwrap() else {
                    panic!()
                };
                let mut c = pages::Canvas::new().unwrap();
                let list = pages::paginate(&mut c, &got).unwrap();
                assert!(list.len() >= 3);
                for (i, page) in list.iter().enumerate() {
                    let paper = got
                        .first()
                        .and_then(layout::head)
                        .and_then(|p| p.extra.placement.paper)
                        .unwrap_or_default();
                    let extract = |header: bool| {
                        page.iter()
                            .filter_map(|op| match &op.kind {
                                pages::Kind::Text(_, s)
                                    if if header {
                                        op.y < paper.top * 3 / 20
                                    } else {
                                        op.y >= page.size.1 - paper.bottom * 3 / 20
                                    } =>
                                {
                                    Some(s.as_str())
                                }
                                _ => None,
                            })
                            .collect::<String>()
                    };
                    assert_eq!(
                        extract(true),
                        if i == 0 {
                            "Opening"
                        } else if i % 2 == 1 {
                            "Even"
                        } else {
                            "Normal"
                        },
                        "{ext}"
                    );
                    assert!(extract(false).is_empty());
                    c.render(page).unwrap();
                }
            }
        })
    }
}

fn margin_sample() -> odt::Text {
    let mut doc = structure::sample();
    let mut parts = margins::Parts::default();
    let mut header = para("Cedar Ridge", 10, true);
    header
        .extra
        .images
        .push(pages::picture(image(), false).unwrap());
    parts.header[0] = Some(Arc::new(vec![Block::Para(header)]));
    layout::head_mut(&mut doc[0]).unwrap().extra.margins = Some(parts.into());
    doc
}
fn check_parts(doc: &odt::Text) {
    let parts = layout::head(&doc[0])
        .unwrap()
        .extra
        .margins
        .as_ref()
        .expect("Page content");
    assert!(parts.summary().unwrap().0.contains("Cedar Ridge"));

    assert!(
        parts.header[0]
            .as_ref()
            .unwrap()
            .iter()
            .filter_map(layout::head)
            .any(|p| !p.extra.images.is_empty()),
        "header picture"
    );
}
#[test]
fn native_header_media() {
    let doc = margin_sample();
    check_parts(&docx::decode(&docx::encode(&doc).unwrap()).unwrap());
    check_parts(&odt::decode(&odt::encode(&doc).unwrap()).unwrap());
}
#[test]
#[ignore = "Use Writer to independently verify running content"]
fn writer_page_parts() {
    let doc = margin_sample();
    let word = files::convert(&odt::encode(&doc).unwrap(), "odt", "docx").unwrap();
    check_parts(&docx::decode(&word).unwrap());
    let open = files::convert(&docx::encode(&doc).unwrap(), "docx", "odt").unwrap();
    check_parts(&odt::decode(&open).unwrap());
}

#[test]
fn odt_package_image_paths() {
    use std::io::Cursor;
    use zip::{write::SimpleFileOptions, ZipWriter};
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let png = image();
    let mut add = |name: &str, data: &[u8]| {
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(data).unwrap();
    };
    add("media/image1.png", &png);
    add("artwork/second picture", &png);
    add("content.xml", br#"<office:document-content
        xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
        xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
        xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
        xmlns:xlink="http://www.w3.org/1999/xlink">
        <office:body><office:text><text:p>
        <draw:frame><draw:image xlink:href="media/image1.png"/></draw:frame>
        <draw:frame><draw:image xlink:href="missing.svg"/><draw:image xlink:href="./artwork/second%20picture"/></draw:frame>
        <draw:frame><draw:image xlink:href="https://example.org/media/image1.png"/></draw:frame>
        <draw:frame><draw:image xlink:href="%2e%2e/media/image1.png"/></draw:frame>
        </text:p></office:text></office:body></office:document-content>"#);
    let doc = odt::decode(&out.finish().unwrap().into_inner()).unwrap();
    let images = &layout::head(&doc[0]).unwrap().extra.images;
    assert_eq!(images.len(), 2);
    assert!(images.iter().all(|p| p.data.as_ref() == png));
}

#[test]
#[ignore = "Run with WORDPAD_ODT_TEST set to the 1 MB ODT sample"]
fn odt_user_fixture() {
    let Some(path) = std::env::var_os("WORDPAD_ODT_TEST").map(PathBuf::from) else {
        return;
    };
    unsafe {
        scroll::with_editor(|app| {
            use std::io::{Cursor, Read};
            let (content, bytes) = files::open(&path).unwrap();
            let original = bytes.as_ref().unwrap().clone();
            let mut zip = zip::ZipArchive::new(Cursor::new(&original)).unwrap();
            let mut png = vec![];
            zip.by_name("media/image1.png")
                .unwrap()
                .read_to_end(&mut png)
                .unwrap();
            app.install(Some(path.clone()), content, bytes);
            let count = app
                .edit
                .get()
                .raw_text()
                .unwrap()
                .into_iter()
                .filter(|v| *v == 0xfffc)
                .count();
            let Content::Document(doc) = app.capture("odt").unwrap() else {
                panic!()
            };
            let mut canvas = pages::Canvas::new().unwrap();
            let pages = pages::paginate(&mut canvas, &doc).unwrap();
            let images: Vec<_> = pages
                .iter()
                .flatten()
                .filter_map(|op| match &op.kind {
                    pages::Kind::Image(p) => Some(p.data.as_ref()),
                    _ => None,
                })
                .collect();
            eprintln!(
                "Editor {count}, preview {} pictures, {} pages",
                images.len(),
                pages.len()
            );
            assert_eq!(count, images.len());
            assert_eq!(count, 3, "column chart, pie chart and photo");
            assert!(images.contains(&png.as_slice()));
            for page in &pages {
                canvas.render(page).unwrap();
            }
            assert!(app.source.borrow().as_ref().unwrap().save(&doc).unwrap() == original);
            let reopened = odt::decode(&odt::encode(&doc).unwrap()).unwrap();
            let reloaded = pages::paginate(&mut canvas, &reopened).unwrap();
            let after: Vec<_> = reloaded
                .iter()
                .flatten()
                .filter_map(|op| match &op.kind {
                    pages::Kind::Image(p) => Some(p.data.as_ref()),
                    _ => None,
                })
                .collect();
            assert!(after == images);
            assert!(std::fs::read(&path).unwrap() == original);
        });
    }
}

/// Optional display audit. Each row corresponds to a file in the local corpus.
/// Capture through Rich Edit, including its layout object reconstruction.
#[test]
#[ignore = "Set WORDPAD_CORPUS to a folder of test documents"]
fn display_corpus() {
    let Some(root) = std::env::var_os("WORDPAD_CORPUS").map(PathBuf::from) else {
        return;
    };
    let output = root.join("native");
    std::fs::create_dir_all(&output).unwrap();
    let mut paths: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| matches!(extension(p).as_str(), "docx" | "odt"))
        .collect();
    paths.sort();
    let mut failed = vec![];
    unsafe {
        scroll::with_editor(|app| {
            let mut canvas = pages::Canvas::new().unwrap();
            for path in paths {
                let id = path.file_stem().unwrap().to_string_lossy();
                eprint!("{id} ");
                let mut check = || -> files::Result<()> {
                    let (mut content, _) = files::open(&path)?;
                    let mut objects = layout::Objects::default();
                    let Content::Document(ref mut doc) = content else {
                        unreachable!()
                    };
                    let fills = |d: &odt::Text| {
                        d.iter()
                            .filter_map(|b| {
                                if let Block::Table(t) = b {
                                    Some(t)
                                } else {
                                    None
                                }
                            })
                            .flat_map(|t| t.rows.iter().flatten())
                            .filter_map(|c| c.first()?.layout.cell_fill)
                            .collect::<Vec<_>>()
                    };
                    // Every word, tables included, to compare with what Rich
                    // Edit gives back.
                    fn words(d: &odt::Text) -> Vec<String> {
                        fn para(p: &odt::Paragraph, out: &mut String) {
                            for (_, s) in &p.runs {
                                out.push_str(s);
                            }
                            if let Some(t) = &p.extra.nested {
                                for p in t.rows.iter().flatten().flatten() {
                                    out.push(' ');
                                    para(p, out);
                                }
                            }
                            out.push(' ');
                        }
                        let mut out = String::new();
                        for b in d {
                            match b {
                                Block::Para(p) => para(p, &mut out),
                                Block::Table(t) => t.rows.iter().flatten().flatten().for_each(|p| para(p, &mut out)),
                            }
                        }
                        out.split_whitespace().map(str::to_owned).collect()
                    }
                    let read = words(doc);
                    let before = fills(doc);
                    objects.project(doc)?;
                    let editor = Editor::create(app.hwnd, content)?;
                    DestroyWindow(app.edit.replace(editor).0);
                    app.objects.replace(objects);
                    app.layout();
                    let Content::Document(doc) = app.capture(&extension(&path))? else {
                        unreachable!()
                    };
                    let back = words(&doc);
                    if back != read {
                        let at = read.iter().zip(&back).position(|(a, b)| a != b).unwrap_or(read.len().min(back.len()));
                        eprintln!(
                            "TEXT CHANGE {} words, {} back; at {at}: {:?} / {:?}",
                            read.len(),
                            back.len(),
                            read.get(at..(at + 4).min(read.len())),
                            back.get(at..(at + 4).min(back.len())),
                        );
                        eprint!("{id} ");
                    }
                    if before != fills(&doc) {
                        eprintln!("fill change {} to {}", before.len(), fills(&doc).len());
                        eprint!("{id} ");
                    }
                    let pages = pages::paginate(&mut canvas, &doc)?;
                    let mut text = String::new();
                    let mut images = 0;
                    let mut overflow = 0;
                    for (n, page) in pages.iter().enumerate() {
                        canvas.render(page)?;
                        for op in page {
                            match &op.kind {
                                pages::Kind::Image(_) => images += 1,
                                pages::Kind::Text(_, s) => text.push_str(s),
                                _ => (),
                            }
                            if op.x < 0
                                || op.y < 0
                                || op.x + op.w > page.size.0
                                || op.y + op.h > page.size.1
                            {
                                overflow += 1;
                            }
                        }
                        text.push('\x0c');
                        let (w, h) = page.size;
                        let mut pixels = format!("P6\n{} {}\n255\n", w / 6, h / 6).into_bytes();
                        for strip in canvas.pixels().chunks_exact(w as usize * 3 * 6) {
                            for x in 0..w as usize / 6 {
                                let mut rgb = [0u16; 3];
                                for row in strip.chunks_exact(w as usize * 3) {
                                    for p in row[x * 18..][..18].chunks_exact(3) {
                                        for c in 0..3 {
                                            rgb[c] += p[2 - c] as u16
                                        }
                                    }
                                }
                                pixels.extend(rgb.map(|c| (c / 36) as u8));
                            }
                        }
                        std::fs::write(output.join(format!("{id}-{n}.ppm")), pixels).unwrap();
                    }
                    std::fs::write(output.join(format!("{id}.txt")), &text).unwrap();
                    eprintln!(
                        "{} pages, {images} pictures, {overflow} overflow",
                        pages.len()
                    );
                    Ok(())
                };
                if let Err(e) = check() {
                    eprintln!("ERROR {e}");
                    failed.push((id.into_owned(), e));
                }
            }
        })
    }
    assert!(failed.is_empty(), "{failed:?}");
}

#[test]
fn shaded_table() {
    unsafe {
        scroll::with_editor(|app| {
            let mut table = Table::default();
            let mut p = para("First", 10, false);
            p.layout.cell_fill = Some(0x1c7aeb);
            table.rows.push(vec![
                vec![p.clone()],
                vec![para("Two", 10, false)],
                vec![p.clone()],
                vec![p],
            ]);
            let doc = vec![Block::Table(table)];
            for copy in [
                docx::decode(&docx::encode(&doc).unwrap()).unwrap(),
                odt::decode(&odt::encode(&doc).unwrap()).unwrap(),
            ] {
                assert_eq!(
                    layout::head(&copy[0]).unwrap().layout.cell_fill,
                    Some(0x1c7aeb)
                );
                app.install(None, Content::Document(copy), None);
                let Content::Document(got) = app.capture("odt").unwrap() else {
                    panic!()
                };
                let Block::Table(t) = &got[0] else { panic!() };
                assert_eq!(t.rows[0][0][0].layout.cell_fill, Some(0x1c7aeb));
                assert_eq!(t.rows[0][1][0].layout.cell_fill, None);
                assert_eq!(t.rows[0][3][0].layout.cell_fill, Some(0x1c7aeb));
            }
        })
    }
}
#[test]
fn native_paper_in_both_packages_and_pdf() {
    let mut first = para("Landscape", 12, false);
    let paper = layout::Paper {
        width: 15840,
        height: 12240,
        left: 720,
        right: 720,
        top: 900,
        bottom: 900,
    };
    first.extra.placement.paper = Some(paper);
    let doc = vec![Block::Para(first)];
    for loaded in [
        odt::decode(&odt::encode(&doc).unwrap()).unwrap(),
        docx::decode(&docx::encode(&doc).unwrap()).unwrap(),
    ] {
        assert_eq!(
            layout::head(&loaded[0]).unwrap().extra.placement.paper,
            Some(paper)
        );
        let mut canvas = pages::Canvas::new().unwrap();
        let pages = pages::paginate(&mut canvas, &loaded).unwrap();
        assert_eq!(pages[0].size, (2376, 1836));
        assert_eq!(pages[0][0].x, 108);
        canvas.render(&pages[0]).unwrap();
        let data = pdf::encode(&loaded).unwrap();
        assert!(String::from_utf8_lossy(&data).contains("/MediaBox [0 0 792.00 612.00]"));
    }
}

#[test]
fn native_break_and_text_frame() {
    let mut c = pages::Canvas::new().unwrap();
    let mut text = para("Café after", 12, false);
    text.extra.placement.breaks = vec!["Café ".len()];
    let doc = vec![
        Block::Para(text),
        Block::Para(para(&"body ".repeat(90), 11, false)),
    ];
    let list = pages::paginate(&mut c, &doc).unwrap();
    assert_eq!(list.len(), 2);
    assert!(matches!(&list[1][0].kind,pages::Kind::Text(_,s) if s=="after"));
    let mut anchor = Paragraph::default();
    anchor.extra.placement.drawings.push(layout::Drawing {
        x: 500,
        y: 400,
        w: 3000,
        h: 900,
        fill: Some(0x00ff00),
        paragraphs: 1,
        ..Default::default()
    });
    let doc = vec![Block::Para(anchor), Block::Para(para("Caption", 10, false))];
    let list = pages::paginate(&mut c, &doc).unwrap();
    let page = &list[0];
    assert!(matches!(page[0].kind, pages::Kind::Shape(_)));
    assert_eq!(
        page.iter()
            .filter(|o| matches!(&o.kind,pages::Kind::Text(_,s) if s=="Caption"))
            .count(),
        1
    );
    assert!(page[1].x > page[0].x && page[1].x + page[1].w <= page[0].x + page[0].w);
    c.render(page).unwrap();
}

#[test]
fn split_table_image_preserves_original() {
    let mut c = pages::Canvas::new().unwrap();
    let mut first = Paragraph::default();
    first.extra.placement.paper = Some(layout::Paper {
        width: 6000,
        height: 6000,
        left: 500,
        right: 500,
        top: 500,
        bottom: 500,
    });
    first.layout.leading = odt::Leading::Exact(3000);
    let mut row = Paragraph::default();
    let bytes = image();
    let mut picture = pages::picture(bytes.clone(), false).unwrap();
    picture.width = 4400;
    picture.height = 3300;
    row.extra.images.push(picture);
    row.extra.placement.split_picture = true;
    let doc = vec![
        Block::Para(first),
        Block::Table(Table {
            rows: vec![vec![vec![row]]],
            widths: vec![5000],
        }),
    ];
    let pages = pages::paginate(&mut c, &doc).unwrap();
    assert_eq!(pages.len(), 2);
    let mut height = 0;
    for page in &pages {
        c.render(page).unwrap();
        let op = page
            .iter()
            .find(|op| matches!(op.kind, pages::Kind::Image(_)))
            .unwrap();
        height += op.h;
    }
    assert_eq!(height, 495);
    assert_eq!(
        layout::head(&doc[1]).unwrap().extra.images[0].data.as_ref(),
        bytes
    );
}

pub(crate) fn editor_markers(rtf: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(rtf)
        .split(r"\pntext")
        .skip(1)
        .filter_map(|s| {
            s.split_once(r"\tab")?
                .0
                .split_whitespace()
                .last()
                .map(str::to_owned)
        })
        .collect()
}

fn decimal_markers(doc: &odt::Text) -> Vec<String> {
    let mut canvas = pages::Canvas::new().unwrap();
    pages::paginate(&mut canvas, doc)
        .unwrap()
        .iter()
        .flatten()
        .filter_map(|op| {
            if let pages::Kind::Text(_, s) = &op.kind {
                if s.strip_suffix(". ")
                    .is_some_and(|n| n.parse::<u8>().is_ok())
                {
                    return Some(s.clone());
                }
            }
            None
        })
        .collect()
}

#[test]
#[ignore = "local DOCX fixture with five items interrupted by tables"]
fn addendum_numbering() {
    let Some(path) = std::env::var_os("WORDPAD_ADDENDUM").map(PathBuf::from) else {
        return;
    };
    let doc = docx::decode(&std::fs::read(path).unwrap()).unwrap();
    let expected = ["1. ", "2. ", "3. ", "4. ", "5. "];
    assert_eq!(decimal_markers(&doc), expected);
    unsafe {
        scroll::with_editor(|app| {
            app.install(None, Content::Document(doc), None);
            let Content::Rich(rtf) = app.edit.get().export(false).unwrap() else {
                panic!()
            };
            assert_eq!(editor_markers(&rtf), ["1.", "2.", "3.", "4.", "5."]);
            let Content::Document(got) = app.capture("docx").unwrap() else {
                panic!()
            };
            assert_eq!(decimal_markers(&got), expected);
            let saved = docx::encode(&got).unwrap();
            assert_eq!(decimal_markers(&docx::decode(&saved).unwrap()), expected);
            assert_eq!(
                decimal_markers(&odt::decode(&odt::encode(&got).unwrap()).unwrap()),
                expected
            );
            let pdf = pdf::encode(&got).unwrap();
            use std::io::Read;
            let mut commands = String::new();
            let header = b"\nstream\n";
            for (offset, _) in pdf
                .windows(header.len())
                .enumerate()
                .filter(|(_, h)| *h == header)
            {
                let mut data = flate2::read::ZlibDecoder::new(&pdf[offset + header.len()..]);
                let mut prefix = [0; 2];
                if data.read_exact(&mut prefix).is_ok() && prefix == *b"q " {
                    data.read_to_string(&mut commands).unwrap();
                }
            }
            for n in 1..=5 {
                assert!(commands.contains(&format!("/ActualText <FEFF003{n}002E0020>")));
            }
        });
    }
}
