//! The fonts that PDF files have in them, as read by `read-fonts`: TrueType,
//! OpenType, and bare CFF. Only what drawing their letters takes: shapes,
//! widths, which glyph a code has, and names.
use read_fonts::{
    ps::{cff::CffFontRef, charstring::CommandSink, PredefinedEncoding},
    tables::{cmap::CmapSubtable, glyf::{Anchor, CompositeGlyphFlags, Glyf, Glyph}, loca::Loca},
    types::{Fixed, GlyphId},
    FontRef, TableProvider,
};

/// Takes a shape.
pub trait Draw {
    fn move_to(&mut self, x: f32, y: f32);
    fn line_to(&mut self, x: f32, y: f32);
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32);
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32);
    fn close(&mut self);
}
fn short(g: GlyphId) -> Option<u16> {
    u16::try_from(g.to_u32()).ok()
}

// ----- TrueType and OpenType ------------------------------------------------------------------

pub struct File<'a> {
    font: FontRef<'a>,
    /// What its numbers are parts of.
    pub units: f32,
}
/// A list of codes with their glyphs.
pub struct Map<'a> {
    pub platform: u16,
    pub encoding: u16,
    list: CmapSubtable<'a>,
}
impl Map<'_> {
    /// The glyph for a code, other than the one for what is missing.
    pub fn get(&self, code: u32) -> Option<u16> {
        self.list.map_codepoint(code).and_then(short).filter(|g| *g != 0)
    }
}
impl<'a> File<'a> {
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        let font = FontRef::from_index(data, 0).ok()?;
        // Without these it can't be used.
        font.hhea().and(font.maxp()).ok()?;
        let units = font.head().ok()?.units_per_em();
        (16..=16384).contains(&units).then_some(Self { font, units: units as f32 })
    }
    pub fn advance(&self, glyph: u16) -> Option<f32> {
        self.font.hmtx().ok()?.advance(glyph.into()).map(f32::from)
    }
    pub fn maps(&self) -> Vec<Map<'a>> {
        let Ok(all) = self.font.cmap() else { return vec![] };
        let map = |r: &read_fonts::tables::cmap::EncodingRecord| Some(Map { platform: r.platform_id() as u16, encoding: r.encoding_id(), list: r.subtable(all.offset_data()).ok()? });
        all.encoding_records().iter().filter_map(map).collect()
    }
    pub fn of_char(&self, c: char) -> Option<u16> {
        self.maps().iter().filter(|m| matches!((m.platform, m.encoding), (0, _) | (3, 1 | 10))).find_map(|m| m.get(c as u32))
    }
    pub fn named(&self, name: &str) -> Option<u16> {
        let post = self.font.post().ok().and_then(|p| p.glyph_names().find(|n| n.1 == name));
        post.and_then(|n| short(n.0)).or_else(|| self.cff()?.named(name))
    }
    fn cff(&self) -> Option<Cff<'a>> {
        Cff::parse(self.font.cff().ok()?.offset_data().as_bytes())
    }
    /// Draws a glyph. None if there is none, or only a part of it.
    pub fn outline(&self, glyph: u16, pen: &mut dyn Draw) -> Option<()> {
        let (Ok(places), Ok(shapes)) = (self.font.loca(None), self.font.glyf()) else { return self.cff()?.outline(glyph, pen) };
        let mut all = Parts { places, shapes, count: 0, points: vec![], contours: vec![] };
        let done = all.add(glyph.into(), 0);
        all.contours.iter().for_each(|c| contour(&all.points[c.clone()], pen));
        done
    }
}
/// A glyph that can consist of others, which can again.
struct Parts<'a> {
    places: Loca<'a>,
    shapes: Glyf<'a>,
    /// A font can be made so that there is no end to them.
    count: usize,
    points: Vec<(f32, f32, bool)>,
    contours: Vec<std::ops::Range<usize>>,
}
impl Parts<'_> {
    fn add(&mut self, glyph: GlyphId, depth: usize) -> Option<()> {
        self.count += 1;
        if depth > 30 || self.count > 2000 || self.points.len() > 200_000 {
            return None;
        }
        let first = self.points.len();
        match self.places.get_glyf(glyph, &self.shapes).ok()?? {
            Glyph::Simple(s) => {
                self.points.extend(s.points().map(|p| (p.x as f32, p.y as f32, p.on_curve)));
                let mut from = first;
                for end in s.end_pts_of_contours() {
                    let next = first + end.get() as usize + 1;
                    self.points.get(from..next)?;
                    self.contours.push(from..next);
                    from = next;
                }
            }
            Glyph::Composite(all) => {
                for c in all.components() {
                    let from = self.points.len();
                    // The others are drawn also if one can't be.
                    self.add(c.glyph, depth + 1);
                    // How it is stretched and turned, and then where it goes.
                    let [a, b, d, e] = [c.transform.xx, c.transform.yx, c.transform.xy, c.transform.yy].map(|n| n.to_f32());
                    for p in &mut self.points[from..] {
                        (p.0, p.1) = (a * p.0 + d * p.1, b * p.0 + e * p.1);
                    }
                    let (x, y) = match c.anchor {
                        Anchor::Offset { x, y } if c.flags.contains(CompositeGlyphFlags::SCALED_COMPONENT_OFFSET) => (x as f32 * (a * a + d * d).sqrt(), y as f32 * (e * e + b * b).sqrt()),
                        Anchor::Offset { x, y } => (x as f32, y as f32),
                        // One of its points goes on one of those before it.
                        Anchor::Point { base, component } => {
                            let on = self.points[..from].get(first + base as usize);
                            on.zip(self.points.get(from + component as usize)).map_or((0., 0.), |(on, p)| (on.0 - p.0, on.1 - p.1))
                        }
                    };
                    for p in &mut self.points[from..] {
                        (p.0, p.1) = (p.0 + x, p.1 + y);
                    }
                }
            }
        }
        Some(())
    }
}
/// Draws the points of a TrueType shape. Between two that aren't on the line
/// there is one that is.
fn contour(points: &[(f32, f32, bool)], pen: &mut dyn Draw) {
    let middle = |a: (f32, f32, bool), b: (f32, f32, bool)| (a.0 + 0.5 * (b.0 - a.0), a.1 + 0.5 * (b.1 - a.1), true);
    let (Some(&first), Some(&second)) = (points.first(), points.get(1)) else { return };
    // Where it starts, and the points after that, around to it again.
    let (start, rest) = if first.2 { (first, &points[1..]) } else if second.2 { (second, &points[2..]) } else { (middle(first, second), &points[1..]) };
    pen.move_to(start.0, start.1);
    let mut off: Option<(f32, f32, bool)> = None;
    let mut to = |p: (f32, f32, bool), pen: &mut dyn Draw| {
        let mut curve = |o: (f32, f32, bool), p: (f32, f32, bool)| pen.quad_to(o.0, o.1, p.0, p.1);
        match (off, p.2) {
            (Some(o), true) => {
                curve(o, p);
                off = None;
            }
            (Some(o), false) => {
                curve(o, middle(o, p));
                off = Some(p);
            }
            (None, true) => pen.line_to(p.0, p.1),
            (None, false) => off = Some(p),
        }
    };
    rest.iter().for_each(|p| to(*p, pen));
    if !first.2 {
        to(first, pen);
    }
    to(start, pen);
    pen.close();
}

// ----- CFF ------------------------------------------------------------------

pub struct Cff<'a> {
    font: CffFontRef<'a>,
    pub scale: f32,
}
struct Sink<'p>(&'p mut dyn Draw);
impl CommandSink for Sink<'_> {
    fn move_to(&mut self, x: Fixed, y: Fixed) {
        self.0.move_to(x.to_f32(), y.to_f32());
    }
    fn line_to(&mut self, x: Fixed, y: Fixed) {
        self.0.line_to(x.to_f32(), y.to_f32());
    }
    fn curve_to(&mut self, a: Fixed, b: Fixed, c: Fixed, d: Fixed, x: Fixed, y: Fixed) {
        self.0.curve_to(a.to_f32(), b.to_f32(), c.to_f32(), d.to_f32(), x.to_f32(), y.to_f32());
    }
    fn close(&mut self) {
        self.0.close();
    }
}
impl<'a> Cff<'a> {
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        let font = CffFontRef::new_cff(data, 0, None).ok().filter(|f| f.num_glyphs() > 0 && f.upem() > 0)?;
        Some(Self { scale: 1. / font.upem() as f32, font })
    }
    /// Each glyph with its CID, in a font that has those.
    pub fn cids(&self) -> Vec<(u32, u16)> {
        let Some(all) = self.font.charset().filter(|_| self.font.is_cid()) else { return vec![] };
        all.iter().filter_map(|(g, cid)| Some((cid.to_u16() as u32, short(g)?))).collect()
    }
    pub fn name_of(&self, glyph: u16) -> Option<&'a str> {
        let name = self.font.charset().filter(|_| !self.font.is_cid())?.string_id(glyph.into())?;
        std::str::from_utf8(self.font.string(name)?).ok()
    }
    pub fn named(&self, name: &str) -> Option<u16> {
        let all = self.font.charset().filter(|_| !self.font.is_cid())?;
        let found = all.iter().find(|n| self.font.string(n.1) == Some(name.as_bytes()));
        found.and_then(|n| short(n.0))
    }
    /// The glyph for a code of one byte: as the font says, or else the usual.
    pub fn of_code(&self, code: u8) -> Option<u16> {
        let own = self.font.encoding().and_then(|e| e.map(code)).and_then(short);
        own.or_else(|| self.named(PredefinedEncoding::Standard.name(code))).filter(|g| *g != 0)
    }
    pub fn outline(&self, glyph: u16, pen: &mut dyn Draw) -> Option<()> {
        let part = self.font.subfont(self.font.subfont_index(glyph.into())?, &[]).ok()?;
        self.font.evaluate_charstring(&part, glyph.into(), &[], &mut Sink(pen)).ok().map(|_| ())
    }
}
