//! Rich Text Format import and export for the Linux editor. Windows uses
//! Rich Edit for RTF; this covers the same everyday content: fonts, sizes,
//! emphasis, colors, highlighting, paragraph layout, lists, tabs, links,
//! PNG and JPEG pictures and simple tables.
use crate::{
    files::Result,
    layout::{self, Columns, Extra, Paper, Picture},
    links,
    odt::{Block, Font, Layout, Leading, Paragraph, TabAlign, TabStop, Table, Text},
};
use std::{collections::HashMap, fmt::Write};

const SUB: u32 = crate::edit::SUBSCRIPT;
const SUPER: u32 = crate::edit::SUPERSCRIPT;

const SYMBOL: &str = "Symbol";

// ----- writer ---------------------------------------------------------------

struct Writer {
    fonts: Vec<String>,
    colors: Vec<u32>,
    body: String,
}
impl Writer {
    fn font(&mut self, face: &str) -> usize {
        match self.fonts.iter().position(|f| f == face) {
            Some(i) => i,
            None => {
                self.fonts.push(face.into());
                self.fonts.len() - 1
            }
        }
    }
    /// Color table index; zero is the automatic color.
    fn color(&mut self, c: u32) -> usize {
        match self.colors.iter().position(|v| *v == c) {
            Some(i) => i + 1,
            None => {
                self.colors.push(c);
                self.colors.len()
            }
        }
    }
    fn text(&mut self, s: &str) {
        let mut last = '\0';
        for c in s.chars() {
            // LibreOffice makes narrower spaces of two that stand together.
            if c == ' ' && last == ' ' {
                self.body.push_str("{}");
            }
            last = c;
            match c {
                '\\' | '{' | '}' => {
                    self.body.push('\\');
                    self.body.push(c);
                }
                '\t' => self.body.push_str("\\tab "),
                '\u{b}' | '\n' | '\u{2028}' => self.body.push_str("\\line "),
                '\u{a0}' => self.body.push_str("\\~"),
                ' '..='~' => self.body.push(c),
                c if (c as u32) < 32 => {}
                c => {
                    let mut buf = [0u16; 2];
                    for u in c.encode_utf16(&mut buf) {
                        write!(self.body, "\\u{}?", *u as i16).unwrap();
                    }
                }
            }
        }
    }
    fn layout(&mut self, l: &Layout, cell: bool) {
        self.body.push_str("\\pard");
        if cell {
            self.body.push_str("\\intbl");
        }
        self.body.push_str(match l.align {
            2 => "\\qr",
            3 => "\\qc",
            4 => "\\qj",
            1 => "\\ql",
            _ => "",
        });
        for (k, v) in [
            ("li", l.left),
            ("ri", l.right),
            ("fi", l.first),
            ("sb", l.before),
            ("sa", l.after),
        ] {
            if v != 0 {
                write!(self.body, "\\{k}{v}").unwrap();
            }
        }
        match l.leading {
            Leading::Single => {}
            Leading::Multiple(n) => write!(self.body, "\\sl{}\\slmult1", n).unwrap(),
            Leading::Exact(t) => write!(self.body, "\\sl-{}\\slmult0", t).unwrap(),
            Leading::Minimum(t) => write!(self.body, "\\sl{}\\slmult0", t).unwrap(),
        }
        for t in &l.tabs {
            self.body.push_str(match t.align {
                TabAlign::Left => "",
                TabAlign::Center => "\\tqc",
                TabAlign::Right => "\\tqr",
                TabAlign::Decimal => "\\tqdec",
            });
            write!(self.body, "\\tx{}", t.position).unwrap();
        }
        if l.rule & 1 != 0 {
            self.body.push_str("\\brdrt\\brdrs\\brdrw15");
        }
        if l.rule & 2 != 0 {
            self.body.push_str("\\brdrb\\brdrs\\brdrw15");
        }
        if let Some(c) = l.cell_fill.filter(|_| cell) {
            let i = self.color(c);
            write!(self.body, "\\cbpat{i}").unwrap();
        }
        if l.list != 0 {
            let kind = match l.list {
                1 => "\\pnlvlblt",
                3 => "\\pnlvlbody\\pnlcltr",
                4 => "\\pnlvlbody\\pnucltr",
                5 => "\\pnlvlbody\\pnlcrm",
                6 => "\\pnlvlbody\\pnucrm",
                _ => "\\pnlvlbody\\pndec",
            };
            let start = if l.list_start > 0 {
                format!("\\pnstart{}", l.list_start)
            } else {
                String::new()
            };
            // The bullet is a character of the Symbol font: in others, the
            // same byte is a small dot in the middle.
            let text = if l.list == 1 {
                format!("\\pnf{}{{\\pntxtb\\u-3913\\'b7}}", self.font(SYMBOL))
            } else {
                "{\\pntxta.}".to_owned()
            };
            write!(self.body, "{{\\*\\pn{kind}{start}\\pnindent360{text}}}").unwrap();
        }
        // A control word needs a delimiter before text; a group does not.
        if !self.body.ends_with('}') {
            self.body.push(' ');
        }
    }
    fn run(&mut self, f: &Font, s: &str) {
        // Embedded packages are written as OLE objects with their label as the result.
        if let Some(native) = f
            .attachment
            .as_ref()
            .filter(|a| a.class == "Package")
            .and_then(|a| super::package::native_of(&a.data))
        {
            self.body.push_str(
                "{\\object\\objemb\\objw1440\\objh720{\\*\\objclass Package}{\\*\\objdata\n",
            );
            for (i, b) in super::package::ole1(&native).iter().enumerate() {
                write!(self.body, "{b:02x}").unwrap();
                if i % 64 == 63 {
                    self.body.push('\n');
                }
            }
            self.body.push_str("}{\\result ");
            let plain = Font {
                attachment: None,
                ..f.clone()
            };
            self.run(&plain, s);
            self.body.push_str("}}");
            return;
        }
        let face = self.font(&f.face);
        self.body.push('{');
        if let Some(url) = &f.link {
            self.body.push_str("\\field{\\*\\fldinst ");
            self.text(&links::instruction(url));
            self.body.push_str("}{\\fldrslt{");
        }
        write!(self.body, "\\f{face}\\fs{}", (f.size / 10).max(2)).unwrap();
        for (bit, word) in [
            (1, "\\b"),
            (2, "\\i"),
            (4, "\\ul"),
            (8, "\\strike"),
            (SUB, "\\sub"),
            (SUPER, "\\super"),
        ] {
            if f.effects & bit != 0 {
                self.body.push_str(word);
            }
        }
        if let Some(c) = f.color {
            let i = self.color(c);
            write!(self.body, "\\cf{i}").unwrap();
        } else if f.link.is_some() {
            let i = self.color(crate::edit::LINK_COLOR);
            write!(self.body, "\\cf{i}\\ul").unwrap();
        }
        if let Some(c) = f.back {
            let i = self.color(c);
            write!(self.body, "\\highlight{i}").unwrap();
        }
        self.body.push(' ');
        self.text(s);
        if f.link.is_some() {
            self.body.push_str("}}");
        }
        self.body.push('}');
    }
    fn picture(&mut self, p: &Picture) {
        let (w, h) = p.display_size();
        let kind = if p.ext() == "png" {
            "pngblip"
        } else {
            "jpegblip"
        };
        writeln!(self.body, "{{\\pict\\{kind}\\picwgoal{w}\\pichgoal{h}").unwrap();
        for (i, b) in p.data.iter().enumerate() {
            write!(self.body, "{b:02x}").unwrap();
            if i % 64 == 63 {
                self.body.push('\n');
            }
        }
        self.body.push('}');
    }
    fn paragraph(&mut self, p: &Paragraph, cell: bool) {
        if let Some(t) = &p.extra.nested {
            // Nested grids become tab-separated text in the enclosing cell.
            self.layout(&p.layout, cell);
            let rows: Vec<String> = t
                .rows
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|c| c.iter().map(plain).collect::<Vec<_>>().join(" "))
                        .collect::<Vec<_>>()
                        .join("\t")
                })
                .collect();
            self.text(&rows.join("\n"));
            return;
        }
        if p.extra.page_before {
            self.body.push_str("\\page ");
        }
        self.layout(&p.layout, cell);
        for pic in &p.extra.images {
            self.picture(pic);
        }
        for (f, s) in &p.runs {
            self.run(f, s);
        }
    }
}
fn plain(p: &Paragraph) -> String {
    p.runs.iter().map(|r| r.1.as_str()).collect()
}

pub fn encode(doc: &Text) -> Vec<u8> {
    let mut w = Writer {
        fonts: vec![],
        colors: vec![],
        body: String::new(),
    };
    let paper = doc
        .first()
        .and_then(layout::head)
        .and_then(|p| p.extra.placement.paper);
    if let Some(p) = paper {
        writeln!(
            w.body,
            "\\paperw{}\\paperh{}\\margl{}\\margr{}\\margt{}\\margb{}",
            p.width, p.height, p.left, p.right, p.top, p.bottom
        )
        .unwrap();
        if p.width > p.height {
            w.body.push_str("\\landscape\n");
        }
    }
    let of = |b: &Block| layout::head(b).and_then(|p| p.extra.columns);
    let mut section = (paper.unwrap_or_default(), doc.first().and_then(of).unwrap_or_default());
    let cols = |c: Columns| if c.count > 1 { format!("\\cols{}\\colsx{}", c.count, c.gap) } else { String::new() };
    if section.1.count > 1 {
        writeln!(w.body, "{}", cols(section.1)).unwrap();
    }
    // Where the paper or the columns change, a new section starts.
    let next = |b: &Block, now: (Paper, Columns)| {
        let new = (layout::head(b).and_then(|p| p.extra.placement.paper).unwrap_or(now.0), of(b).unwrap_or(now.1));
        (new != now).then_some(new)
    };
    let mut starts = false;
    for (i, block) in doc.iter().enumerate() {
        let after = doc.get(i + 1).and_then(|b| next(b, section));
        match block {
            Block::Para(p) => {
                // The section's own break says it.
                let plain = Paragraph { extra: Extra { page_before: false, ..p.extra.clone() }, ..p.clone() };
                w.paragraph(if starts { &plain } else { p }, false);
                if i + 1 < doc.len() && after.is_none() {
                    w.body.push_str("\\par\n");
                }
            }
            Block::Table(t) => {
                let width = if paper.is_some() || section.1.count > 1 { section.0.column(section.1) } else { 9360 };
                let edges = layout::edges(t);
                let left = layout::head(block).map_or(0, |p| p.extra.placement.table_left);
                for (i, row) in t.rows.iter().enumerate() {
                    write!(w.body, "\\trowd\\trgaph108\\trleft{left}").unwrap();
                    let mut x = left;
                    let exact = t.widths.len() == row.len()
                        && t.widths.iter().all(|&v| v > 0 && v <= 31680);
                    let cols = if exact {
                        t.widths.clone()
                    } else {
                        t.columns(row.len(), width)
                    };
                    for (j, (cell, cw)) in row.iter().zip(cols).enumerate() {
                        if let Some(c) = cell.first().and_then(|p| p.layout.cell_fill) {
                            let i = w.color(c);
                            write!(w.body, "\\clcbpat{i}").unwrap();
                        }
                        let lines = edges.as_ref().map_or([Some(layout::GRID); 4], |e| e[i][j]);
                        for (edge, line) in ['t', 'l', 'b', 'r'].iter().zip(lines) {
                            let Some((size, color)) = line else { continue };
                            write!(w.body, "\\clbrdr{edge}\\brdrs\\brdrw{}", size as i32 * 5 / 2).unwrap();
                            if color != 0 {
                                let i = w.color(color);
                                write!(w.body, "\\brdrcf{i}").unwrap();
                            }
                        }
                        x += cw as i32;
                        write!(w.body, "\\cellx{x}").unwrap();
                    }
                    w.body.push('\n');
                    for cell in row {
                        for (j, p) in cell.iter().enumerate() {
                            if j > 0 {
                                w.body.push_str("\\par ");
                            }
                            w.paragraph(p, true);
                        }
                        w.body.push_str("\\cell ");
                    }
                    w.body.push_str("\\row\n");
                }
                if i + 1 == doc.len() || after.is_some() {
                    w.body.push_str("\\pard ");
                }
            }
        }
        starts = after.is_some();
        if let Some((p, c)) = after {
            let page = p != section.0 || layout::head(&doc[i + 1]).is_some_and(|p| p.extra.page_before);
            write!(w.body, "\\sect\\sectd{}", if page { "\\sbkpage" } else { "\\sbknone" }).unwrap();
            if paper.is_some() || p != Paper::default() {
                write!(w.body, "\\pgwsxn{}\\pghsxn{}\\marglsxn{}\\margrsxn{}\\margtsxn{}\\margbsxn{}", p.width, p.height, p.left, p.right, p.top, p.bottom).unwrap();
            }
            writeln!(w.body, "{}", cols(c)).unwrap();
            section = (p, c);
        }
    }
    let mut out = String::from("{\\rtf1\\ansi\\ansicpg1252\\deff0\\uc1\n{\\fonttbl");
    if w.fonts.is_empty() {
        w.fonts.push(Font::default().face);
    }
    for (i, f) in w.fonts.iter().enumerate() {
        let mut name = Writer {
            fonts: vec![],
            colors: vec![],
            body: String::new(),
        };
        name.text(f);
        let set = if f == SYMBOL { "\\fcharset2" } else { "" };
        write!(out, "{{\\f{i}\\fnil{set} {};}}", name.body).unwrap();
    }
    out.push_str("}\n{\\colortbl;");
    for c in &w.colors {
        write!(
            out,
            "\\red{}\\green{}\\blue{};",
            c >> 16 & 255,
            c >> 8 & 255,
            c & 255
        )
        .unwrap();
    }
    out.push_str("}\n\\viewkind4\n");
    out.push_str(&w.body);
    out.push_str("\n}");
    out.into_bytes()
}

// ----- reader ---------------------------------------------------------------

#[derive(Clone)]
struct State {
    font: Font,
    face: i32,
    uc: usize,
    skip: bool,
    dest: Dest,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Dest {
    Text,
    FontTable,
    FontName,
    Colors,
    Picture,
    FieldInst,
    FieldResult,
    ListText,
    Numbering,
    ObjectData,
    /// A shape, or a picture written as one.
    Shape,
    ShapeName,
    Skip,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    stack: Vec<State>,
    state: State,
    fonts: HashMap<i32, String>,
    font_name: String,
    font_id: i32,
    colors: Vec<Option<u32>>,
    color: (u32, u32, u32, bool),
    layout: Layout,
    pending_tab: TabAlign,
    para: Paragraph,
    cell_paras: Vec<Paragraph>,
    row: Vec<Vec<Paragraph>>,
    cellx: Vec<i32>,
    widths: Vec<usize>,
    table: Option<Table>,
    in_table: bool,
    out: Text,
    pict: (String, &'static str, i32, i32, i32, i32),
    /// Its size on the page, in percent of what those say.
    pict_scale: (i32, i32),
    /// How many pictures the paragraph had before the shape being read.
    shape: usize,
    shape_name: String,
    field: String,
    field_depth: Option<usize>,
    link: Option<String>,
    list_text: String,
    page_before: bool,
    paper: layout::Paper,
    has_paper: bool,
    /// The section being read: its own paper, columns, and whether it starts
    /// on a new page; whether its first paragraph is still to come; and how
    /// the one before was.
    own_paper: Option<layout::Paper>,
    columns: Columns,
    new_page: bool,
    fresh: bool,
    before: (Option<layout::Paper>, Columns),
    /// The lines of the cells of a row, those of the cell being described,
    /// which of them, and where the row starts.
    lines: Vec<layout::Edges>,
    line: layout::Edges,
    side: Option<usize>,
    lined: Vec<Vec<layout::Edges>>,
    row_left: i32,
    left: i32,
    skip_chars: usize,
    object: Option<(usize, String)>,
    /// The code page of text whose font has none of its own.
    page: i32,
    /// The code pages of the fonts in the font table, and the font that
    /// text starts in.
    font_pages: HashMap<i32, i32>,
    first_font: i32,
    /// Reads the bytes of the code page it is for; a character can take
    /// several.
    decoder: Option<(i32, encoding_rs::Decoder)>,
    /// A character has begun and needs more bytes.
    partial: bool,
    /// A code page with text in it that can't be read.
    unreadable: Option<i32>,
}

pub fn decode(data: &[u8]) -> Result<Text> {
    if !data.starts_with(b"{\\rtf") {
        return Err("Invalid rich text file.".into());
    }
    let mut r = Reader {
        data,
        pos: 0,
        stack: vec![],
        state: State {
            font: Font::default(),
            face: -1,
            uc: 1,
            skip: false,
            dest: Dest::Text,
        },
        fonts: HashMap::new(),
        font_name: String::new(),
        font_id: 0,
        colors: vec![],
        color: (0, 0, 0, false),
        layout: Layout::default(),
        pending_tab: TabAlign::Left,
        para: Paragraph::default(),
        cell_paras: vec![],
        row: vec![],
        cellx: vec![],
        widths: vec![],
        table: None,
        in_table: false,
        out: vec![],
        pict: (String::new(), "", 0, 0, 0, 0),
        pict_scale: (100, 100),
        shape: 0,
        shape_name: String::new(),
        field: String::new(),
        field_depth: None,
        link: None,
        list_text: String::new(),
        page_before: false,
        paper: layout::Paper::default(),
        has_paper: false,
        own_paper: None,
        columns: Columns::default(),
        new_page: false,
        fresh: true,
        before: (None, Columns::default()),
        lines: vec![],
        line: [None; 4],
        side: None,
        lined: vec![],
        row_left: 0,
        left: 0,
        skip_chars: 0,
        object: None,
        page: 1252,
        font_pages: HashMap::new(),
        first_font: 0,
        decoder: None,
        partial: false,
        unreadable: None,
    };
    r.state.font.size = 240;
    r.run()?;
    if let Some(page) = r.unreadable {
        // Saving it would keep the wrong text for good.
        return Err(format!("This rich text file has text in code page {page}, which Wordpad++ can't read, so it wasn't opened. Save it as DOCX or ODT in the program it came from."));
    }
    r.end_paragraph(true);
    r.flush_table();
    let mut out = std::mem::take(&mut r.out);
    if r.has_paper {
        if let Some(p) = out.first_mut().and_then(layout::head_mut) {
            p.extra.placement.paper.get_or_insert(r.paper);
        }
    }
    if out.is_empty() {
        out.push(Block::Para(Paragraph::default()));
    }
    Ok(out)
}

/// How text in a Windows code page is encoded; None if it can't be read.
fn encoding(page: i32) -> Option<&'static encoding_rs::Encoding> {
    use encoding_rs::*;
    Some(match page {
        866 => IBM866,
        874 => WINDOWS_874,
        932 => SHIFT_JIS,
        936 | 54936 => GB18030,
        949 => EUC_KR,
        950 => BIG5,
        1250 => WINDOWS_1250,
        1251 => WINDOWS_1251,
        1252 => WINDOWS_1252,
        1253 => WINDOWS_1253,
        1254 => WINDOWS_1254,
        1255 => WINDOWS_1255,
        1256 => WINDOWS_1256,
        1257 => WINDOWS_1257,
        1258 => WINDOWS_1258,
        10000 => MACINTOSH,
        10007 => X_MAC_CYRILLIC,
        20866 => KOI8_R,
        21866 => KOI8_U,
        65001 => UTF_8,
        _ => return None,
    })
}
/// The code page of a font's character set (\fcharset); None for one that
/// says nothing about it.
fn charset_page(charset: i32) -> Option<i32> {
    Some(match charset {
        // Symbol fonts number their own characters.
        0 | 2 => 1252,
        77 => 10000,
        128 => 932,
        129 => 949,
        130 => 1361,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        254 => 437,
        255 => 850,
        _ => return None,
    })
}

impl Reader<'_> {
    fn run(&mut self) -> Result<()> {
        let mut depth = 0usize;
        while self.pos < self.data.len() {
            let c = self.data[self.pos];
            if matches!(c, b'{' | b'}') {
                // What stands in for a \u character ends with its group.
                self.skip_chars = 0;
                self.end_partial();
            }
            match c {
                b'{' => {
                    self.pos += 1;
                    depth += 1;
                    if depth > 512 {
                        return Err("The rich text file is nested too deeply.".into());
                    }
                    self.stack.push(self.state.clone());
                }
                b'}' => {
                    self.pos += 1;
                    depth = depth.saturating_sub(1);
                    self.close_group();
                }
                b'\\' => self.control(),
                b'\r' | b'\n' => self.pos += 1,
                _ => {
                    self.pos += 1;
                    if self.skip_chars > 0 {
                        self.skip_chars -= 1;
                        continue;
                    }
                    self.byte(c);
                }
            }
        }
        Ok(())
    }
    fn close_group(&mut self) {
        let leaving = self.state.dest;
        let depth = self.stack.len();
        match leaving {
            Dest::FontName | Dest::FontTable if !self.font_name.is_empty() => {
                let name = self
                    .font_name
                    .trim()
                    .trim_end_matches(';')
                    .trim()
                    .to_string();
                if !name.is_empty() {
                    self.fonts.insert(self.font_id, name);
                }
                self.font_name.clear();
            }
            Dest::Picture => {
                let (hex, kind, w, h, gw, gh) = std::mem::take(&mut self.pict);
                if !kind.is_empty() && self.stack.last().is_some_and(|s| s.dest != Dest::Picture) {
                    let bytes: Vec<u8> = hex
                        .as_bytes()
                        .chunks_exact(2)
                        .filter_map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
                        .collect();
                    if layout::supported(&bytes) {
                        if let Ok(mut pic) = crate::pages::picture(bytes, false) {
                            let scaled = |v: i32, by: i32| (v as i64 * by.max(1) as i64 / 100).clamp(60, 31000) as i32;
                            let (x, y) = self.pict_scale;
                            if gw > 0 && gh > 0 {
                                pic.width = scaled(gw, x);
                                pic.height = scaled(gh, y);
                            } else if w > 0 && h > 0 {
                                pic.width = scaled(w.saturating_mul(15), x);
                                pic.height = scaled(h.saturating_mul(15), y);
                            }
                            self.para.extra.images.push(pic);
                        }
                    }
                } else if !kind.is_empty() {
                    self.pict = (hex, kind, w, h, gw, gh);
                }
            }
            Dest::FieldInst => {
                let inst = self.field.trim().to_string();
                self.link = inst
                    .strip_prefix("HYPERLINK")
                    .map(|v| v.trim().trim_matches('"').to_string())
                    .filter(|u| links::valid(u));
            }
            Dest::ListText
                if self.stack.last().is_some_and(|s| s.dest != Dest::ListText) => {
                    let t = self.list_text.trim().to_string();
                    let first = t.chars().next();
                    self.layout.list = match first {
                        Some(c) if c.is_ascii_digit() => 2,
                        Some(_)
                            if t.trim_end_matches('.')
                                .chars()
                                .all(|c| "ivxlcdm".contains(c))
                                && t.len() > 1 =>
                        {
                            5
                        }
                        Some(_)
                            if t.trim_end_matches('.')
                                .chars()
                                .all(|c| "IVXLCDM".contains(c))
                                && t.len() > 1 =>
                        {
                            6
                        }
                        Some(c) if c.is_ascii_lowercase() => 3,
                        Some(c) if c.is_ascii_uppercase() => 4,
                        _ => 1,
                    };
                    self.list_text.clear();
                }
            _ => {}
        }
        if let Some((d, hex)) = self.object.take() {
            if depth > d {
                self.object = Some((d, hex));
            } else if let Some(native) =
                decode_hex(&hex).and_then(|b| super::package::from_ole1(&b))
            {
                // A package object: keep the file and show its name.
                if let Ok(data) = super::package::compound(&native) {
                    let name =
                        super::package::name_of(&native).unwrap_or_else(|| "Embedded file".into());
                    let mut f = self
                        .stack
                        .last()
                        .map_or_else(|| self.state.font.clone(), |s| s.font.clone());
                    f.link = None;
                    f.attachment = Some(std::sync::Arc::new(crate::odt::Attachment {
                        class: "Package".into(),
                        data,
                    }));
                    self.para.runs.push((f, format!("[{name}]")));
                }
            }
        }
        if let Some(d) = self.field_depth {
            if depth <= d {
                self.field_depth = None;
                self.link = None;
            }
        }
        if let Some(s) = self.stack.pop() {
            self.state = s;
        }
    }
    /// Whether what is around the group being read shows in the document.
    fn is_shown(&self) -> bool {
        self.stack.last().is_some_and(|s| !s.skip && matches!(s.dest, Dest::Text | Dest::FieldResult | Dest::Shape))
    }
    /// The code page of the text being read: its font's, or the file's.
    fn page_now(&self) -> i32 {
        let font = match self.state.dest {
            Dest::FontTable | Dest::FontName => self.font_id,
            _ if self.state.face >= 0 => self.state.face,
            _ => self.first_font,
        };
        self.font_pages.get(&font).copied().unwrap_or(self.page)
    }
    fn byte(&mut self, c: u8) {
        if c < 0x80 && !self.partial {
            return self.push_char(c as char);
        }
        let page = self.page_now();
        if self.decoder.as_ref().is_none_or(|d| d.0 != page) {
            self.end_partial();
            let Some(encoding) = encoding(page) else {
                // The names of fonts and the like do no harm.
                if matches!(self.state.dest, Dest::Text | Dest::FieldResult) && !self.state.skip {
                    self.unreadable.get_or_insert(page);
                }
                return self.push_char('\u{fffd}');
            };
            self.decoder = Some((page, encoding.new_decoder_without_bom_handling()));
        }
        let mut out = String::with_capacity(16);
        if let Some((_, d)) = &mut self.decoder {
            let _ = d.decode_to_string(&[c], &mut out, false);
        }
        self.partial = out.is_empty();
        for c in out.chars() {
            self.push_char(c);
        }
    }
    /// Text goes on in another way: a character that was not finished stays
    /// unreadable.
    fn end_partial(&mut self) {
        if std::mem::take(&mut self.partial) {
            self.decoder = None;
            self.push_char('\u{fffd}');
        }
    }
    /// Whether this character only stands in for a \u character before it,
    /// for programs that don't read those.
    fn stands_in(&mut self) -> bool {
        let skip = self.skip_chars > 0;
        self.skip_chars -= skip as usize;
        skip
    }
    fn push_char(&mut self, c: char) {
        // No editor or format takes these: GTK would refuse the whole text
        // around one, and show an empty page.
        if c < ' ' && !matches!(c, '\t' | '\n' | '\r' | '\u{b}') {
            return;
        }
        match self.state.dest {
            Dest::Text | Dest::FieldResult => {}
            Dest::FontTable | Dest::FontName => {
                self.font_name.push(c);
                return;
            }
            Dest::Picture => {
                if c.is_ascii_hexdigit() && self.pict.0.len() < 128 * 1024 * 1024 {
                    self.pict.0.push(c);
                }
                return;
            }
            Dest::FieldInst => {
                self.field.push(c);
                return;
            }
            Dest::ListText => {
                self.list_text.push(c);
                return;
            }
            Dest::Colors => {
                if c == ';' {
                    let (r, g, b, set) = self.color;
                    self.colors.push(set.then_some(r << 16 | g << 8 | b));
                    self.color = (0, 0, 0, false);
                }
                return;
            }
            Dest::ObjectData => {
                if let Some((_, hex)) = self.object.as_mut() {
                    if c.is_ascii_hexdigit() && hex.len() < 64 * 1024 * 1024 {
                        hex.push(c);
                    }
                }
                return;
            }
            Dest::ShapeName => {
                self.shape_name.push(c);
                return;
            }
            Dest::Skip | Dest::Numbering | Dest::Shape => return,
        }
        if self.state.skip {
            return;
        }
        let mut f = self.state.font.clone();
        f.link = self.link.clone();
        match self.para.runs.last_mut() {
            Some((g, s)) if *g == f => s.push(c),
            _ => self.para.runs.push((f, c.to_string())),
        }
    }
    fn word(&mut self) -> (String, Option<i32>) {
        let start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos].is_ascii_alphabetic() {
            self.pos += 1;
        }
        let word = String::from_utf8_lossy(&self.data[start..self.pos]).into_owned();
        let num_start = self.pos;
        if self.pos < self.data.len() && self.data[self.pos] == b'-' {
            self.pos += 1;
        }
        while self.pos < self.data.len() && self.data[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        let param = std::str::from_utf8(&self.data[num_start..self.pos])
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .map(|v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
        if self.pos < self.data.len() && self.data[self.pos] == b' ' {
            self.pos += 1;
        }
        (word, param)
    }
    fn control(&mut self) {
        self.pos += 1;
        let Some(&c) = self.data.get(self.pos) else {
            return;
        };
        if c != b'\'' {
            self.end_partial();
        }
        if !c.is_ascii_alphabetic() {
            self.pos += 1;
            match c {
                b'\\' | b'{' | b'}' | b'~' | b'_' | b'-' if self.stands_in() => {}
                b'\\' | b'{' | b'}' => self.push_char(c as char),
                b'\'' => {
                    let hex = self.data.get(self.pos..self.pos + 2).unwrap_or(b"3f");
                    self.pos += 2;
                    let v = std::str::from_utf8(hex)
                        .ok()
                        .and_then(|h| u8::from_str_radix(h, 16).ok());
                    if let (false, Some(v)) = (self.stands_in(), v) {
                        self.byte(v);
                    }
                }
                b'~' => self.push_char('\u{a0}'),
                b'_' => self.push_char('\u{2011}'),
                b'*' => {
                    if self.state.dest != Dest::FieldInst {
                        self.state.dest = Dest::Skip;
                    }
                }
                b'\n' | b'\r' => self.paragraph(),
                _ => {}
            }
            return;
        }
        let (word, param) = self.word();
        let p = param.unwrap_or(1);
        let on = param != Some(0);
        if self.state.dest == Dest::Skip
            && !matches!(word.as_str(), "fldinst" | "pntext" | "pn" | "objdata")
            && !(matches!(word.as_str(), "shppict" | "shpinst") && self.is_shown())
        {
            return;
        }
        // Of a shape only its picture counts.
        if self.state.dest == Dest::Shape && !matches!(word.as_str(), "sn" | "sv" | "pict") {
            return;
        }
        // Words for one character can stand in for a \u character too.
        let character = matches!(word.as_str(), "line" | "tab" | "emdash" | "endash" | "bullet" | "lquote" | "rquote" | "ldblquote" | "rdblquote" | "emspace" | "enspace" | "qmspace");
        if character && self.stands_in() {
            return;
        }
        let f = &mut self.state.font;
        match word.as_str() {
            "ansi" => self.page = 1252,
            "mac" => self.page = 10000,
            "pc" => self.page = 437,
            "pca" => self.page = 850,
            "ansicpg" if p > 0 => self.page = p,
            "deff" => self.first_font = p,
            "fcharset" => {
                if let Some(page) = charset_page(p) {
                    self.font_pages.entry(self.font_id).or_insert(page);
                }
            }
            "cpg" if matches!(self.state.dest, Dest::FontTable | Dest::FontName) && p > 0 => {
                self.font_pages.insert(self.font_id, p);
            }
            "fonttbl" => self.state.dest = Dest::FontTable,
            "colortbl" => self.state.dest = Dest::Colors,
            "stylesheet" | "info" | "header" | "footer" | "headerl" | "headerr" | "headerf"
            | "footerl" | "footerr" | "footerf" | "footnote" | "listtable"
            | "listoverridetable" | "rsidtbl" | "generator" | "xmlnstbl" | "themedata"
            | "colorschememapping" | "latentstyles" | "datastore" | "fldrslt_skip"
            | "nonshppict" | "bkmkstart" | "bkmkend" => self.state.dest = Dest::Skip,
            "pntext" | "listtext" => self.state.dest = Dest::ListText,
            "object" => {
                self.object = Some((self.stack.len(), String::new()));
                self.state.dest = Dest::Skip;
            }
            "objdata" => self.state.dest = Dest::ObjectData,
            // Paragraph numbering properties, as in {\*\pn\pnlvlblt ...}
            "pn" => self.state.dest = Dest::Numbering,
            // A picture as Word and LibreOffice write it: marked for programs
            // that know shapes, with another copy for those that don't.
            "shppict" | "shpinst" => self.state.dest = Dest::Shape,
            "shp" => self.shape = self.para.extra.images.len(),
            "shprslt" if self.para.extra.images.len() > self.shape => self.state.dest = Dest::Skip,
            // A shape's properties; the picture is the value of "pib".
            "sn" if self.state.dest == Dest::Shape => {
                self.state.dest = Dest::ShapeName;
                self.shape_name.clear();
            }
            "sv" if self.state.dest == Dest::Shape && self.shape_name.trim() != "pib" => self.state.dest = Dest::Skip,
            "pict" => {
                self.pict_scale = (100, 100);
                self.state.dest = Dest::Picture;
                self.pict = (String::new(), "", 0, 0, 0, 0);
            }
            "pngblip" => self.pict.1 = "png",
            "jpegblip" => self.pict.1 = "jpg",
            "picw" => self.pict.2 = p,
            "pich" => self.pict.3 = p,
            "picwgoal" => self.pict.4 = p,
            "pichgoal" => self.pict.5 = p,
            "picscalex" => self.pict_scale.0 = p,
            "picscaley" => self.pict_scale.1 = p,
            "bin" => {
                // Raw binary picture data: take the bytes as hex.
                let n = (p.max(0) as usize).min(self.data.len() - self.pos);
                if self.state.dest == Dest::Picture {
                    for b in &self.data[self.pos..self.pos + n] {
                        let _ = write!(self.pict.0, "{b:02x}");
                    }
                }
                self.pos += n;
            }
            "field" => self.field_depth = Some(self.stack.len()),
            "fldinst" => {
                self.state.dest = Dest::FieldInst;
                self.field.clear();
            }
            "fldrslt" => self.state.dest = Dest::FieldResult,
            "f" => {
                if matches!(self.state.dest, Dest::FontTable | Dest::FontName) {
                    if !self.font_name.is_empty() {
                        let name = self
                            .font_name
                            .trim()
                            .trim_end_matches(';')
                            .trim()
                            .to_string();
                        self.fonts.insert(self.font_id, name);
                        self.font_name.clear();
                    }
                    self.font_id = p;
                    self.state.dest = Dest::FontName;
                } else {
                    if let Some(face) = self.fonts.get(&p) {
                        f.face = face.clone();
                    }
                    self.state.face = p;
                }
            }
            "fs" => f.size = (p * 10).clamp(20, 32760),
            "b" => set(&mut f.effects, 1, on),
            "i" => set(&mut f.effects, 2, on),
            "ul" | "uld" | "uldb" | "ulw" | "ulth" | "uldash" | "ulwave" => {
                set(&mut f.effects, 4, on)
            }
            "ulnone" => set(&mut f.effects, 4, false),
            "strike" | "striked" => set(&mut f.effects, 8, on),
            "sub" => {
                f.effects &= !SUPER;
                set(&mut f.effects, SUB, on)
            }
            "super" => {
                f.effects &= !SUB;
                set(&mut f.effects, SUPER, on)
            }
            "nosupersub" => f.effects &= !(SUB | SUPER),
            "plain" => {
                let face = f.face.clone();
                *f = Font {
                    face,
                    ..Font::default()
                };
                f.size = 240;
                self.state.face = -1;
            }
            "cf" => f.color = self.colors.get(p as usize).copied().flatten(),
            "highlight" | "cb" | "chcbpat" => {
                f.back = if p == 0 {
                    None
                } else {
                    self.colors.get(p as usize).copied().flatten()
                }
            }
            "red" => {
                self.color.0 = p.clamp(0, 255) as u32;
                self.color.3 = true
            }
            "green" => {
                self.color.1 = p.clamp(0, 255) as u32;
                self.color.3 = true
            }
            "blue" => {
                self.color.2 = p.clamp(0, 255) as u32;
                self.color.3 = true
            }
            "uc" => self.state.uc = p.clamp(0, 10) as usize,
            "u" => {
                let v = if p < 0 { p + 65536 } else { p } as u32;
                self.unicode(v);
                self.skip_chars = self.state.uc;
            }
            "par" => self.paragraph(),
            "line" => self.push_char('\u{b}'),
            "tab" => self.push_char('\t'),
            "page" => {
                self.paragraph();
                self.page_before = true;
            }
            "sect" if !self.in_table => {
                if !self.para.runs.is_empty() || !self.para.extra.images.is_empty() {
                    self.paragraph();
                }
                self.flush_table();
                self.fresh = true;
                self.new_page = true;
            }
            "sectd" => {
                self.own_paper = None;
                self.columns = Columns::default();
            }
            "sbknone" | "sbkcol" => self.new_page = false,
            "cols" => self.columns = Columns::new(p.max(1) as usize, self.columns.gap),
            "colsx" => self.columns = Columns::new(self.columns.count, p),
            "pgwsxn" | "pghsxn" | "marglsxn" | "margrsxn" | "margtsxn" | "margbsxn" => {
                let own = self.own_paper.get_or_insert(self.paper);
                let (size, edge) = (p.clamp(1440, 31680), p.clamp(0, 15840));
                match word.as_str() {
                    "pgwsxn" => own.width = size,
                    "pghsxn" => own.height = size,
                    "marglsxn" => own.left = edge,
                    "margrsxn" => own.right = edge,
                    "margtsxn" => own.top = edge,
                    _ => own.bottom = edge,
                }
            }
            "emdash" => self.push_char('—'),
            "endash" => self.push_char('–'),
            "bullet" => self.push_char('•'),
            "lquote" => self.push_char('‘'),
            "rquote" => self.push_char('’'),
            "ldblquote" => self.push_char('“'),
            "rdblquote" => self.push_char('”'),
            "pard" => {
                let keep = self.layout.list;
                self.layout = Layout::default();
                let _ = keep;
                self.in_table = false;
            }
            "ql" => self.layout.align = 1,
            "qr" => self.layout.align = 2,
            "qc" => self.layout.align = 3,
            "qj" | "qd" => self.layout.align = 4,
            "li" => self.layout.left = p,
            "ri" => self.layout.right = p,
            "fi" => self.layout.first = p,
            "sb" => self.layout.before = p.max(0),
            "sa" => self.layout.after = p.max(0),
            "sl" => {
                self.layout.leading = if p == 0 || p == 1000 {
                    Leading::Single
                } else if p < 0 {
                    Leading::Exact(-p)
                } else {
                    Leading::Minimum(p)
                }
            }
            "slmult" => {
                if param == Some(1) {
                    if let Leading::Minimum(n) = self.layout.leading {
                        self.layout.leading = if n == 240 {
                            Leading::Single
                        } else {
                            Leading::Multiple(n)
                        };
                    }
                }
            }
            "tqc" => self.pending_tab = TabAlign::Center,
            "tqr" => self.pending_tab = TabAlign::Right,
            "tqdec" => self.pending_tab = TabAlign::Decimal,
            "tx" | "tb" => {
                if self.layout.tabs.len() < 32 {
                    self.layout.tabs.push(TabStop {
                        position: p,
                        align: std::mem::replace(&mut self.pending_tab, TabAlign::Left),
                    });
                }
            }
            "brdrt" | "brdrb" => {
                self.side = None;
                self.layout.rule |= if word == "brdrt" { 1 } else { 2 };
            }
            // The lines around a cell.
            "clbrdrt" | "clbrdrl" | "clbrdrb" | "clbrdrr" => {
                let side = ["clbrdrt", "clbrdrl", "clbrdrb", "clbrdrr"].iter().position(|s| *s == word);
                self.side = side;
                self.line[side.unwrap_or(0)] = Some((4, 0));
            }
            "brdrnone" | "brdrnil" => {
                if let Some(side) = self.side { self.line[side] = None }
            }
            "brdrw" => {
                if let Some(e) = self.side.and_then(|s| self.line[s].as_mut()) { e.0 = (p * 2 / 5).clamp(2, 96) as u8 }
            }
            "brdrcf" => {
                if let Some(e) = self.side.and_then(|s| self.line[s].as_mut()) { e.1 = self.colors.get(p as usize).copied().flatten().unwrap_or(0) }
            }
            "pnlvlblt" => self.layout.list = 1,
            "pndec" => self.layout.list = 2,
            "pnlcltr" => self.layout.list = 3,
            "pnucltr" => self.layout.list = 4,
            "pnlcrm" => self.layout.list = 5,
            "pnucrm" => self.layout.list = 6,
            "pnstart" => self.layout.list_start = p.clamp(0, 65535) as u16,
            "ls" if self.layout.list == 0 => self.layout.list = 1,
            "intbl" => self.in_table = true,
            "cbpat" => self.layout.cell_fill = self.colors.get(p as usize).copied().flatten(),
            "trowd" => {
                self.cellx.clear();
                self.lines.clear();
                self.line = [None; 4];
                self.side = None;
                self.row_left = 0;
            }
            "trleft" => self.row_left = p.clamp(-10000, 10000),
            "cellx" => {
                self.cellx.push(p);
                self.lines.push(std::mem::take(&mut self.line));
                self.side = None;
            }
            "cell" | "nestcell" => {
                self.end_paragraph(false);
                let paras = std::mem::take(&mut self.cell_paras);
                self.row.push(if paras.is_empty() {
                    crate::structure::empty_cell()
                } else {
                    paras
                });
            }
            "row" | "nestrow" => {
                let row = std::mem::take(&mut self.row);
                if !row.is_empty() {
                    let table = self.table.get_or_insert_with(Table::default);
                    if table.rows.is_empty() {
                        let mut last = self.row_left;
                        self.left = self.row_left;
                        self.lined.clear();
                        self.widths = self
                            .cellx
                            .iter()
                            .map(|&x| {
                                let w = (x - last).max(1) as usize;
                                last = x;
                                w
                            })
                            .collect();
                        if self.widths.len() == row.len() {
                            table.widths = self.widths.clone();
                        }
                    }
                    table.rows.push(row);
                    self.lined.push(self.lines.clone());
                }
                self.in_table = false;
            }
            "paperw" => {
                self.paper.width = p.clamp(1440, 31680);
                self.has_paper = true
            }
            "paperh" => {
                self.paper.height = p.clamp(1440, 31680);
                self.has_paper = true
            }
            "margl" => self.paper.left = p.clamp(0, 15840),
            "margr" => self.paper.right = p.clamp(0, 15840),
            "margt" => self.paper.top = p.clamp(0, 15840),
            "margb" => self.paper.bottom = p.clamp(0, 15840),
            _ => {}
        }
    }
    fn unicode(&mut self, v: u32) {
        // Surrogate pairs arrive as two \u words.
        thread_local!(static HIGH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
        if (0xd800..0xdc00).contains(&v) {
            HIGH.with(|h| h.set(v));
            return;
        }
        let c = if (0xdc00..0xe000).contains(&v) {
            let high = HIGH.with(|h| h.replace(0));
            char::from_u32(0x10000 + ((high - 0xd800) << 10) + (v - 0xdc00))
        } else {
            char::from_u32(v)
        };
        if let Some(c) = c {
            self.push_char(c);
        }
    }
    fn paragraph(&mut self) {
        self.end_paragraph(false);
    }
    fn end_paragraph(&mut self, last: bool) {
        if !matches!(self.state.dest, Dest::Text | Dest::FieldResult) && !last {
            return;
        }
        let mut p = std::mem::take(&mut self.para);
        p.layout = self.layout.clone();
        if self.page_before {
            p.extra.page_before = true;
            self.page_before = false;
        }
        p.runs.retain(|r| !r.1.is_empty());
        if self.in_table {
            self.cell_paras.push(p);
            return;
        }
        if last && p.runs.is_empty() && p.extra.images.is_empty() && !self.out.is_empty() {
            if !self.cell_paras.is_empty() {
                self.cell_paras.clear();
            }
            return;
        }
        self.flush_table();
        self.out.push(Block::Para(p));
        self.section();
    }
    /// Gives the first paragraph of a section what the section has.
    fn section(&mut self) {
        if !std::mem::take(&mut self.fresh) { return }
        let first = self.out.len() == 1;
        let now = (self.own_paper.or(self.has_paper.then_some(self.paper)), self.columns);
        let Some(p) = self.out.last_mut().and_then(layout::head_mut) else { return };
        if now.0 != self.before.0 { p.extra.placement.paper = now.0 }
        if now.1 != self.before.1 { p.extra.columns = Some(now.1) }
        p.extra.page_before |= self.new_page && !first;
        self.before = now;
    }
    fn flush_table(&mut self) {
        if let Some(mut t) = self.table.take() {
            if !t.rows.is_empty() {
                for (row, lines) in t.rows.iter_mut().zip(&self.lined).filter(|(r, l)| r.len() == l.len()) {
                    for (cell, edges) in row.iter_mut().zip(lines) {
                        let Some(m) = cell.first_mut().map(|p| &mut p.extra.placement) else { continue };
                        m.no_border = *edges == [None; 4];
                        m.edges = Some(*edges).filter(|e| *e != [Some(layout::GRID); 4]);
                        m.border = edges.iter().flatten().next().map(|e| e.1);
                    }
                }
                if let Some(p) = t.rows[0].first_mut().and_then(|c| c.first_mut()) { p.extra.placement.table_left = self.left }
                self.out.push(Block::Table(t));
                self.section();
            }
        }
    }
}
fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    hex.as_bytes()
        .chunks_exact(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
        .collect()
}
fn set(effects: &mut u32, bit: u32, on: bool) {
    if on {
        *effects |= bit
    } else {
        *effects &= !bit
    }
}
