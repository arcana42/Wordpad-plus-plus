//! Build the Rich Edit paragraph and table skeleton. Fonts and character attributes
//! are applied separately using UTF-16 offsets, as for unstructured documents.
use super::*;
use odt::{Block, Paragraph};
use std::fmt::Write;

fn paragraph(rtf: &mut String, p: &Paragraph, cell: bool) {
    rtf.push_str(r"\pard");
    if cell {
        rtf.push_str(r"\intbl");
    }
    if p.layout.rule & 1 != 0 {
        rtf.push_str(r"\brdrt\brdrs\brdrw15\brdrcf1");
    }
    if p.layout.rule & 2 != 0 {
        rtf.push_str(r"\brdrb\brdrs\brdrw15\brdrcf1");
    }
    rtf.push(' ');
    contents(rtf, p)
}
pub fn fragment(p: &Paragraph) -> Vec<u8> {
    let mut rtf = String::from(r"{\rtf1\ansi\uc1 ");
    contents(&mut rtf, p);
    rtf.push('}');
    rtf.into_bytes()
}
fn contents(rtf: &mut String, p: &Paragraph) {
    for pic in &p.extra.images {
        let (w, h) = pic.display_size();
        let kind = if pic.ext() == "png" {
            "pngblip"
        } else {
            "jpegblip"
        };
        // Wine's Rich Edit shows bitmaps but no PNG or JPEG pictures.
        #[cfg(windows)]
        let converted = crate::raster::wine().then(|| crate::pages::dib_picture(&pic.data).ok()).flatten();
        #[cfg(not(windows))]
        let converted: Option<Vec<u8>> = None;
        let (kind, data): (&str, &[u8]) = match &converted {
            Some(dib) => ("dibitmap0", dib),
            None => (kind, &pic.data),
        };
        write!(rtf, r"{{\pict\{kind}\picwgoal{w}\pichgoal{h} ").unwrap();
        const DIGITS: &[u8] = b"0123456789abcdef";
        for &v in data.iter() {
            rtf.push(DIGITS[(v >> 4) as usize] as char);
            rtf.push(DIGITS[(v & 15) as usize] as char);
        }
        rtf.push('}');
    }
    for (f, s) in &p.runs {
        if let Some(url) = &f.link {
            rtf.push_str(r"{\field{\*\fldinst ");
            escaped(rtf, &links::instruction(url));
            rtf.push_str(r"}{\fldrslt ");
            escaped(rtf, s);
            rtf.push_str("}}");
        } else {
            escaped(rtf, s)
        }
    }
}
fn escaped(rtf: &mut String, s: &str) {
    for u in s.encode_utf16() {
        match u {
            9 => rtf.push_str(r"\tab "),
            11 => rtf.push_str(r"\line "),
            92 | 123 | 125 => {
                rtf.push('\\');
                rtf.push(u as u8 as char);
            }
            32..=126 => rtf.push(u as u8 as char),
            _ => write!(rtf, r"\u{}?", u as i16).unwrap(),
        }
    }
}

pub fn rich(doc: &odt::Text, prefix: bool, width: usize) -> Vec<u8> {
    let mut rtf =
        String::from(r"{\rtf1\ansi\uc1{\colortbl;\red0\green0\blue0;\red132\green154\blue189;");
    let mut palette = std::collections::HashMap::new();
    for block in doc {
        if let Block::Table(t) = block {
            for fill in t
                .rows
                .iter()
                .flatten()
                .filter_map(|c| c.first()?.layout.cell_fill)
            {
                let id = palette.len() + 3;
                if id <= 4095 && !palette.contains_key(&fill) {
                    palette.insert(fill, id);
                    write!(
                        rtf,
                        r"\red{}\green{}\blue{};",
                        fill >> 16,
                        fill >> 8 & 255,
                        fill & 255
                    )
                    .unwrap();
                }
            }
        }
    }
    rtf.push('}');
    if prefix {
        rtf.push_str(r"\par ");
    }
    for block in doc {
        match block {
            Block::Para(p) => {
                paragraph(&mut rtf, p, false);
                rtf.push_str(r"\par ");
            }
            Block::Table(table) => {
                for row in &table.rows {
                    rtf.push_str(r"\trowd\trgaph80\trleft0\trrh420");
                    let mut edge_x = 0;
                    for (cell, w) in row.iter().zip(table.columns(row.len(), width)) {
                        if let Some(idx) =
                            cell.first().and_then(|p| palette.get(&p.layout.cell_fill?))
                        {
                            write!(rtf, r"\clcbpat{idx}").unwrap();
                        }
                        edge_x += w;
                        for edge in ['t', 'l', 'b', 'r'] {
                            write!(rtf, r"\clbrdr{edge}\brdrs\brdrw12\brdrcf2").unwrap();
                        }
                        write!(rtf, r"\cellx{}", edge_x).unwrap();
                    }
                    for cell in row {
                        for (i, p) in cell.iter().enumerate() {
                            if i > 0 {
                                rtf.push_str(r"\par ");
                            }
                            paragraph(&mut rtf, p, true);
                        }
                        rtf.push_str(r"\cell ");
                    }
                    rtf.push_str(r"\row ");
                }
            }
        }
    }
    rtf.push_str(r"\pard}");
    rtf.into_bytes()
}

pub fn rule() -> Block {
    let mut p = Paragraph::default();
    p.layout.rule = 2;
    p.layout.align = 1;
    Block::Para(p)
}
pub fn empty_cell() -> Vec<Paragraph> {
    let mut p = Paragraph::default();
    p.layout.align = 1;
    vec![p]
}
pub fn table(cols: usize, rows: usize) -> Block {
    Block::Table(odt::Table {
        rows: vec![vec![empty_cell(); cols]; rows],
        widths: vec![],
    })
}

#[cfg(test)]
pub fn sample() -> odt::Text {
    use odt::{Font, Layout};
    let para = |s: &str, size: i32, bold: bool| Paragraph {
        extra: Default::default(),
        layout: Layout {
            align: 1,
            ..Default::default()
        },
        runs: vec![(
            Font {
                size,
                effects: if bold { 1 } else { 0 },
                color: if bold { Some(0x1254b8) } else { None },
                ..Default::default()
            },
            s.into(),
        )],
    };
    let mut heading = para("Field notes", 440, true);
    heading.layout.rule = 2;
    heading.layout.after = 160;
    let mut subheading = para("Afternoon observations", 280, true);
    subheading.layout.before = 240;
    let mut closing = para("Clouds gathered over the lake.", 240, false);
    closing.layout.before = 120;
    closing.layout.leading = odt::Leading::Multiple(300);
    let mut table = vec![];
    for (i, row) in [
        ["Location", "Time", "Conditions"],
        ["Cedar ridge", "7:15 AM", "Clear"],
        ["Lake trail", "9:30 AM", "Light mist"],
    ]
    .iter()
    .enumerate()
    {
        table.push(row.iter().map(|s| vec![para(s, 240, i == 0)]).collect());
    }
    vec![
        Block::Para(heading),
        Block::Para(para(
            "The morning light reached the ridge just after seven.",
            240,
            false,
        )),
        Block::Para(Paragraph::default()),
        Block::Table(odt::Table {
            rows: table,
            widths: vec![3900, 2100, 3000],
        }),
        Block::Para(subheading),
        rule(),
        Block::Para(closing),
    ]
}

#[cfg(test)]
#[test]
#[cfg(windows)]
fn edit_native_table_and_rule() {
    let _lock = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        OleInitialize(null());
        LoadLibraryW(w!("Msftedit.dll"));
        let parent = CreateWindowExW(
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
        let e = Editor::create(parent, Content::Document(sample())).unwrap();
        assert!(e.find("Cedar ridge", None));
        e.find("Cedar ridge", Some("Blue ridge"));
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join("notes.odt");
        files::save(&file, e.export_for("odt").unwrap()).unwrap();
        let Content::Document(doc) = files::load(&file).unwrap() else {
            panic!()
        };
        let Block::Table(rows) = &doc[3] else {
            panic!("{doc:?}")
        };
        assert_eq!(rows.widths, [3900, 2100, 3000]);
        let rows = &rows.rows;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].len(), 3);
        assert_eq!(rows[1][0][0].runs[0].1, "Blue ridge");
        assert_eq!(rows[0][2][0].runs[0].0.effects & 1, 1);
        assert!(
            matches!(&doc[0], Block::Para(p) if p.layout.rule==2),
            "{:?}",
            doc[0]
        );
        assert!(
            matches!(&doc[5], Block::Para(p) if p.layout.rule==2),
            "{:?}",
            doc[5]
        );
        let other = Editor::create(parent, Content::Document(doc)).unwrap();
        assert_eq!(window_text(e.0), window_text(other.0));
        let blank = Editor::create(parent, Content::Plain(String::new())).unwrap();
        assert!(blank.insert_table(3, 2));
        blank.msg(EM_REPLACESEL, 1, wide("Hello").as_ptr() as _);
        let Content::Document(doc) = blank.export_for("odt").unwrap() else {
            panic!()
        };
        assert!(
            matches!(&doc[0],Block::Table(t) if t.rows.len()==2 && t.rows[0].len()==3 && t.rows[0][0][0].runs[0].1=="Hello")
        );
        let rule = Editor::create(parent, Content::Plain(String::new())).unwrap();
        assert!(rule.insert_rule());
        assert!(rule.dirty());
        rule.msg(EM_REPLACESEL, 1, wide("After").as_ptr() as _);
        let Content::Document(doc) = rule.export_for("odt").unwrap() else {
            panic!()
        };
        assert!(matches!(&doc[0],Block::Para(p) if p.layout.rule==2));
        assert!(matches!(&doc[1],Block::Para(p) if p.layout.rule==0 && p.runs[0].1=="After"));
        DestroyWindow(parent);
        OleUninitialize();
    }
}
#[cfg(test)]
#[test]
#[ignore = "cross-check table and rule import and export with Writer"]
fn writer_table_interop() {
    let out = odt::encode(&sample()).unwrap();
    let rtf = files::convert(&out, "odt", "rtf").unwrap();
    let text = String::from_utf8_lossy(&rtf);
    assert!(text.contains("\\trowd") && text.contains("Lake trail") && text.contains("\\brdrb"));
    let from_writer = files::convert(&rtf, "rtf", "odt").unwrap();
    let doc = odt::decode(&from_writer).unwrap();
    assert!(doc
        .iter()
        .any(|b| matches!(b,Block::Table(t) if t.rows.len()==3 && t.rows[0].len()==3)));
    assert!(doc
        .iter()
        .any(|b| matches!(b,Block::Para(p) if p.layout.rule==2)));
}
