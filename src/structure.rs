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

/// Where the text of an RTF file begins, and its page setup before that: the
/// paper, if it says one, and the columns. A file can have no mark for its
/// first paragraph: then the text itself is what begins.
pub fn rtf_setup(rtf: &[u8]) -> (usize, Option<layout::Paper>, layout::Columns) {
    // Groups that aren't text, and words that are.
    const APART: [&[u8]; 22] = [b"fonttbl", b"colortbl", b"stylesheet", b"info", b"listtable", b"listoverridetable", b"filetbl", b"revtbl", b"rsidtbl", b"generator", b"header", b"headerl", b"headerr", b"headerf", b"footer", b"footerl", b"footerr", b"footerf", b"xmlnstbl", b"themedata", b"mmathPr", b"pntext"];
    const TEXT: [&[u8]; 17] = [b"pard", b"par", b"trowd", b"intbl", b"plain", b"u", b"tab", b"line", b"page", b"sect", b"bullet", b"emdash", b"endash", b"lquote", b"rquote", b"ldblquote", b"rdblquote"];
    let word_at = |i: usize| &rtf[i..i + rtf[i..].iter().take_while(|c| c.is_ascii_alphabetic()).count()];
    let (mut paper, mut said, mut columns) = (layout::Paper::default(), false, layout::Columns::default());
    let (mut depth, mut i) = (0, 0);
    while i < rtf.len() {
        match rtf[i] {
            b'{' => {
                let inside = rtf[i + 1..].iter().position(|c| !c.is_ascii_whitespace()).map_or(rtf.len(), |n| i + 1 + n);
                if depth == 1 && !(rtf[inside..].starts_with(b"\\*") || rtf[inside..].starts_with(b"\\") && APART.contains(&word_at(inside + 1))) {
                    break;
                }
                depth += 1;
            }
            // The end of a file without any text.
            b'}' if depth <= 1 => break,
            b'}' => depth -= 1,
            b'\\' if depth == 1 => {
                let word = word_at(i + 1);
                let end = i + 1 + word.len();
                if word.is_empty() || TEXT.contains(&word) {
                    break;
                }
                let digits = rtf[end..].iter().take_while(|c| c.is_ascii_digit() || **c == b'-').count();
                let n = std::str::from_utf8(&rtf[end..end + digits]).ok().and_then(|n| n.parse::<i32>().ok()).unwrap_or(1).clamp(0, 31680);
                match word {
                    b"paperw" => (paper.width, said) = (n.max(1440), true),
                    b"paperh" => (paper.height, said) = (n.max(1440), true),
                    b"margl" => paper.left = n,
                    b"margr" => paper.right = n,
                    b"margt" => paper.top = n,
                    b"margb" => paper.bottom = n,
                    b"cols" => columns = layout::Columns::new(n as usize, columns.gap),
                    b"colsx" => columns = layout::Columns::new(columns.count, n),
                    _ => {}
                }
                i = end + digits;
                // A space after a word belongs to it.
                if rtf.get(i) == Some(&b' ') {
                    i += 1;
                }
                continue;
            }
            b'\\' => i += 1,
            b'\r' | b'\n' => {}
            _ if depth == 1 => break,
            _ => {}
        }
        i += 1;
    }
    (i.min(rtf.len()), said.then_some(paper), columns)
}
/// An RTF file with this page setup, which Rich Edit doesn't write.
pub fn with_rtf_setup(mut rtf: Vec<u8>, paper: Option<layout::Paper>, columns: layout::Columns) -> Vec<u8> {
    let (at, had, _) = rtf_setup(&rtf);
    let mut out = String::new();
    if let Some(p) = paper.filter(|_| had.is_none()) {
        out = format!("\\paperw{}\\paperh{}\\margl{}\\margr{}\\margt{}\\margb{}", p.width, p.height, p.left, p.right, p.top, p.bottom);
        if p.width > p.height { out.push_str("\\landscape") }
    }
    if columns.count > 1 { out += &format!("\\cols{}\\colsx{}", columns.count, columns.gap) }
    // The space keeps a number that the text can begin with apart.
    if !out.is_empty() { rtf.splice(at..at, (out + " ").into_bytes()); }
    rtf
}
