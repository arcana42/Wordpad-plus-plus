//! Rich Text Format import and export for the Linux editor. Windows uses
//! Rich Edit for RTF; this covers the same everyday content: fonts, sizes,
//! emphasis, colors, highlighting, paragraph layout, lists, tabs, links,
//! PNG and JPEG pictures and simple tables.
use crate::{
    files::Result,
    layout::{self, Picture},
    links,
    odt::{Block, Font, Layout, Leading, Paragraph, TabAlign, TabStop, Table, Text},
};
use std::{collections::HashMap, fmt::Write};

const SUB: u32 = crate::edit::SUBSCRIPT;
const SUPER: u32 = crate::edit::SUPERSCRIPT;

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
        for c in s.chars() {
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
            let text = if l.list == 1 {
                "{\\pntxtb\\'b7}"
            } else {
                "{\\pntxta.}"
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
        write!(self.body, "{{\\pict\\{kind}\\picwgoal{w}\\pichgoal{h}\n").unwrap();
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
        write!(
            w.body,
            "\\paperw{}\\paperh{}\\margl{}\\margr{}\\margt{}\\margb{}\n",
            p.width, p.height, p.left, p.right, p.top, p.bottom
        )
        .unwrap();
    }
    for (i, block) in doc.iter().enumerate() {
        match block {
            Block::Para(p) => {
                w.paragraph(p, false);
                if i + 1 < doc.len() {
                    w.body.push_str("\\par\n");
                }
            }
            Block::Table(t) => {
                let width = paper.map_or(9360, |p| (p.width - p.left - p.right).max(1440)) as usize;
                for row in &t.rows {
                    w.body.push_str("\\trowd\\trgaph108\\trleft0");
                    let mut x = 0;
                    let exact = t.widths.len() == row.len()
                        && t.widths.iter().all(|&v| v > 0 && v <= 31680);
                    let cols = if exact {
                        t.widths.clone()
                    } else {
                        t.columns(row.len(), width)
                    };
                    for (cell, cw) in row.iter().zip(cols) {
                        if let Some(c) = cell.first().and_then(|p| p.layout.cell_fill) {
                            let i = w.color(c);
                            write!(w.body, "\\clcbpat{i}").unwrap();
                        }
                        for edge in ['t', 'l', 'b', 'r'] {
                            write!(w.body, "\\clbrdr{edge}\\brdrs\\brdrw10").unwrap();
                        }
                        x += cw;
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
                if i + 1 == doc.len() {
                    w.body.push_str("\\pard ");
                }
            }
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
        write!(out, "{{\\f{i}\\fnil {};}}", name.body).unwrap();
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
    field: String,
    field_depth: Option<usize>,
    link: Option<String>,
    list_text: String,
    page_before: bool,
    paper: layout::Paper,
    has_paper: bool,
    skip_chars: usize,
    object: Option<(usize, String)>,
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
        field: String::new(),
        field_depth: None,
        link: None,
        list_text: String::new(),
        page_before: false,
        paper: layout::Paper::default(),
        has_paper: false,
        skip_chars: 0,
        object: None,
    };
    r.state.font.size = 240;
    r.run()?;
    r.end_paragraph(true);
    r.flush_table();
    let mut out = std::mem::take(&mut r.out);
    if r.has_paper {
        if let Some(p) = out.first_mut().and_then(layout::head_mut) {
            p.extra.placement.paper = Some(r.paper);
        }
    }
    if out.is_empty() {
        out.push(Block::Para(Paragraph::default()));
    }
    Ok(out)
}

fn cp1252(b: u8) -> char {
    const HIGH: [u16; 32] = [
        0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039,
        0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
        0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
    ];
    match b {
        0x80..=0x9f => char::from_u32(HIGH[(b - 0x80) as usize] as u32).unwrap_or('?'),
        _ => b as char,
    }
}

impl Reader<'_> {
    fn run(&mut self) -> Result<()> {
        let mut depth = 0usize;
        while self.pos < self.data.len() {
            let c = self.data[self.pos];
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
                            if gw > 0 && gh > 0 {
                                pic.width = gw.clamp(60, 31000);
                                pic.height = gh.clamp(60, 31000);
                            } else if w > 0 && h > 0 {
                                pic.width = (w * 15).clamp(60, 31000);
                                pic.height = (h * 15).clamp(60, 31000);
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
            Dest::ListText => {
                if self.stack.last().is_some_and(|s| s.dest != Dest::ListText) {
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
    fn byte(&mut self, c: u8) {
        self.push_char(cp1252(c));
    }
    fn push_char(&mut self, c: char) {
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
            Dest::Skip | Dest::Numbering => return,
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
        if !c.is_ascii_alphabetic() {
            self.pos += 1;
            match c {
                b'\\' | b'{' | b'}' => {
                    if self.skip_chars > 0 {
                        self.skip_chars -= 1
                    } else {
                        self.push_char(c as char)
                    }
                }
                b'\'' => {
                    let hex = self.data.get(self.pos..self.pos + 2).unwrap_or(b"3f");
                    self.pos += 2;
                    let v = std::str::from_utf8(hex)
                        .ok()
                        .and_then(|h| u8::from_str_radix(h, 16).ok());
                    if self.skip_chars > 0 {
                        self.skip_chars -= 1;
                    } else if let Some(v) = v {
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
        {
            return;
        }
        let f = &mut self.state.font;
        match word.as_str() {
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
            "pict" => {
                self.state.dest = Dest::Picture;
                self.pict = (String::new(), "", 0, 0, 0, 0);
            }
            "pngblip" => self.pict.1 = "png",
            "jpegblip" => self.pict.1 = "jpg",
            "picw" => self.pict.2 = p,
            "pich" => self.pict.3 = p,
            "picwgoal" => self.pict.4 = p,
            "pichgoal" => self.pict.5 = p,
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
                } else if let Some(face) = self.fonts.get(&p) {
                    f.face = face.clone();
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
            "brdrt" => self.layout.rule |= 1,
            "brdrb" => self.layout.rule |= 2,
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
            }
            "cellx" => self.cellx.push(p),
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
                        let mut last = 0;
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
    }
    fn flush_table(&mut self) {
        if let Some(t) = self.table.take() {
            if !t.rows.is_empty() {
                self.out.push(Block::Table(t));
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rtf_round_trip() {
        let doc = crate::structure::sample();
        let rtf = encode(&doc);
        let back = decode(&rtf).unwrap();
        let text = |d: &Text| crate::edit::plain_text(d);
        assert_eq!(text(&back), text(&doc));
        let Block::Para(h) = &back[0] else { panic!() };
        assert_eq!(h.runs[0].0.size, 440);
        assert_eq!(h.runs[0].0.effects & 1, 1);
        assert_eq!(h.runs[0].0.color, Some(0x1254b8));
        assert_eq!(h.layout.rule, 2);
        let Block::Table(t) = &back[3] else {
            panic!("{:?}", back[3])
        };
        assert_eq!(t.rows.len(), 3);
        assert_eq!(t.widths, [3900, 2100, 3000]);
        // Lists keep their style and start number.
        let mut items = vec![];
        for (style, start) in [(1, 0), (2, 0), (5, 4)] {
            let mut p = Paragraph::default();
            p.runs.push((Font::default(), format!("item {style}")));
            p.layout.list = style;
            p.layout.list_start = start;
            p.layout.left = 720;
            p.layout.first = -360;
            items.push(Block::Para(p));
        }
        let back = decode(&encode(&items)).unwrap();
        for (a, b) in items.iter().zip(&back) {
            let (Block::Para(a), Block::Para(b)) = (a, b) else {
                panic!()
            };
            assert_eq!(a.layout, b.layout);
            assert_eq!(a.runs, b.runs);
        }
    }
    #[test]
    fn rtf_reader_handles_common_markup() {
        let rtf = br#"{\rtf1\ansi\deff0{\fonttbl{\f0\fswiss Arial;}{\f1 Times New Roman;}}
{\colortbl;\red255\green0\blue0;\red255\green255\blue0;}
\pard\qc\f0\fs28 Caf\'e9 {\b bold} {\cf1 red} {\highlight2 mark}\u8364?\par
\pard\li720\fi-360{\pntext\'b7\tab}{\*\pn\pnlvlblt}Item\par
{\field{\*\fldinst HYPERLINK "https://example.com"}{\fldrslt Example}}\par
}"#;
        let doc = decode(rtf).unwrap();
        let Block::Para(p) = &doc[0] else { panic!() };
        assert_eq!(p.layout.align, 3);
        let text: String = p.runs.iter().map(|r| r.1.as_str()).collect();
        assert_eq!(text, "Café bold red mark€");
        assert!(p.runs.iter().any(|r| r.1 == "bold" && r.0.effects & 1 != 0));
        assert!(p
            .runs
            .iter()
            .any(|r| r.1 == "red" && r.0.color == Some(0xff0000)));
        assert!(p
            .runs
            .iter()
            .any(|r| r.1 == "mark" && r.0.back == Some(0xffff00)));
        let Block::Para(item) = &doc[1] else { panic!() };
        assert_eq!(item.layout.list, 1);
        assert_eq!(item.runs[0].1, "Item");
        let Block::Para(link) = &doc[2] else { panic!() };
        assert_eq!(link.runs[0].0.link.as_deref(), Some("https://example.com"));
        assert_eq!(link.runs[0].1, "Example");
    }
}
