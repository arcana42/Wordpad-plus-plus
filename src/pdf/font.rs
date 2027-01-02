//! The fonts of a PDF: which letter a code stands for, how it looks and how
//! wide it is. Shapes come from the font in the file, or else from this
//! computer's.
use super::{face::{Cff, Draw, File}, object::{Dict, Doc, Lexer, Obj, Token}};
use crate::outline::{Face, Outlines, Seg};
use std::{collections::HashMap, sync::{Arc, LazyLock, Mutex}};
use tiny_skia::{Path, PathBuilder, Transform};

// ----- Names and encodings ------------------------------------------------------------------

/// The names fonts have for characters.
static NAMES: LazyLock<Vec<(&str, char)>> = LazyLock::new(|| {
    include_str!("names.txt").lines().filter_map(|l| l.split_once(' ').and_then(|(n, u)| Some((n, char::from_u32(u32::from_str_radix(u, 16).ok()?)?)))).collect()
});
fn unicode(name: &str) -> Option<char> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Some(c);
    }
    let hex = |s: &str| u32::from_str_radix(s, 16).ok().and_then(char::from_u32);
    NAMES.iter().find(|n| n.0 == name).map(|n| n.1)
        .or_else(|| name.strip_prefix("uni").and_then(|h| hex(h.get(..4)?)))
        .or_else(|| name.strip_prefix('u').filter(|h| h.len() > 3).and_then(hex))
        // "a.alt" is an "a" that looks another way.
        .or_else(|| name.split_once('.').filter(|n| !n.0.is_empty()).and_then(|n| unicode(n.0)))
}
fn name_of(c: char) -> String {
    if c.is_ascii_alphabetic() {
        return c.into();
    }
    NAMES.iter().find(|n| n.1 == c).map_or_else(|| format!("uni{:04X}", c as u32), |n| n.0.into())
}
/// Windows code page 1252, as PDFs have it.
pub fn win_ansi(b: u8) -> char {
    const HIGH: [u16; 32] = [
        0x20ac, 0x2022, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039, 0x0152, 0x2022, 0x017d, 0x2022, 0x2022, 0x2018, 0x2019, 0x201c, 0x201d,
        0x2022, 0x2013, 0x2014, 0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x2022, 0x017e, 0x0178,
    ];
    if let 0x80..=0x9f = b { char::from_u32(HIGH[b as usize - 0x80] as u32).unwrap_or('\u{2022}') } else { b as char }
}
#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Standard,
    Win,
    Mac,
    Symbol,
    Dingbats,
}
fn encoded(e: Encoding, b: u8) -> Option<char> {
    let table = |line: usize, from: u8| include_str!("encodings.txt").lines().nth(line)?.chars().nth(b.checked_sub(from)? as usize).filter(|c| *c != '\u{fffd}');
    match e {
        Encoding::Standard => table(0, 32),
        Encoding::Mac if b < 128 => Some(b as char),
        Encoding::Mac => table(1, 128),
        Encoding::Win => Some(win_ansi(b)).filter(|c| *c >= ' '),
        Encoding::Symbol => table(2, 32),
        Encoding::Dingbats => match b {
            0x20 => Some(' '),
            0x25 => Some('\u{260e}'),
            0x2a => Some('\u{261b}'),
            0x2b => Some('\u{261e}'),
            0x48 => Some('\u{2605}'),
            0x6c => Some('\u{25cf}'),
            0x6e => Some('\u{25a0}'),
            0x73 => Some('\u{25b2}'),
            0x74 => Some('\u{25bc}'),
            0x75 => Some('\u{25c6}'),
            0x21..=0x7e | 0xa1..=0xfe => char::from_u32(0x2700 + b as u32 - 0x20),
            _ => None,
        },
    }
}

// ----- Shapes ------------------------------------------------------------------

/// Takes a shape, scaled.
struct Pen(PathBuilder, f32);
impl Draw for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x * self.1, y * self.1);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x * self.1, y * self.1);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to(a * self.1, b * self.1, x * self.1, y * self.1);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a * self.1, b * self.1, c * self.1, d * self.1, x * self.1, y * self.1);
    }
    fn close(&mut self) {
        self.0.close();
    }
}
pub fn path_of(segs: &[Seg]) -> Option<Path> {
    let mut p = Pen(PathBuilder::new(), 1.);
    for s in segs {
        match *s {
            Seg::Move(x, y) => p.move_to(x, y),
            Seg::Line(x, y) => p.line_to(x, y),
            Seg::Curve(a, b, c, d, x, y) => p.curve_to(a, b, c, d, x, y),
            Seg::Close => p.close(),
        }
    }
    p.0.finish()
}

enum Program {
    /// TrueType, or OpenType with either kind of outlines.
    True(Vec<u8>),
    /// Bare CFF, and which glyph has a CID where the font says so.
    Cff(Vec<u8>, HashMap<u32, u16>),
    Type1(Type1),
    /// Each letter is drawn like a page.
    Type3,
    /// Not in the file.
    System(Face),
}
pub struct Font {
    program: Program,
    /// The name of each code's letter, in a font with codes of one byte.
    names: Vec<Option<String>>,
    /// The font says which letters it has where, not the names above.
    symbolic: bool,
    widths: HashMap<u32, f32>,
    usual: Option<f32>,
    /// Codes can have several bytes, and stand for CIDs.
    composite: bool,
    codes: Option<Codes>,
    gids: Option<Vec<u8>>,
    unicode: HashMap<u32, String>,
    /// The codes are UTF-16.
    utf16: bool,
    pub type3: Option<Type3>,
    shapes: Mutex<HashMap<u32, Option<Arc<Path>>>>,
}
pub struct Type3 {
    pub procs: Dict,
    pub matrix: Transform,
    pub resources: Dict,
}
/// A letter on a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Char {
    pub code: u32,
    /// How many bytes the code has.
    pub len: usize,
    /// For a font size of 1.
    pub width: f32,
}
pub fn matrix(doc: &Doc, o: &Obj) -> Option<Transform> {
    let n: Vec<f32> = doc.get(o).array().iter().filter_map(|n| doc.get(n).num()).collect();
    let &[a, b, c, d, e, f] = &n[..] else { return None };
    Some(Transform::from_row(a, b, c, d, e, f))
}

impl Font {
    pub fn read(doc: &Doc, d: &Dict) -> Self {
        let kind = doc.of(d, "Subtype").as_name().to_owned();
        let composite = kind == "Type0";
        let inner = if composite { doc.of(d, "DescendantFonts").array().first().map(|f| doc.get(f).dict()).unwrap_or_default() } else { d.clone() };
        let about = doc.of(&inner, "FontDescriptor").dict();
        let base = doc.of(d, "BaseFont").as_name().to_owned();
        let base = base.split_once('+').filter(|b| b.0.len() == 6).map_or(&*base, |b| b.1);
        let flags = doc.of(&about, "Flags").int().unwrap_or(0);
        let file = ["FontFile", "FontFile2", "FontFile3"].iter().find_map(|k| match doc.of(&about, k) {
            Obj::Stream(s) => doc.data(&s).ok().filter(|d| !d.is_empty()),
            _ => None,
        });
        let program = if kind == "Type3" { Program::Type3 } else { file.and_then(program).unwrap_or_else(|| Program::System(substitute(base, flags))) };
        let mut font = Self {
            names: vec![],
            symbolic: flags & 4 != 0,
            widths: HashMap::new(),
            usual: None,
            composite,
            codes: None,
            gids: None,
            unicode: HashMap::new(),
            utf16: false,
            type3: None,
            shapes: Mutex::default(),
            program,
        };
        if let Obj::Stream(s) = doc.of(d, "ToUnicode") {
            if let Ok(data) = doc.data(&s) {
                font.unicode = Codes::read(&data).text;
            }
        }
        let num = |o: &Obj| doc.get(o).num();
        if composite {
            font.usual = Some(doc.of(&inner, "DW").num().unwrap_or(1000.) / 1000.);
            let list = doc.of(&inner, "W");
            let mut list = list.array().iter();
            while let (Some(from), Some(next)) = (list.next().and_then(num), list.next()) {
                let from = from.max(0.) as u32;
                match doc.get(next) {
                    Obj::Array(each) => font.widths.extend(each.iter().take(65536).enumerate().filter_map(|(i, w)| Some((from + i as u32, num(w)? / 1000.)))),
                    to => {
                        let (Some(to), Some(w)) = (to.num(), list.next().and_then(num)) else { break };
                        font.widths.extend((from..=(to.max(0.) as u32).min(from.saturating_add(65535))).map(|c| (c, w / 1000.)));
                    }
                }
            }
            match doc.of(d, "Encoding") {
                Obj::Stream(s) => font.codes = doc.data(&s).ok().map(|d| Codes::read(&d)),
                name => font.utf16 = name.as_name().contains("UCS2") || name.as_name().contains("UTF16"),
            }
            if let Obj::Stream(s) = doc.of(&inner, "CIDToGIDMap") {
                font.gids = doc.data(&s).ok();
            }
        } else {
            let from = doc.of(d, "FirstChar").int().unwrap_or(0).clamp(0, 255) as u32;
            let scale = if kind == "Type3" { matrix(doc, d.get("FontMatrix")).map_or(0.001, |m| m.sx) } else { 0.001 };
            font.widths = doc.of(d, "Widths").array().iter().take(256).enumerate().filter_map(|(i, w)| Some((from + i as u32, num(w)? * scale))).collect();
            font.usual = doc.of(&about, "MissingWidth").num().map(|w| w / 1000.).filter(|_| !font.widths.is_empty());
            font.name_codes(doc, d, base);
        }
        if kind == "Type3" {
            font.type3 = Some(Type3 { procs: doc.of(d, "CharProcs").dict(), matrix: matrix(doc, d.get("FontMatrix")).unwrap_or(Transform::from_scale(0.001, 0.001)), resources: doc.of(d, "Resources").dict() });
        }
        font
    }
    fn name_codes(&mut self, doc: &Doc, d: &Dict, base: &str) {
        let how = doc.of(d, "Encoding");
        let named = |name: &str| match name {
            "WinAnsiEncoding" => Some(Encoding::Win),
            "MacRomanEncoding" => Some(Encoding::Mac),
            "StandardEncoding" => Some(Encoding::Standard),
            _ => None,
        };
        let (table, changes) = match &how {
            Obj::Name(n) => (named(n), vec![]),
            o => (named(doc.of(&o.dict(), "BaseEncoding").as_name()), doc.of(&o.dict(), "Differences").array().to_vec()),
        };
        let own = matches!(self.program, Program::Cff(..) | Program::Type1(_) | Program::True(_));
        let table = table.or(match base {
            _ if own => None,
            b if b.starts_with("Symbol") => Some(Encoding::Symbol),
            b if b.starts_with("ZapfDingbats") => Some(Encoding::Dingbats),
            _ => Some(Encoding::Standard),
        });
        // A symbol font in the file goes by its own codes.
        self.symbolic &= table.is_none() || matches!(self.program, Program::True(_));
        self.names = (0..=255u8).map(|b| match (table, &self.program) {
            (Some(t), _) => encoded(t, b).map(name_of),
            (None, Program::Type1(t)) => t.names.get(&b).cloned(),
            (None, Program::Cff(data, _)) => Cff::parse(data).and_then(|t| t.name_of(t.of_code(b)?).map(str::to_owned)),
            (None, _) if !self.symbolic => encoded(Encoding::Standard, b).map(name_of),
            _ => None,
        }).collect();
        let mut code = 0usize;
        for o in &changes {
            match doc.get(o) {
                Obj::Num(n) => code = n.max(0.) as usize,
                Obj::Name(n) => {
                    if let Some(slot) = self.names.get_mut(code) {
                        *slot = Some(n.to_string());
                    }
                    code += 1;
                }
                _ => {}
            }
        }
    }
    /// The letters that a string shows.
    pub fn chars(&self, s: &[u8]) -> Vec<Char> {
        let mut out = Vec::with_capacity(s.len());
        let mut at = 0;
        while at < s.len() {
            let len = match &self.codes {
                _ if !self.composite => 1,
                Some(c) => c.length(&s[at..]),
                None => 2,
            }.min(s.len() - at);
            let code = s[at..at + len].iter().fold(0, |n, b| n << 8 | *b as u32);
            out.push(Char { code, len, width: self.width(code, len) });
            at += len;
        }
        out
    }
    fn width(&self, code: u32, len: usize) -> f32 {
        let key = if self.composite { self.cid(code, len) } else { code };
        self.widths.get(&key).copied().or(self.usual).unwrap_or(-1.)
    }
    fn cid(&self, code: u32, len: usize) -> u32 {
        // Adobe's lists for Chinese, Japanese and Korean all begin with these.
        if self.utf16 && (0x20..0x7f).contains(&code) {
            return code - 31;
        }
        self.codes.as_ref().map_or(code, |c| c.cid(code, len))
    }
    /// What a letter reads as.
    pub fn text(&self, code: u32) -> String {
        if let Some(t) = self.unicode.get(&code) {
            return t.clone();
        }
        if self.composite {
            return if self.utf16 { char::from_u32(code).map(String::from).unwrap_or_default() } else { String::new() };
        }
        match self.names.get(code as usize) {
            Some(Some(name)) => unicode(name).map(String::from).unwrap_or_default(),
            _ => char::from_u32(code).filter(|c| !c.is_control()).map(String::from).unwrap_or_default(),
        }
    }
    /// The code for a character, if the font has the letter.
    pub fn code_for(&self, c: &str, outlines: &mut Outlines) -> Option<(u32, usize)> {
        let most = if self.composite { 0xffff } else { 0xff };
        let known = self.unicode.iter().filter(|(_, t)| *t == c).map(|(c, _)| *c).min();
        let code = known.or_else(|| (0..256).filter(|_| !self.composite).find(|n| self.names.get(*n as usize).is_some_and(Option::is_some) && self.text(*n) == c)).filter(|n| *n <= most)?;
        let there = c.trim().is_empty() || self.type3.as_ref().is_some_and(|t| t.procs.has(&self.names.get(code as usize).cloned().flatten().unwrap_or_default())) || self.shape(code, outlines).is_some();
        there.then_some((code, if self.composite { 2 } else { 1 }))
    }
    pub fn glyph_name(&self, code: u32) -> &str {
        self.names.get(code as usize).and_then(|n| n.as_deref()).unwrap_or("")
    }
    /// How a letter looks at a font size of 1.
    pub fn shape(&self, code: u32, outlines: &mut Outlines) -> Option<Arc<Path>> {
        if let Some(p) = self.shapes.lock().unwrap_or_else(|e| e.into_inner()).get(&code) {
            return p.clone();
        }
        let p = self.draw(code, outlines).map(Arc::new);
        self.shapes.lock().unwrap_or_else(|e| e.into_inner()).insert(code, p.clone());
        p
    }
    /// How wide a letter is where the file doesn't say.
    pub fn natural(&self, code: u32, outlines: &mut Outlines) -> f32 {
        match &self.program {
            Program::System(face) => outlines.get(face, &self.text(code)).advance,
            Program::True(data) => File::parse(data).and_then(|f| Some(f.advance(self.true_glyph(&f, code)?)? / f.units)).unwrap_or(0.5),
            Program::Type1(t) => t.names.get(&(code as u8)).map_or(0.5, |n| t.outline(n, &mut Pen(PathBuilder::new(), 1.)) * t.scale),
            _ => 0.5,
        }
    }
    fn draw(&self, code: u32, outlines: &mut Outlines) -> Option<Path> {
        let cid = if self.composite { self.cid(code, 2) } else { code };
        match &self.program {
            Program::True(data) => {
                let face = File::parse(data)?;
                let glyph = if !self.composite {
                    self.true_glyph(&face, code)?
                } else if let Some(map) = &self.gids {
                    let at = cid as usize * 2;
                    u16::from_be_bytes([*map.get(at)?, *map.get(at + 1)?])
                } else if self.utf16 {
                    face.of_char(char::from_u32(code)?)?
                } else {
                    cid as u16
                };
                let mut pen = Pen(PathBuilder::new(), 1. / face.units);
                face.outline(glyph, &mut pen)?;
                pen.0.finish()
            }
            Program::Cff(data, cids) => {
                let table = Cff::parse(data)?;
                let glyph = if self.composite {
                    if cids.is_empty() { cid as u16 } else { *cids.get(&cid)? }
                } else {
                    self.names.get(code as usize)?.as_deref().and_then(|n| table.named(n)).or_else(|| table.of_code(code as u8))?
                };
                let mut pen = Pen(PathBuilder::new(), table.scale);
                table.outline(glyph, &mut pen)?;
                pen.0.finish()
            }
            Program::Type1(t) => {
                let mut pen = Pen(PathBuilder::new(), t.scale);
                t.outline(self.names.get(code as usize)?.as_deref()?, &mut pen);
                pen.0.finish()
            }
            Program::Type3 => None,
            Program::System(face) => {
                let text = self.text(code);
                if text.trim().is_empty() {
                    return None;
                }
                let o = outlines.get(face, &text);
                // As wide as in the font that is missing.
                let width = self.width(code, 2);
                let fit = if width > 0. && o.advance > 0. { (width / o.advance).clamp(0.4, 1.4) } else { 1. };
                path_of(&o.segs)?.transform(Transform::from_scale(fit, 1.))
            }
        }
    }
    /// Which glyph of a TrueType font a code of one byte means.
    fn true_glyph(&self, face: &File, code: u32) -> Option<u16> {
        let tables = face.maps();
        let look = |platform: u16, encoding: Option<u16>, c: u32| {
            tables.iter().filter(|t| t.platform == platform && encoding.is_none_or(|e| t.encoding == e)).find_map(|t| t.get(c))
        };
        let name = self.names.get(code as usize).and_then(|n| n.as_deref());
        let by_name = || {
            let c = unicode(name?)?;
            look(3, Some(1), c as u32).or_else(|| look(0, None, c as u32)).or_else(|| look(3, Some(10), c as u32))
                .or_else(|| look(1, None, (0..=255u8).find(|b| encoded(Encoding::Mac, *b) == Some(c))? as u32))
        };
        let by_code = || look(3, Some(0), code).or_else(|| look(3, Some(0), 0xf000 + code)).or_else(|| look(1, None, code));
        let found = if self.symbolic { by_code().or_else(by_name) } else { by_name().or_else(by_code) };
        found.or_else(|| face.named(name?))
        // A font without any list has its letters in the order of the codes.
        .or_else(|| tables.is_empty().then_some(code as u16))
    }
    /// The font on this computer that is most like this one.
    pub fn face(&self, doc: &Doc, d: &Dict) -> Face {
        match &self.program {
            Program::System(f) => f.clone(),
            _ => {
                let inner = doc.of(d, "DescendantFonts").array().first().map(|f| doc.get(f).dict()).unwrap_or_else(|| d.clone());
                let about = doc.of(&inner, "FontDescriptor").dict();
                let name = if d.has("BaseFont") { doc.of(d, "BaseFont") } else { doc.of(&about, "FontName") };
                let name = name.as_name();
                substitute(name.split_once('+').map_or(name, |n| n.1), doc.of(&about, "Flags").int().unwrap_or(0))
            }
        }
    }
}
fn program(data: Vec<u8>) -> Option<Program> {
    if File::parse(&data).is_some() {
        return Some(Program::True(data));
    }
    if data.starts_with(b"%!") || data.starts_with(&[0x80, 1]) {
        return Type1::read(&data).map(Program::Type1);
    }
    let cids = Cff::parse(&data)?.cids().into_iter().collect();
    Some(Program::Cff(data, cids))
}
/// A family of this computer like the font of that name.
fn substitute(name: &str, flags: i64) -> Face {
    let low = name.to_ascii_lowercase().replace([' ', '-', ','], "");
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    let known = crate::shared::FONTS.iter().find(|f| low.starts_with(&f.to_ascii_lowercase().replace(' ', "")));
    let face = match known {
        Some(f) => f,
        None if low.starts_with("symbol") || low.starts_with("zapfdingbats") => "Segoe UI Symbol",
        None if flags & 1 != 0 || has(&["courier", "mono", "consol", "typewriter"]) => "Courier New",
        None if has(&["times", "serif", "roman", "georgia", "garamond", "minion", "palat", "bookman", "cambria", "century"]) && !has(&["sans"]) || flags & 2 != 0 && !has(&["helvetica", "arial"]) => "Times New Roman",
        None => "Arial",
    };
    (face.into(), has(&["bold", "black", "heavy", "semibd", "demi"]) || flags & 1 << 18 != 0, has(&["italic", "oblique"]) || flags & 64 != 0)
}

// ----- Lists of codes ------------------------------------------------------------------

/// What codes stand for: CIDs, or text.
#[derive(Default)]
struct Codes {
    /// How many bytes, and from where to where.
    spaces: Vec<(usize, u32, u32)>,
    cids: Vec<(usize, u32, u32, u32)>,
    text: HashMap<u32, String>,
}
impl Codes {
    fn read(data: &[u8]) -> Self {
        let mut out = Self::default();
        let mut l = Lexer::content(data);
        let mut stack: Vec<Obj> = vec![];
        let num = |o: &Obj| o.bytes().iter().take(4).fold(0, |n, b| n << 8 | *b as u32);
        let text = |b: &[u8]| String::from_utf16_lossy(&b.chunks(2).map(|c| if c.len() == 2 { u16::from_be_bytes([c[0], c[1]]) } else { c[0] as u16 }).collect::<Vec<_>>());
        while let Some(t) = l.next() {
            let word = match t {
                Token::Obj(o) => {
                    if stack.len() < 100_000 {
                        stack.push(o);
                    }
                    continue;
                }
                Token::Word(w) => w,
            };
            match word.as_str() {
                "endcodespacerange" => out.spaces.extend(stack.chunks_exact(2).map(|c| (c[0].bytes().len(), num(&c[0]), num(&c[1])))),
                "endcidrange" => out.cids.extend(stack.chunks_exact(3).map(|c| (c[0].bytes().len(), num(&c[0]), num(&c[1]), c[2].int().unwrap_or(0) as u32))),
                "endcidchar" => out.cids.extend(stack.chunks_exact(2).map(|c| (c[0].bytes().len(), num(&c[0]), num(&c[0]), c[1].int().unwrap_or(0) as u32))),
                "endbfchar" => out.text.extend(stack.chunks_exact(2).map(|c| (num(&c[0]), text(c[1].bytes())))),
                "endbfrange" => {
                    for c in stack.chunks_exact(3) {
                        let (from, to) = (num(&c[0]), num(&c[1]));
                        for (i, code) in (from..=to).take(65536).enumerate() {
                            let is = match &c[2] {
                                Obj::Array(each) => each.get(i).map(|t| text(t.bytes())),
                                first => {
                                    // The last number goes up.
                                    let mut b = first.bytes().to_vec();
                                    let mut add = i;
                                    for d in b.iter_mut().rev() {
                                        add += *d as usize;
                                        *d = add as u8;
                                        add >>= 8;
                                    }
                                    Some(text(&b))
                                }
                            };
                            out.text.extend(is.map(|t| (code, t)));
                        }
                    }
                }
                w if w.starts_with("begin") => {}
                _ => {}
            }
            stack.clear();
        }
        out.text.values_mut().for_each(|t| t.retain(|c| c != '\0'));
        out
    }
    fn length(&self, s: &[u8]) -> usize {
        for len in 1..=s.len().min(4) {
            let code = s[..len].iter().fold(0, |n, b| n << 8 | *b as u32);
            if self.spaces.iter().any(|r| r.0 == len && (r.1..=r.2).contains(&code)) {
                return len;
            }
        }
        self.spaces.iter().map(|r| r.0).min().unwrap_or(2).max(1)
    }
    fn cid(&self, code: u32, len: usize) -> u32 {
        if self.cids.is_empty() {
            return code;
        }
        self.cids.iter().find(|r| r.0 == len && (r.1..=r.2).contains(&code)).map_or(0, |r| r.3 + code - r.1)
    }
}

// ----- Type 1 ------------------------------------------------------------------

struct Type1 {
    glyphs: HashMap<String, Vec<u8>>,
    subrs: HashMap<usize, Vec<u8>>,
    names: HashMap<u8, String>,
    scale: f32,
}
fn type1_open(data: &[u8], mut key: u16, skip: usize) -> Vec<u8> {
    let out: Vec<u8> = data.iter().map(|&b| {
        let plain = b ^ (key >> 8) as u8;
        key = (b as u16).wrapping_add(key).wrapping_mul(52845).wrapping_add(22719);
        plain
    }).collect();
    out.get(skip..).unwrap_or_default().to_vec()
}
impl Type1 {
    fn read(data: &[u8]) -> Option<Self> {
        // As a file of its own, it is in blocks with a head of 6 bytes.
        let mut whole = vec![];
        let mut rest = data;
        while let [0x80, 1 | 2, a, b, c, d, more @ ..] = rest {
            let len = (u32::from_le_bytes([*a, *b, *c, *d]) as usize).min(more.len());
            whole.extend_from_slice(&more[..len]);
            rest = &more[len..];
        }
        let data = if whole.is_empty() { data } else { &whole };
        let cut = data.windows(5).position(|w| w == b"eexec")? + 5;
        let mut out = Self { glyphs: HashMap::new(), subrs: HashMap::new(), names: HashMap::new(), scale: 0.001 };
        out.head(&data[..cut]);
        let mut body = &data[cut..];
        while let [b' ' | b'\r' | b'\n' | b'\t', more @ ..] = body {
            body = more;
        }
        let hex = body.iter().take(4).all(|b| b.is_ascii_hexdigit());
        let packed: Vec<u8> = if hex {
            let digits: Vec<u32> = body.iter().filter_map(|b| (*b as char).to_digit(16)).collect();
            digits.chunks_exact(2).map(|d| (d[0] * 16 + d[1]) as u8).collect()
        } else {
            body.to_vec()
        };
        out.body(&type1_open(&packed, 55665, 4));
        (!out.glyphs.is_empty()).then_some(out)
    }
    fn head(&mut self, data: &[u8]) {
        let mut l = Lexer::content(data);
        let mut last: Vec<Obj> = vec![];
        let mut standard = true;
        while let Some(t) = l.next() {
            match t {
                Token::Obj(o) => last.push(o),
                Token::Word(w) => {
                    // "dup 65 /A put"
                    if let ("put", [.., Obj::Num(code), Obj::Name(name)]) = (w.as_str(), &last[..]) {
                        self.names.insert(*code as u8, name.to_string());
                        standard = false;
                    }
                    if let Some(m) = last.windows(2).find(|w| w[0].as_name() == "FontMatrix") {
                        self.scale = m[1].array().first().and_then(Obj::num).filter(|n| *n > 0.).unwrap_or(0.001);
                    }
                    last.clear();
                }
            }
        }
        if standard {
            self.names = (0..=255u8).filter_map(|b| Some((b, name_of(encoded(Encoding::Standard, b)?)))).collect();
        }
    }
    fn body(&mut self, data: &[u8]) {
        let mut l = Lexer::content(data);
        let mut skip = 4;
        let mut last: Vec<Obj> = vec![];
        while let Some(t) = l.next() {
            match t {
                Token::Obj(o) => {
                    if let ([.., Obj::Name(n)], Obj::Num(v)) = (&last[..], &o) {
                        if &**n == "lenIV" {
                            skip = v.max(0.) as usize;
                        }
                    }
                    last.push(o);
                    if last.len() > 8 {
                        last.remove(0);
                    }
                }
                Token::Word(w) if w == "RD" || w == "-|" => {
                    let len = last.last().and_then(Obj::int).unwrap_or(0).max(0) as usize;
                    let from = l.at + 1;
                    let Some(code) = data.get(from..from.saturating_add(len)) else { break };
                    l.at = from + len;
                    let code = type1_open(code, 4330, skip);
                    match &last[..] {
                        [.., Obj::Name(name), _] => {
                            self.glyphs.entry(name.to_string()).or_insert(code);
                        }
                        [.., Obj::Num(n), _] => {
                            self.subrs.insert(*n as usize, code);
                        }
                        _ => {}
                    }
                    last.clear();
                }
                Token::Word(_) => last.clear(),
            }
        }
    }
    /// Draws a letter and returns its width.
    fn outline(&self, name: &str, pen: &mut Pen) -> f32 {
        let mut run = Type1Run { font: self, pen, stack: vec![], back: vec![], at: (0., 0.), width: 0., flex: None, open: false, steps: 0 };
        if let Some(code) = self.glyphs.get(name) {
            run.go(code, 0);
        }
        if run.open {
            run.pen.close();
        }
        run.width
    }
}
struct Type1Run<'a, 'p> {
    font: &'a Type1,
    pen: &'p mut Pen,
    stack: Vec<f32>,
    /// What PostScript would have on its own stack.
    back: Vec<f32>,
    at: (f32, f32),
    width: f32,
    /// The points of a curve that is nearly flat.
    flex: Option<Vec<(f32, f32)>>,
    open: bool,
    steps: usize,
}
impl Type1Run<'_, '_> {
    fn by(&mut self, x: f32, y: f32) -> (f32, f32) {
        self.at = (self.at.0 + x, self.at.1 + y);
        self.at
    }
    fn start(&mut self, x: f32, y: f32) {
        let (x, y) = self.by(x, y);
        if let Some(f) = &mut self.flex {
            f.push((x, y));
            return;
        }
        if self.open {
            self.pen.close();
        }
        self.pen.move_to(x, y);
        self.open = true;
    }
    fn line(&mut self, x: f32, y: f32) {
        let (x, y) = self.by(x, y);
        self.pen.line_to(x, y);
    }
    fn curve(&mut self, d: [f32; 6]) {
        let (a, b, c) = (self.by(d[0], d[1]), self.by(d[2], d[3]), self.by(d[4], d[5]));
        self.pen.curve_to(a.0, a.1, b.0, b.1, c.0, c.1);
    }
    /// False when the letter is done.
    fn go(&mut self, code: &[u8], depth: usize) -> bool {
        let mut i = 0;
        while let Some(&b) = code.get(i) {
            i += 1;
            self.steps += 1;
            if depth > 10 || self.steps > 100_000 || self.stack.len() > 200 {
                return false;
            }
            let byte = |i: usize| code.get(i).copied().unwrap_or(0);
            match b {
                32..=246 => self.stack.push(b as f32 - 139.),
                247..=250 => {
                    self.stack.push((b as f32 - 247.) * 256. + byte(i) as f32 + 108.);
                    i += 1;
                }
                251..=254 => {
                    self.stack.push(-(b as f32 - 251.) * 256. - byte(i) as f32 - 108.);
                    i += 1;
                }
                255 => {
                    self.stack.push(i32::from_be_bytes([byte(i), byte(i + 1), byte(i + 2), byte(i + 3)]) as f32);
                    i += 4;
                }
                _ => {
                    let n = |k: usize| self.stack.get(k).copied().unwrap_or(0.);
                    let d = [n(0), n(1), n(2), n(3), n(4), n(5)];
                    let mut clear = true;
                    match b {
                        4 => self.start(0., d[0]),
                        5 => self.line(d[0], d[1]),
                        6 => self.line(d[0], 0.),
                        7 => self.line(0., d[0]),
                        8 => self.curve(d),
                        9 => {
                            if self.open {
                                self.pen.close();
                            }
                            self.open = false;
                        }
                        10 => {
                            clear = false;
                            let n = self.stack.pop().unwrap_or(-1.) as usize;
                            if let Some(sub) = self.font.subrs.get(&n) {
                                if !self.go(sub, depth + 1) {
                                    return false;
                                }
                            }
                        }
                        11 => return true,
                        13 => {
                            self.width = d[1];
                            self.at = (d[0], 0.);
                        }
                        14 => return false,
                        21 => self.start(d[0], d[1]),
                        22 => self.start(d[0], 0.),
                        30 => self.curve([0., d[0], d[1], d[2], d[3], 0.]),
                        31 => self.curve([d[0], 0., d[1], d[2], 0., d[3]]),
                        12 => {
                            let op = byte(i);
                            i += 1;
                            match op {
                                6 => {
                                    // A letter with an accent on it.
                                    let part = |c: f32| encoded(Encoding::Standard, c as u8).map(name_of).and_then(|n| self.font.glyphs.get(&n));
                                    let (base, accent) = (part(d[3]), part(d[4]));
                                    let (width, at) = (self.width, self.at.0);
                                    self.stack.clear();
                                    if let Some(c) = base {
                                        self.go(c, depth + 1);
                                    }
                                    if let Some(c) = accent {
                                        self.stack.clear();
                                        // It starts at its own side, moved.
                                        let mut run = Type1Run { font: self.font, pen: &mut Pen(PathBuilder::new(), self.pen.1), stack: vec![], back: vec![], at: (0., 0.), width: 0., flex: None, open: false, steps: self.steps };
                                        run.go(c, depth + 1);
                                        let made = std::mem::replace(&mut run.pen.0, PathBuilder::new()).finish();
                                        let by = Transform::from_translate((at + d[1] - d[0]) * self.pen.1, d[2] * self.pen.1);
                                        if let Some(p) = made.and_then(|p| p.transform(by)) {
                                            self.pen.0.push_path(&p);
                                        }
                                    }
                                    self.width = width;
                                    return false;
                                }
                                7 => {
                                    self.width = d[2];
                                    self.at = (d[0], d[1]);
                                }
                                12 => {
                                    clear = false;
                                    let (b, a) = (self.stack.pop().unwrap_or(1.), self.stack.pop().unwrap_or(0.));
                                    self.stack.push(a / b);
                                }
                                16 => {
                                    clear = false;
                                    let (which, count) = (self.stack.pop().unwrap_or(0.) as i32, self.stack.pop().unwrap_or(0.).max(0.) as usize);
                                    let from = self.stack.len().saturating_sub(count);
                                    let args = self.stack.split_off(from);
                                    match which {
                                        1 => self.flex = Some(vec![]),
                                        2 => {}
                                        0 => {
                                            if let Some(&[_, a, b, c, d, e, f]) = self.flex.take().as_deref() {
                                                self.pen.curve_to(a.0, a.1, b.0, b.1, c.0, c.1);
                                                self.pen.curve_to(d.0, d.1, e.0, e.1, f.0, f.1);
                                            }
                                            self.back = vec![self.at.1, self.at.0];
                                        }
                                        3 => self.back = vec![3.],
                                        _ => self.back = args.into_iter().rev().collect(),
                                    }
                                }
                                17 => {
                                    clear = false;
                                    let v = self.back.pop().unwrap_or(0.);
                                    self.stack.push(v);
                                }
                                33 => self.at = (d[0], d[1]),
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                    if clear {
                        self.stack.clear();
                    }
                }
            }
        }
        true
    }
}
