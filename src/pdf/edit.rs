//! Changes to a PDF: text, marks and drawings on its pages, its forms, its
//! pages, and the text that is there already.
//!
//! Places here are in points from the top left of a page as it is shown.
use super::{draw::{self, Engine, Letter}, font::{win_ansi, Font}, object::{write, Dict, Doc, Lexer, Obj, Page, Token}, Glyphs};
use crate::{files::Result, outline::{clusters, Face}};
use std::{fmt::Write, sync::Arc};
use tiny_skia::Point;

pub type Area = [f32; 4];
pub type Color = [f32; 3];

/// From a place as it is shown to one on the page as the file has it.
pub fn to_page(page: &Page, (x, y): (f32, f32)) -> (f32, f32) {
    let mut p = Point::from_xy(x, y);
    page.matrix(1.).invert().unwrap_or_default().map_point(&mut p);
    (p.x, p.y)
}
/// The other way around, for an area.
pub fn shown(page: &Page, a: Area) -> Area {
    around(&[(a[0], a[1]), (a[2], a[3])].map(|(x, y)| {
        let mut p = Point::from_xy(x, y);
        page.matrix(1.).map_point(&mut p);
        (p.x, p.y)
    }))
}
fn around(points: &[(f32, f32)]) -> Area {
    points.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |a, p| [a[0].min(p.0), a[1].min(p.1), a[2].max(p.0), a[3].max(p.1)])
}
fn within(a: Area, (x, y): (f32, f32)) -> bool {
    (a[0]..=a[2]).contains(&x) && (a[1]..=a[3]).contains(&y)
}

// ----- Writing text ------------------------------------------------------------------

/// A code of the Windows code page for a character that it has.
fn latin(c: char) -> Option<u8> {
    (32..=255u8).find(|b| win_ansi(*b) == c && !matches!(b, 0x7f | 0x81 | 0x8d | 0x8f | 0x90 | 0x9d))
}
/// How wide a text is for a font size of 1.
fn measure(engine: &mut Engine, face: &Face, text: &str) -> f32 {
    clusters(text).iter().map(|c| engine.outlines.get(face, c).advance).sum()
}
pub fn usual() -> Face {
    ("Arial".into(), false, false)
}
/// What shows these lines from `at` down, and the fonts that takes.
fn lines(doc: &mut Doc, engine: &mut Engine, face: &Face, lines: &[(f32, &str)], top: f32, size: f32, step: f32) -> Result<(String, Dict)> {
    let mut out = String::new();
    let mut fonts = Dict::default();
    if face.0 == usual().0 && lines.iter().all(|l| l.1.chars().all(|c| latin(c).is_some())) {
        // A font that every reader has.
        let name = match (face.1, face.2) {
            (false, false) => "Helvetica",
            (true, false) => "Helvetica-Bold",
            (false, true) => "Helvetica-Oblique",
            (true, true) => "Helvetica-BoldOblique",
        };
        fonts.set("Helv", Dict::new([("Type", Obj::name("Font")), ("Subtype", Obj::name("Type1")), ("BaseFont", Obj::name(name)), ("Encoding", Obj::name("WinAnsiEncoding"))]).into());
        for (i, (x, text)) in lines.iter().enumerate() {
            write!(out, "BT /Helv {size:.2} Tf {x:.2} {:.2} Td <", top - size * 0.93 - i as f32 * step).unwrap();
            text.chars().filter_map(latin).for_each(|b| write!(out, "{b:02X}").unwrap());
            out.push_str("> Tj ET\n");
        }
        return Ok((out, fonts));
    }
    let mut glyphs = Glyphs::default();
    for (i, (x, text)) in lines.iter().enumerate() {
        write!(out, "BT {x:.2} {:.2} Td ", top - size * 0.93 - i as f32 * step).unwrap();
        for c in clusters(text) {
            let (font, code) = glyphs.code(face, c, &engine.outlines.get(face, c));
            write!(out, "/W{font} {size:.2} Tf <{code:02X}> Tj ").unwrap();
        }
        out.push_str("ET\n");
    }
    for (i, font) in add_fonts(doc, &glyphs)?.into_iter().enumerate() {
        fonts.set(&format!("W{i}"), font);
    }
    Ok((out, fonts))
}
/// Puts fonts made of shapes into the document.
fn add_fonts(doc: &mut Doc, glyphs: &Glyphs) -> Result<Vec<Obj>> {
    let fonts = glyphs.write(|data| match doc.add(Obj::stream(Dict::default(), &data)?) {
        Obj::Ref(n, _) => Ok(n as usize),
        _ => Err("The PDF can't be changed.".into()),
    })?;
    Ok(fonts.into_iter().map(|f| {
        let mut l = Lexer::object(f.as_bytes());
        let o = l.next().and_then(|t| if let Token::Obj(o) = t { Some(o) } else { None }).unwrap_or_default();
        doc.add(o)
    }).collect())
}
fn wrap(engine: &mut Engine, face: &Face, text: &str, size: f32, width: f32) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        let mut now = String::new();
        for word in line.split_inclusive(' ') {
            if !now.is_empty() && measure(engine, face, &format!("{now}{}", word.trim_end())) * size > width {
                out.push(std::mem::take(&mut now));
            }
            now.push_str(word);
        }
        out.push(now);
    }
    out
}
fn ink(c: Color) -> String {
    format!("{:.3} {:.3} {:.3}", c[0], c[1], c[2])
}

// ----- Annotations ------------------------------------------------------------------

/// Something that lies on a page, by the number of its object.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: u32,
    pub kind: String,
    pub area: Area,
}
pub fn items(doc: &Doc, page: &Page) -> Vec<Item> {
    doc.of(&page.dict, "Annots").array().iter().filter_map(|o| {
        let Obj::Ref(id, _) = *o else { return None };
        let d = doc.get(o).dict();
        let hidden = doc.of(&d, "F").int().unwrap_or(0) & (2 | 32) != 0;
        Some(Item { id, kind: doc.of(&d, "Subtype").as_name().into(), area: shown(page, doc.rect(d.get("Rect"))?) }).filter(|_| !hidden)
    }).collect()
}
pub fn item_at(doc: &Doc, page: &Page, at: (f32, f32)) -> Option<Item> {
    items(doc, page).into_iter().rev().find(|i| i.kind != "Popup" && within(i.area, at))
}
fn attach(doc: &mut Doc, page: &Page, mut item: Dict) -> u32 {
    item.set("Type", Obj::name("Annot"));
    item.set("F", 4.into()); // it is printed
    item.set("P", Obj::Ref(page.id, 0));
    let o = doc.add(item.into());
    let Obj::Ref(id, _) = o else { return 0 };
    let mut list = doc.of(&page.dict, "Annots").array().to_vec();
    list.push(o);
    set_list(doc, page, list);
    id
}
fn set_list(doc: &mut Doc, page: &Page, list: Vec<Obj>) {
    let now = doc.object(page.id).dict().with("Annots", Obj::list(list));
    doc.set(page.id, now.into());
}
pub fn remove(doc: &mut Doc, page: &Page, id: u32) {
    // With what is about it: the window of a note, and answers to it.
    let about = |o: &Obj| {
        let d = doc.get(o).dict();
        ["Parent", "IRT"].iter().any(|k| matches!(d.get(k), Obj::Ref(n, _) if *n == id))
    };
    let list = doc.of(&page.dict, "Annots").array().iter().filter(|o| !matches!(o, Obj::Ref(n, _) if *n == id) && !about(o)).cloned().collect();
    set_list(doc, page, list);
}
/// Moves text or a drawing.
pub fn shift(doc: &mut Doc, page: &Page, id: u32, by: (f32, f32)) {
    let (a, b) = (to_page(page, (0., 0.)), to_page(page, by));
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let mut d = doc.object(id).dict();
    let moved = |o: &Obj| Obj::nums(o.array().iter().filter_map(|n| doc.get(n).num()).enumerate().map(|(i, v)| v + if i % 2 == 0 { dx } else { dy }).collect::<Vec<_>>());
    for key in ["Rect", "QuadPoints", "CL"] {
        if let o @ Obj::Array(_) = doc.of(&d, key) {
            d.set(key, moved(&o));
        }
    }
    if let Obj::Array(all) = doc.of(&d, "InkList") {
        d.set("InkList", Obj::list(all.iter().map(|o| moved(&doc.get(o))).collect::<Vec<_>>()));
    }
    doc.set(id, d.into());
}
/// How something looks: `w` by `h` points, upright for who looks at the page.
fn looks(doc: &mut Doc, page: &Page, (w, h): (f32, f32), content: &str, resources: Dict) -> Result<Obj> {
    let (s, c) = (page.turn as f32).to_radians().sin_cos();
    let form = Dict::new([
        ("Type", Obj::name("XObject")),
        ("Subtype", Obj::name("Form")),
        ("BBox", Obj::nums([0., 0., w, h])),
        ("Matrix", Obj::nums([c, s, -s, c, 0., 0.])),
        ("Resources", resources.into()),
    ]);
    Ok(doc.add(Obj::stream(form, content.as_bytes())?))
}
const LEADING: f32 = 1.2;
/// How text that is put on a page looks.
#[derive(Clone, PartialEq, Debug)]
pub struct Look {
    pub face: Face,
    pub size: f32,
    pub color: Color,
}
impl Look {
    /// As PDF has it for notes, the way style sheets do.
    fn style(&self) -> String {
        let (name, bold, italic) = &self.face;
        let c = self.color.map(|v| (v * 255.).round() as u8);
        format!("font: {}{}{:.2}pt '{name}'; color: #{:02X}{:02X}{:02X}", if *italic { "italic " } else { "" }, if *bold { "bold " } else { "" }, self.size, c[0], c[1], c[2])
    }
}
/// A text that was put on a page, and how it looks.
pub fn text_of(doc: &Doc, id: u32) -> (String, Look) {
    let d = doc.object(id).dict();
    let (size, color, _) = default_look(&doc.of(&d, "DA").string());
    let mut face = usual();
    let style = doc.of(&d, "DS").string();
    if let Some((before, after)) = style.split_once("font:").and_then(|s| s.1.split(';').next()).and_then(|f| f.split_once("pt ")) {
        let name = after.split(',').next().unwrap_or("").trim().trim_matches(['\'', '"']);
        if !name.is_empty() && name.len() < 32 {
            face = (name.into(), before.contains("bold"), before.contains("italic"));
        }
    }
    (one_kind_of_line(&doc.of(&d, "Contents").string()), Look { face, size: if size > 0. { size } else { 12. }, color })
}
/// PDFs have all kinds of line ends.
fn one_kind_of_line(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}
/// Puts text on a page, or changes one that was put there.
pub fn put_text(doc: &mut Doc, engine: &mut Engine, page: &Page, at: (f32, f32), text: &str, look: &Look, old: Option<u32>) -> Result<Option<u32>> {
    let (size, color) = (look.size, look.color);
    if let Some(id) = old {
        if text.trim().is_empty() {
            remove(doc, page, id);
            return Ok(None);
        }
    } else if text.trim().is_empty() {
        return Ok(None);
    }
    let room = (page.size().0 - at.0 - 4.).max(size * 2.);
    let all = wrap(engine, &look.face, text, size, room);
    let step = size * LEADING;
    let width = all.iter().map(|l| measure(engine, &look.face, l) * size).fold(size, f32::max) + 4.;
    let height = step * all.len() as f32 + 4.;
    let rows: Vec<(f32, &str)> = all.iter().map(|l| (2., l.as_str())).collect();
    let (shows, fonts) = lines(doc, engine, &look.face, &rows, height - 2., size, step)?;
    let form = looks(doc, page, (width, height), &format!("{} rg\n{shows}", ink(color)), Dict::new([("Font", fonts.into())]))?;
    let corners = [to_page(page, at), to_page(page, (at.0 + width, at.1 + height))];
    let mut d = old.map(|id| doc.object(id).dict()).unwrap_or_default();
    for (key, value) in [
        ("Subtype", Obj::name("FreeText")),
        ("Rect", Obj::nums(around(&corners))),
        ("Contents", Obj::text(text)),
        ("DA", Obj::text(&format!("/Helv {size:.2} Tf {} rg", ink(color)))),
        ("DS", Obj::text(&look.style())),
        ("BS", Dict::new([("W", 0.into())]).into()),
        ("AP", Dict::new([("N", form)]).into()),
        ("RC", Obj::Null),
    ] {
        d.set(key, value);
    }
    if let Some(id) = old {
        doc.set(id, d.into());
        return Ok(Some(id));
    }
    Ok(Some(attach(doc, page, d)))
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mark {
    Highlight,
    Underline,
    Strike,
}
/// The areas that selected letters cover: one for each line, on the page as
/// the file has it.
pub fn rows(letters: &[Letter]) -> Vec<Area> {
    let mut out: Vec<Area> = vec![];
    for l in letters.iter().filter(|l| !l.text.is_empty()) {
        let a = l.area;
        match out.last_mut() {
            Some(r) if (a[1] - r[1]).abs() < l.size * 0.4 && (a[3] - r[3]).abs() < l.size * 0.4 && a[0] < r[2] + l.size * 3. && a[2] > r[0] - l.size => {
                *r = [r[0].min(a[0]), r[1].min(a[1]), r[2].max(a[2]), r[3].max(a[3])];
            }
            _ => out.push(a),
        }
    }
    out
}
pub fn mark(doc: &mut Doc, page: &Page, areas: &[Area], kind: Mark, color: Color) -> Result<()> {
    if areas.is_empty() {
        return Ok(());
    }
    let all = around(&areas.iter().flat_map(|a| [(a[0], a[1]), (a[2], a[3])]).collect::<Vec<_>>());
    let mut content = match kind {
        Mark::Highlight => format!("/G gs {} rg\n", ink(color)),
        _ => format!("{} rg\n", ink(color)),
    };
    for a in areas {
        let (h, line) = (a[3] - a[1], ((a[3] - a[1]) * 0.06).max(0.5));
        let (y, h) = match kind {
            Mark::Highlight => (a[1], h),
            Mark::Underline => (a[1] + h * 0.1, line),
            Mark::Strike => (a[1] + h * 0.45, line),
        };
        writeln!(content, "{:.2} {y:.2} {:.2} {h:.2} re f", a[0], a[2] - a[0]).unwrap();
    }
    let form = Dict::new([
        ("Type", Obj::name("XObject")),
        ("Subtype", Obj::name("Form")),
        ("BBox", Obj::nums(all)),
        // The text stays black under it.
        ("Group", Dict::new([("S", Obj::name("Transparency"))]).into()),
        ("Resources", Dict::new([("ExtGState", Dict::new([("G", Dict::new([("BM", Obj::name("Multiply"))]).into())]).into())]).into()),
    ]);
    let form = doc.add(Obj::stream(form, content.as_bytes())?);
    attach(doc, page, Dict::new([
        ("Subtype", Obj::name(match kind {
            Mark::Highlight => "Highlight",
            Mark::Underline => "Underline",
            Mark::Strike => "StrikeOut",
        })),
        ("Rect", Obj::nums(all)),
        ("QuadPoints", Obj::nums(areas.iter().flat_map(|a| [a[0], a[3], a[2], a[3], a[0], a[1], a[2], a[1]]).collect::<Vec<_>>())),
        ("C", Obj::nums(color)),
        ("AP", Dict::new([("N", form)]).into()),
    ]));
    Ok(())
}
/// Draws with a pen.
pub fn draw(doc: &mut Doc, page: &Page, strokes: &[Vec<(f32, f32)>], width: f32, color: Color) -> Result<()> {
    let strokes: Vec<Vec<(f32, f32)>> = strokes.iter().filter(|s| !s.is_empty()).map(|s| s.iter().map(|p| to_page(page, *p)).collect()).collect();
    let all: Vec<_> = strokes.concat();
    if all.is_empty() {
        return Ok(());
    }
    let a = around(&all);
    let area = [a[0] - width, a[1] - width, a[2] + width, a[3] + width];
    let mut content = format!("{} RG {width:.2} w 1 J 1 j\n", ink(color));
    for s in &strokes {
        write!(content, "{:.2} {:.2} m ", s[0].0, s[0].1).unwrap();
        // Through the middle between points, so that it has no corners.
        for p in s.windows(2) {
            let (a, b) = (p[0], p[1]);
            let m = ((a.0 + b.0) / 2., (a.1 + b.1) / 2.);
            write!(content, "{:.2} {:.2} {:.2} {:.2} v ", a.0 / 3. + m.0 * 2. / 3., a.1 / 3. + m.1 * 2. / 3., m.0, m.1).unwrap();
        }
        let end = s[s.len() - 1];
        writeln!(content, "{:.2} {:.2} l S", end.0, end.1).unwrap();
    }
    let form = Dict::new([("Type", Obj::name("XObject")), ("Subtype", Obj::name("Form")), ("BBox", Obj::nums(area))]);
    let form = doc.add(Obj::stream(form, content.as_bytes())?);
    attach(doc, page, Dict::new([
        ("Subtype", Obj::name("Ink")),
        ("Rect", Obj::nums(area)),
        ("InkList", Obj::list(strokes.iter().map(|s| Obj::nums(s.iter().flat_map(|p| [p.0, p.1]).collect::<Vec<_>>())))),
        ("C", Obj::nums(color)),
        ("BS", Dict::new([("W", width.into())]).into()),
        ("AP", Dict::new([("N", form)]).into()),
    ]));
    Ok(())
}

// ----- Forms ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    Text { value: String, lines: bool, most: Option<usize> },
    /// Is it checked.
    Check(bool),
    /// What a list has to choose from: what each is in the form, and what is
    /// shown for it. And which one is chosen, if it is one of them.
    Choice { value: String, options: Vec<(String, String)>, at: Option<usize> },
    /// A list where several can be chosen.
    Several,
    /// What is typed in isn't to be seen, nor saved.
    Password,
}
/// What a field has from itself or from those it is part of.
fn inherited(doc: &Doc, d: &Dict, key: &str) -> Obj {
    let mut d = d.clone();
    for _ in 0..30 {
        if d.has(key) {
            return doc.of(&d, key);
        }
        if !d.has("Parent") {
            break;
        }
        d = doc.of(&d, "Parent").dict();
    }
    Obj::Null
}
pub fn field(doc: &Doc, id: u32) -> Option<Field> {
    let d = doc.object(id).dict();
    let flags = inherited(doc, &d, "Ff").int().unwrap_or(0);
    if flags & 1 != 0 {
        return None; // it can't be filled in
    }
    let kind = inherited(doc, &d, "FT");
    if kind.as_name() == "Tx" && flags & PASSWORD != 0 {
        return Some(Field::Password);
    }
    let value = |o: Obj| match &o {
        Obj::Stream(s) => String::from_utf8_lossy(&doc.data(s).unwrap_or_default()).into_owned(),
        Obj::Array(a) => a.first().map(|o| doc.get(o).string()).unwrap_or_default(),
        o => o.string(),
    };
    Some(match kind.as_name() {
        "Tx" => Field::Text { value: one_kind_of_line(&value(inherited(doc, &d, "V"))), lines: flags & 1 << 12 != 0, most: inherited(doc, &d, "MaxLen").int().map(|n| n.max(0) as usize) },
        "Btn" if flags & 1 << 16 == 0 => Field::Check(!matches!(doc.of(&d, "AS").as_name(), "" | "Off")),
        "Ch" if flags & 1 << 21 != 0 || inherited(doc, &d, "V").array().len() > 1 => Field::Several,
        "Ch" => {
            let options: Vec<(String, String)> = inherited(doc, &d, "Opt").array().iter().map(|o| match doc.get(o) {
                Obj::Array(a) => {
                    let part = |i: usize| a.get(i).map(|o| doc.get(o).string());
                    let code = part(0).unwrap_or_default();
                    (code.clone(), part(1).unwrap_or(code))
                }
                o => (o.string(), o.string()),
            }).collect();
            let value = value(inherited(doc, &d, "V"));
            // Where some have the same code, the number tells them apart.
            let said = match inherited(doc, &d, "I").array() {
                [one] => doc.get(one).int().and_then(|n| usize::try_from(n).ok()),
                _ => None,
            };
            let at = said.filter(|n| options.get(*n).is_some_and(|o| o.0 == value)).or_else(|| options.iter().position(|o| o.0 == value));
            Field::Choice { value, options, at }
        }
        _ => return None,
    })
}
/// The object that has the value: the widget, or what it is a part of.
fn owner(doc: &Doc, id: u32) -> u32 {
    let mut id = id;
    for _ in 0..30 {
        let d = doc.object(id).dict();
        match d.get("Parent") {
            Obj::Ref(up, _) if !d.has("T") => id = *up,
            _ => break,
        }
    }
    id
}
/// All the places where a field is shown.
fn widgets(doc: &Doc, owner: u32) -> Vec<u32> {
    let kids: Vec<u32> = doc.of(&doc.object(owner).dict(), "Kids").array().iter().filter_map(|o| if let Obj::Ref(n, _) = o { Some(*n) } else { None }).collect();
    if kids.is_empty() { vec![owner] } else { kids }
}
/// The mark of a field that what is typed in isn't to be seen, nor saved.
const PASSWORD: i64 = 1 << 13;
/// Whether the form is there a second time, as Adobe's newer kind (XFA).
/// Programs that know it show that one, and it can have more than this one.
pub fn is_double(doc: &Doc) -> bool {
    doc.of(&doc.of(&doc.catalog().1, "AcroForm").dict(), "XFA") != Obj::Null
}
/// Leaves only the plain form, which can be filled in here. Its fields stay,
/// but not what only the newer one has, so the user has to agree first.
pub fn make_plain(doc: &mut Doc) {
    let (root, mut catalog) = doc.catalog();
    let mut form = doc.of(&catalog, "AcroForm").dict();
    form.set("XFA", Obj::Null);
    if let Obj::Ref(n, _) = *catalog.get("AcroForm") {
        doc.set(n, form.into());
    } else {
        catalog.set("AcroForm", form.into());
        doc.set(root, catalog.into());
    }
}
/// Checks a box or takes the check off. Of several that belong together,
/// only one stays checked.
pub fn toggle(doc: &mut Doc, id: u32) -> Result<()> {
    if is_double(doc) {
        return Err(DOUBLE.into());
    }
    let d = doc.object(id).dict();
    let states = doc.of(&doc.of(&d, "AP").dict(), "N").dict();
    let on = states.iter().map(|s| s.0.to_owned()).find(|s| s != "Off").unwrap_or("Yes".into());
    let radio = inherited(doc, &d, "Ff").int().unwrap_or(0) & 1 << 15 != 0;
    let checked = !matches!(doc.of(&d, "AS").as_name(), "" | "Off");
    let state = if checked && !radio { "Off".to_owned() } else { on };
    let owner = owner(doc, id);
    for w in widgets(doc, owner) {
        let mut d = doc.object(w).dict();
        let has = doc.of(&doc.of(&d, "AP").dict(), "N").dict().has(&state);
        d.set("AS", Obj::name(if w == id || has { &state } else { "Off" }));
        doc.set(w, d.into());
    }
    let d = doc.object(owner).dict().with("V", Obj::name(&state));
    doc.set(owner, d.into());
    Ok(())
}
const DOUBLE: &str = "This form is also there as an Adobe XFA form, which would be lost.";
/// The size, color and font name that text in a field has.
fn default_look(da: &str) -> (f32, Color, String) {
    let words: Vec<&str> = da.split_whitespace().collect();
    let num = |i: usize| words.get(i).and_then(|w| w.parse().ok()).unwrap_or(0f32);
    let (mut size, mut color, mut font) = (0., [0.; 3], String::new());
    for (i, w) in words.iter().enumerate() {
        match *w {
            "Tf" if i > 1 => (size, font) = (num(i - 1), words[i - 2].trim_start_matches('/').into()),
            "g" if i > 0 => color = [num(i - 1); 3],
            "rg" if i > 2 => color = [num(i - 3), num(i - 2), num(i - 1)],
            _ => {}
        }
    }
    (size, color, font)
}
pub fn fill(doc: &mut Doc, engine: &mut Engine, id: u32, value: &str) -> Result<()> {
    fill_in(doc, engine, id, value, None)
}
/// Chooses one of a list. The form gets its code, and people see its name.
pub fn choose(doc: &mut Doc, engine: &mut Engine, id: u32, n: usize) -> Result<()> {
    let Some(Field::Choice { options, .. }) = field(doc, id) else { return Err("This list can't be changed.".into()) };
    let Some((code, _)) = options.get(n) else { return Err("This isn't in the list.".into()) };
    fill_in(doc, engine, id, code, Some((n, &options)))
}
pub const NO_PASSWORDS: &str = "This field is for a password. Wordpad++ doesn't fill it in, as the password would be saved in the file, where anyone who has the file can read it.";
fn fill_in(doc: &mut Doc, engine: &mut Engine, id: u32, value: &str, chosen: Option<(usize, &[(String, String)])>) -> Result<()> {
    if is_double(doc) {
        return Err(DOUBLE.into());
    }
    if field(doc, id) == Some(Field::Password) {
        return Err(NO_PASSWORDS.into());
    }
    let (_, catalog) = doc.catalog();
    let form = doc.of(&catalog, "AcroForm").dict();
    let owner = owner(doc, id);
    let d = doc.object(owner).dict().with("V", Obj::text(value)).with("RV", Obj::Null).with("I", chosen.map_or(Obj::Null, |c| Obj::list([(c.0 as i32).into()])));
    doc.set(owner, d.into());
    for w in widgets(doc, owner) {
        let mut d = doc.object(w).dict();
        let Some(r) = doc.rect(d.get("Rect")) else { continue };
        let da = inherited(doc, &d, "DA");
        let da = if da.is_null() { doc.of(&form, "DA") } else { da };
        let (size, color, _) = default_look(&da.string());
        let flags = inherited(doc, &d, "Ff").int().unwrap_or(0);
        // A list that shows several of its lines, and not just the chosen one.
        let list = chosen.filter(|_| flags & 1 << 17 == 0);
        let many = flags & 1 << 12 != 0 && chosen.is_none() || list.is_some();
        let how = doc.of(&d, "MK").dict();
        let turn = doc.of(&how, "R").int().unwrap_or(0).rem_euclid(360) as f32;
        let (mut width, mut height) = (r[2] - r[0], r[3] - r[1]);
        if turn % 180. != 0. {
            std::mem::swap(&mut width, &mut height);
        }
        let mut size = if size > 0. { size } else if many { 12f32.min(height * 0.7) } else { (height * 0.7).clamp(4., 24.) };
        let value = chosen.map_or(value, |(n, all)| all[n].1.as_str());
        let value = value.to_owned();
        let mut marked = None;
        let rows = if let Some((n, all)) = list {
            let room = (((height - 4.) / (size * 1.15)) as usize).max(1);
            let first = doc.of(&d, "TI").int().map_or(0, |t| t.max(0) as usize).min(n).max((n + 1).saturating_sub(room));
            marked = Some(n - first);
            all.iter().skip(first).take(room).map(|o| o.1.clone()).collect()
        } else if many {
            wrap(engine, &usual(), &value, size, width - 6.)
        } else {
            vec![value.replace('\n', " ")]
        };
        if doc.of(&form, "DA").is_null() && da.is_null() || default_look(&da.string()).0 == 0. {
            // As large as fits.
            let widest = rows.iter().map(|l| measure(engine, &usual(), l)).fold(0., f32::max);
            size = size.min((width - 6.) / widest.max(0.01)).max(3.);
        }
        let step = size * 1.15;
        let q = inherited(doc, &d, "Q").int().unwrap_or(0);
        let cells = inherited(doc, &d, "MaxLen").int().filter(|n| chosen.is_none() && !many && flags & 1 << 24 != 0 && (1..200).contains(n));
        // There is no line at all where a longer text was cleared.
        let singles: Vec<String> = rows.first().map(|r| r.chars().map(String::from).collect()).unwrap_or_default();
        let shown: Vec<(f32, &str)> = match cells {
            // One letter in each box.
            Some(_) => vec![],
            None => rows.iter().map(|l| {
                let free = width - 6. - measure(engine, &usual(), l) * size;
                (3. + if q == 1 { free / 2. } else if q == 2 { free } else { 0. }, l.as_str())
            }).collect(),
        };
        let top = if many { height - 3. } else { (height + size) / 2. - size * 0.02 };
        let (mut shows, mut fonts) = lines(doc, engine, &usual(), &shown, top, size, step)?;
        if let Some(n) = cells {
            let cell = width / n as f32;
            shows.clear();
            for (i, c) in singles.iter().enumerate() {
                let x = (i as f32 + 0.5) * cell - measure(engine, &usual(), c) * size / 2.;
                let (s, f) = lines(doc, engine, &usual(), &[(x, c)], top, size, step)?;
                shows.push_str(&s);
                f.iter().for_each(|(k, v)| fonts.set(k, v.clone()));
            }
        }
        let mut content = String::new();
        let nums = |key: &str| doc.of(&how, key).array().iter().filter_map(|n| doc.get(n).num()).collect::<Vec<_>>();
        let colored = |c: &[f32], fill: bool| {
            let op = match (c.len(), fill) { (1, true) => "g", (3, true) => "rg", (4, true) => "k", (1, _) => "G", (3, _) => "RG", (4, _) => "K", _ => return None };
            Some(format!("{} {op} ", c.iter().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(" ")))
        };
        if let Some(c) = colored(&nums("BG"), true) {
            writeln!(content, "{c}0 0 {width:.2} {height:.2} re f").unwrap();
        }
        if let Some(c) = colored(&nums("BC"), false) {
            let line = doc.of(&doc.of(&d, "BS").dict(), "W").num().unwrap_or(1.);
            writeln!(content, "{c}{line:.2} w {:.2} {:.2} {:.2} {:.2} re S", line / 2., line / 2., width - line, height - line).unwrap();
        }
        if let Some(n) = marked {
            writeln!(content, "0.6 0.757 0.855 rg 1 {:.2} {:.2} {step:.2} re f", top - (n + 1) as f32 * step, width - 2.).unwrap();
        }
        writeln!(content, "/Tx BMC q 1 1 {:.2} {:.2} re W n {} rg\n{shows}Q EMC", width - 2., height - 2., ink(color)).unwrap();
        let (s, c) = turn.to_radians().sin_cos();
        let look = Dict::new([
            ("Type", Obj::name("XObject")),
            ("Subtype", Obj::name("Form")),
            ("BBox", Obj::nums([0., 0., width, height])),
            ("Matrix", Obj::nums([c, s, -s, c, 0., 0.])),
            ("Resources", Dict::new([("Font", fonts.into())]).into()),
        ]);
        let look = doc.add(Obj::stream(look, content.as_bytes())?);
        d.set("AP", Dict::new([("N", look)]).into());
        doc.set(w, d.into());
    }
    Ok(())
}

// ----- Pages ------------------------------------------------------------------

pub fn turn(doc: &mut Doc, page: &Page, by: i32) {
    let d = doc.object(page.id).dict().with("Rotate", (page.turn + by).rem_euclid(360).into());
    doc.set(page.id, d.into());
}

// ----- Text that is there ------------------------------------------------------------------

/// A line of a page's own text.
#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    /// On the page as the file has it.
    pub area: Area,
    pub size: f32,
    /// What it consists of. A gap that reads as a space has no letter.
    parts: Vec<(String, Option<Letter>)>,
}
/// The line at a place. An error if its text is in a part of the page that
/// can be shown in several places.
pub fn line_at(page: &Page, letters: &[Letter], at: (f32, f32)) -> Option<Result<Line>> {
    let p = to_page(page, at);
    let hit = letters.iter().rev().find(|l| within(l.area, p) && !l.text.trim().is_empty())?;
    if hit.from.is_none() {
        return Some(Err("This text can't be changed: it is part of a picture or a repeated part of the page. You can put new text on the page instead.".into()));
    }
    // Along the line, and away from it.
    let place = |l: &Letter| {
        let (dx, dy) = (l.at.0 - hit.at.0, l.at.1 - hit.at.1);
        (dx * hit.along.0 + dy * hit.along.1, dy * hit.along.0 - dx * hit.along.1)
    };
    let length = |l: &Letter| (l.area[2] - l.area[0]) * hit.along.0.abs() + (l.area[3] - l.area[1]) * hit.along.1.abs() * (hit.along.0.abs() < 0.5) as i32 as f32;
    let mut row: Vec<(f32, f32, &Letter)> = letters.iter()
        .filter(|l| l.from.is_some() && !l.text.is_empty() && place(l).1.abs() < hit.size * 0.25 && (l.along.0 * hit.along.0 + l.along.1 * hit.along.1) > 0.99)
        .map(|l| (place(l).0, length(l), l)).collect();
    row.sort_by(|a, b| a.0.total_cmp(&b.0));
    let at = row.iter().position(|r| std::ptr::eq(r.2, hit))?;
    // A wide gap is between columns.
    let joined = |a: &(f32, f32, &Letter), b: &(f32, f32, &Letter)| b.0 - (a.0 + a.1) < hit.size * 1.6;
    let from = (1..=at).rev().find(|i| !joined(&row[i - 1], &row[*i])).unwrap_or(0);
    let to = (at + 1..row.len()).find(|i| !joined(&row[i - 1], &row[*i])).unwrap_or(row.len());
    let row = &row[from..to];
    let mut parts: Vec<(String, Option<Letter>)> = vec![];
    for (i, r) in row.iter().enumerate() {
        if i > 0 && r.0 - (row[i - 1].0 + row[i - 1].1) > hit.size * 0.18 && !row[i - 1].2.text.ends_with(' ') && !r.2.text.starts_with(' ') {
            parts.push((" ".into(), None));
        }
        parts.push((r.2.text.clone(), Some(r.2.clone())));
    }
    let area = around(&row.iter().flat_map(|r| [(r.2.area[0], r.2.area[1]), (r.2.area[2], r.2.area[3])]).collect::<Vec<_>>());
    Some(Ok(Line { text: parts.iter().map(|p| p.0.as_str()).collect(), area, size: hit.size, parts }))
}

/// How text is set where a page is drawn.
#[derive(Clone)]
struct Setting {
    font: Option<Arc<Font>>,
    name: String,
    size: f32,
    gap: f32,
    word_gap: f32,
    wide: f32,
}
/// Changes a line. Only what differs is written anew. True if some of it is
/// in another font, because its own doesn't have the letters.
pub fn change_line(doc: &mut Doc, engine: &mut Engine, page: &Page, line: &Line, new: &str) -> Result<bool> {
    let new: String = new.chars().filter(|c| !c.is_control()).collect();
    if new == line.text {
        return Ok(false);
    }
    // What stays at the start, and what is the same again at the end.
    let parts = &line.parts;
    let mut keep = 0;
    let mut start = 0;
    while keep < parts.len() && new[start..].starts_with(&parts[keep].0) {
        start += parts[keep].0.len();
        keep += 1;
    }
    let mut rest = parts.len();
    let mut end = new.len();
    while rest > keep && end - start >= parts[rest - 1].0.len() && new[start..end].ends_with(&parts[rest - 1].0) {
        rest -= 1;
        end -= parts[rest].0.len();
    }
    let gone: Vec<(usize, usize)> = parts[keep..].iter().filter_map(|p| p.1.as_ref()?.from).collect();
    // The new letters look like the one before them, or after.
    let model = parts[..keep].iter().rev().chain(&parts[keep..]).find_map(|p| p.1.as_ref()).ok_or("This text can't be changed.")?;
    let font_of = |p: &(String, Option<Letter>)| p.1.as_ref().map_or(model.font.clone(), |l| l.font.clone());
    let mut runs: Vec<(Arc<str>, String)> = vec![(model.font.clone(), new[start..end].to_owned())];
    for p in &parts[rest..] {
        let font = font_of(p);
        match runs.last_mut() {
            Some(r) if r.0 == font => r.1.push_str(&p.0),
            _ => runs.push((font, p.0.clone())),
        }
    }
    // Where it goes: at the first letter that is gone, or else after the last.
    let (place, after) = match parts[keep..].iter().find_map(|p| p.1.as_ref()?.from) {
        Some(at) => (at, false),
        None => (parts[..keep].iter().rev().find_map(|p| p.1.as_ref()?.from).ok_or("This text can't be changed.")?, true),
    };

    let data = draw::whole_content(doc, page).ok_or("A part of this page can't be read, so its text can't be changed: that part would be lost. You can put new text on the page instead.")?;
    let read = read_aloud(&data, |step| place.0 == step || gone.iter().any(|g| g.0 == step));
    let mut out: Vec<u8> = vec![];
    let mut glyphs = Glyphs::default();
    // What the page's resources say that its parts read as.
    let mut said: Vec<String> = vec![];
    let mut other = false;
    let mut l = Lexer::content(&data);
    let (mut step, mut copied, mut from) = (0, 0, 0);
    let mut args: Vec<Obj> = vec![];
    let mut s = Setting { font: None, name: String::new(), size: 1., gap: 0., word_gap: 0., wide: 1. };
    let mut stack = vec![];
    while let Some(t) = l.next() {
        let op = match t {
            Token::Obj(o) => {
                args.push(o);
                continue;
            }
            Token::Word(w) => w,
        };
        // Counted as the page is drawn.
        step += 1;
        let n = |i: usize| args.get(i).and_then(Obj::num).unwrap_or(0.);
        match op.as_str() {
            "q" => stack.push(s.clone()),
            "Q" => s = stack.pop().unwrap_or(s),
            "Tc" => s.gap = n(0),
            "Tw" => s.word_gap = n(0),
            "Tz" => s.wide = n(0) / 100.,
            "Tf" => {
                s.name = args.first().map_or("", Obj::as_name).into();
                s.font = engine.font(doc, &page.resources, &s.name);
                s.size = n(1);
            }
            "BI" => drop(draw::inline(&mut l)),
            "\"" => (s.word_gap, s.gap) = (n(0), n(1)),
            _ => {}
        }
        if let (true, Some(Obj::Name(name))) = (read.contains(&step), args.get(1)) {
            said.push(name.to_string());
        }
        if let (true, Some(Obj::Dict(d))) = (read.contains(&step), args.get(1)) {
            out.extend_from_slice(&data[copied..from]);
            copied = l.at;
            let d = unsaid(d);
            out.push(b' ');
            for o in [args[0].clone(), d.into()] {
                write(&mut out, &o, &mut |b| b.to_vec());
            }
            out.extend_from_slice(b" BDC ");
        }
        let mine = gone.iter().any(|g| g.0 == step) || place.0 == step;
        if let (true, "Tj" | "TJ" | "'" | "\"", Some(font)) = (mine, op.as_str(), s.font.clone()) {
            out.extend_from_slice(&data[copied..from]);
            copied = l.at;
            match op.as_str() {
                "'" => out.extend_from_slice(b" T* "),
                "\"" => out.extend_from_slice(format!(" {} Tw {} Tc T* ", s.word_gap, s.gap).as_bytes()),
                _ => {}
            }
            let list = match args.last() {
                Some(Obj::Array(a)) => a.to_vec(),
                Some(o) => vec![o.clone()],
                None => vec![],
            };
            // Thousandths of the font size, as a line of text has them.
            let unit = (s.size * s.wide / 1000.).abs().max(1e-6) * (s.size * s.wide).signum();
            let mut shows = String::from(" [");
            let mut index = 0;
            let mut moved = 0f32;
            for part in list {
                let Obj::Str(text) = part else {
                    moved -= part.num().unwrap_or(0.);
                    continue;
                };
                let mut at = 0;
                for c in font.chars(&text) {
                    let width = draw::step_of(s.size, s.gap, s.word_gap, s.wide, draw::advance(&font, &c, &mut engine.outlines), &c) / unit;
                    let is_place = place == (step, index);
                    if is_place && !after {
                        write!(shows, " {:.1}] TJ ", -moved).unwrap();
                        let long = write_runs(doc, engine, page, &s, &runs, &mut glyphs, &mut shows, &mut other)?;
                        moved = -long / unit;
                        shows.push('[');
                    }
                    if gone.contains(&(step, index)) {
                        moved += width;
                    } else {
                        if moved.abs() > 0.05 {
                            write!(shows, " {:.1} ", -moved).unwrap();
                        }
                        moved = 0.;
                        shows.push('<');
                        text[at..at + c.len].iter().for_each(|b| write!(shows, "{b:02X}").unwrap());
                        shows.push('>');
                    }
                    if is_place && after {
                        shows.push_str("] TJ ");
                        let long = write_runs(doc, engine, page, &s, &runs, &mut glyphs, &mut shows, &mut other)?;
                        moved = -long / unit;
                        shows.push('[');
                    }
                    at += c.len;
                    index += 1;
                }
            }
            write!(shows, " {:.1}] TJ ", -moved).unwrap();
            out.extend_from_slice(shows.as_bytes());
        }
        args.clear();
        from = l.at;
    }
    out.extend_from_slice(&data[copied..]);
    let body = doc.add(Obj::stream(Dict::default(), &out)?);
    let mut d = doc.object(page.id).dict().with("Contents", body);
    let fonts = add_fonts(doc, &glyphs)?;
    let mut resources = page.resources.clone();
    if !fonts.is_empty() {
        let mut list = doc.of(&resources, "Font").dict();
        for (i, font) in fonts.into_iter().enumerate() {
            list.set(&font_name(page, i), font);
        }
        resources.set("Font", list.into());
    }
    if !said.is_empty() {
        let mut list = doc.of(&resources, "Properties").dict();
        for name in said {
            let about = doc.of(&list, &name).dict();
            let new = unsaid(&about);
            if new != about {
                list.set(&name, new.into());
            }
        }
        resources.set("Properties", list.into());
    }
    if resources != page.resources {
        d.set("Resources", resources.into());
    }
    doc.set(page.id, d.into());
    Ok(other)
}
/// What is said about a part of a page, without what it reads as.
fn unsaid(d: &Dict) -> Dict {
    d.clone().with("ActualText", Obj::Null).with("Alt", Obj::Null).with("E", Obj::Null)
}
/// The operations that say what a part of the page reads as, where that part
/// has one that is `touched`: they would still have the old text.
fn read_aloud(data: &[u8], touched: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut l = Lexer::content(data);
    let (mut step, mut open, mut out) = (0, vec![], vec![]);
    while let Some(t) = l.next() {
        let Token::Word(op) = t else { continue };
        step += 1;
        match op.as_str() {
            "BI" => drop(draw::inline(&mut l)),
            "BDC" | "BMC" => open.push((step, false)),
            "EMC" => out.extend(open.pop().filter(|o| o.1).map(|o| o.0)),
            _ if touched(step) => open.iter_mut().for_each(|o| o.1 = true),
            _ => {}
        }
    }
    out.extend(open.iter().filter(|o| o.1).map(|o| o.0));
    out
}
/// A name for a new font that the page doesn't have.
fn font_name(page: &Page, i: usize) -> String {
    let fonts = page.resources.get("Font").dict();
    let used = (0..).find(|n| !fonts.has(&format!("Wpp{n}a0"))).unwrap_or(0);
    // Where the list is an object of its own, its size tells it apart.
    format!("Wpp{used}a{i}")
}
/// Writes text in the page's own fonts as far as they have its letters, and
/// returns how long it is.
#[allow(clippy::too_many_arguments)]
fn write_runs(doc: &Doc, engine: &mut Engine, page: &Page, s: &Setting, runs: &[(Arc<str>, String)], glyphs: &mut Glyphs, out: &mut String, other: &mut bool) -> Result<f32> {
    let list = doc.of(&page.resources, "Font").dict();
    let mut long = 0.;
    out.push_str("0 Tc 0 Tw ");
    for (name, text) in runs {
        let font = engine.font(doc, &page.resources, name);
        let face = font.as_ref().map_or_else(usual, |f| f.face(doc, &doc.of(&list, name).dict()));
        for c in clusters(text) {
            let known = font.as_ref().and_then(|f| f.code_for(c, &mut engine.outlines).map(|code| (f, code)));
            if let Some((font, (code, len))) = known {
                let hex: String = code.to_be_bytes()[4 - len..].iter().map(|b| format!("{b:02X}")).collect();
                write!(out, "/{name} {} Tf <{hex}> Tj ", s.size).unwrap();
                let c = font.chars(&code.to_be_bytes()[4 - len..]).first().map_or(0., |c| draw::advance(font, c, &mut engine.outlines));
                long += c * s.size * s.wide;
            } else if c == " " {
                // Many files have no letter for it, just a gap.
                write!(out, "[-278] TJ ").unwrap();
                long += 0.278 * s.size * s.wide;
            } else {
                let shape = engine.outlines.get(&face, c);
                let (font, code) = glyphs.code(&face, c, &shape);
                write!(out, "/{} {} Tf <{code:02X}> Tj ", font_name(page, font), s.size).unwrap();
                long += shape.advance * s.size * s.wide;
                *other = true;
            }
        }
    }
    write!(out, "/{} {} Tf {} Tc {} Tw ", s.name, s.size, s.gap, s.word_gap).unwrap();
    Ok(long)
}
