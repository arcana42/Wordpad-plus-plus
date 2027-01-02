//! Draws the pages of a PDF, and tells where which text is on them.
use super::{color::{Function, Rgb, Space}, font::{self, Char, Font}, image, object::{Dict, Doc, Lexer, Obj, Page, Stream, Token}};
use crate::{files::Result, outline::Outlines};
use std::{borrow::Cow, collections::HashMap, sync::Arc, time::{Duration, Instant}};
use tiny_skia::{BlendMode, Color, FillRule, FilterQuality, LineCap, LineJoin, Mask, MaskType, Paint, Path, PathBuilder, PathSegment, Pattern, Pixmap, PixmapPaint, Point, Rect, Shader, SpreadMode, Stroke, StrokeDash, Transform};

/// How long a line is. `f32::hypot` would need a newer C library on Linux than
/// the packages ask for (2.35).
pub fn length(x: f32, y: f32) -> f32 {
    (x as f64 * x as f64 + y as f64 * y as f64).sqrt() as f32
}

/// A letter on a page.
#[derive(Clone, Debug)]
pub struct Letter {
    pub text: String,
    /// Around it, on the page as the file has it: left, bottom, right, top.
    pub area: [f32; 4],
    /// Where it stands, and which way the line goes.
    pub at: (f32, f32),
    pub along: (f32, f32),
    pub size: f32,
    /// What its font is called on the page.
    pub font: Arc<str>,
    /// Which of the page's own operations draws it, and which of the letters
    /// of that it is. None for one in a part that is drawn by its name.
    pub from: Option<(usize, usize)>,
}

/// Keeps fonts between pages.
pub struct Engine {
    pub outlines: Outlines,
    /// By the number of its object, with what that was.
    fonts: HashMap<u32, (Dict, Arc<Font>)>,
    /// For paper, where some notes and buttons don't belong, and others do
    /// that a screen hides.
    pub paper: bool,
}

/// The longest a page may take.
const TIME: Duration = Duration::from_secs(12);
const DEEP: usize = 14;

impl Engine {
    pub fn new() -> Result<Self> {
        Ok(Self { outlines: Outlines::new()?, fonts: HashMap::new(), paper: false })
    }
    pub fn font(&mut self, doc: &Doc, resources: &Dict, name: &str) -> Option<Arc<Font>> {
        let list = doc.of(resources, "Font").dict();
        let o = list.get(name).clone();
        let d = doc.get(&o).dict();
        d.iter().next()?;
        let Obj::Ref(n, _) = o else { return Some(Arc::new(Font::read(doc, &d))) };
        if let Some((was, font)) = self.fonts.get(&n) {
            if *was == d {
                return Some(font.clone());
            }
        }
        let font = Arc::new(Font::read(doc, &d));
        self.fonts.insert(n, (d, font.clone()));
        Some(font)
    }
    /// The page at this many pixels for a point, with its text. For 0, just
    /// the text, which is much faster.
    pub fn page(&mut self, doc: &Doc, page: &Page, scale: f32) -> Result<(Pixmap, Vec<Letter>)> {
        let (w, h) = page.size();
        let dry = scale == 0.;
        let time = if self.paper { TIME * 5 } else { TIME };
        let size = |v: f32| ((v * scale).round() as u32).clamp(1, 12_000);
        let mut map = Pixmap::new(size(w), size(h)).ok_or("Insufficient memory for page rendering.")?;
        map.fill(Color::WHITE);
        let base = page.matrix(if dry { 1. } else { scale });
        let mut p = Painter {
            doc,
            engine: self,
            map,
            letters: vec![],
            until: Instant::now() + time,
            back: base.invert().unwrap_or_default(),
            hidden: hidden(doc),
            step: 0,
            dry,
            tiles: 0,
        };
        let content = content(doc, page);
        p.run(&content, &page.resources, State::new(base), 0);
        for a in doc.of(&page.dict, "Annots").array().iter().take(5000) {
            p.annotation(&doc.get(a).dict(), base);
        }
        Ok((p.map, p.letters))
    }
}
/// What draws the page itself.
pub fn content(doc: &Doc, page: &Page) -> Vec<u8> {
    let part = |o: &Obj| if let Obj::Stream(s) = doc.get(o) { doc.data(&s).unwrap_or_default() } else { vec![] };
    match doc.of(&page.dict, "Contents") {
        Obj::Array(a) => a.iter().flat_map(|o| [part(o), vec![b'\n']].concat()).collect(),
        o => part(&o),
    }
}
/// The same, for one who writes it anew: None if any of it can't be read, as
/// that would be gone.
pub fn whole_content(doc: &Doc, page: &Page) -> Option<Vec<u8>> {
    let part = |o: &Obj| match doc.get(o) {
        Obj::Stream(s) => doc.whole(&s),
        Obj::Null => Some(vec![]),
        _ => None,
    };
    match doc.of(&page.dict, "Contents") {
        Obj::Array(a) => a.iter().map(|o| part(o).map(|p| [p, vec![b'\n']].concat())).collect::<Option<Vec<_>>>().map(|p| p.concat()),
        o => part(&o),
    }
}
/// The layers that aren't shown.
fn hidden(doc: &Doc) -> Vec<u32> {
    let how = doc.of(&doc.of(&doc.catalog().1, "OCProperties").dict(), "D").dict();
    doc.of(&how, "OFF").array().iter().filter_map(|o| if let Obj::Ref(n, _) = o { Some(*n) } else { None }).collect()
}
impl Page {
    /// From the page as the file has it to pixels from the top left.
    pub fn matrix(&self, s: f32) -> Transform {
        let [l, b, r, t] = self.area;
        match self.turn {
            90 => Transform::from_row(0., s, s, 0., -b * s, -l * s),
            180 => Transform::from_row(-s, 0., 0., s, r * s, -b * s),
            270 => Transform::from_row(0., -s, -s, 0., t * s, r * s),
            _ => Transform::from_row(s, 0., 0., -s, -l * s, t * s),
        }
    }
}

#[derive(Clone)]
enum Ink {
    Color(Rgb),
    /// With where its pattern begins.
    Tiles(Arc<Stream>, Rgb, Transform),
    Shade(Arc<Shade>),
}
#[derive(Clone)]
struct State {
    at: Transform,
    /// The same where what is drawn now began: patterns go by that.
    base: Transform,
    fill: Ink,
    stroke: Ink,
    fill_space: Arc<Space>,
    stroke_space: Arc<Space>,
    line: Stroke,
    fill_alpha: f32,
    stroke_alpha: f32,
    blend: BlendMode,
    clip: Option<Arc<Mask>>,
    /// Set by a picture of how much is seen where.
    soft: Option<Arc<Mask>>,
    font: Option<Arc<Font>>,
    font_name: Arc<str>,
    size: f32,
    /// Between letters and between words, and what a line's width is times.
    gap: f32,
    word_gap: f32,
    wide: f32,
    leading: f32,
    rise: f32,
    mode: i64,
    /// A letter that is drawn like a page has the color of the text.
    fixed: bool,
}
impl State {
    fn new(at: Transform) -> Self {
        let gray: Arc<Space> = Space::Gray.into();
        Self {
            at,
            base: at,
            fill: Ink::Color([0.; 3]),
            stroke: Ink::Color([0.; 3]),
            fill_space: gray.clone(),
            stroke_space: gray,
            line: Stroke { width: 1., miter_limit: 10., ..Default::default() },
            fill_alpha: 1.,
            stroke_alpha: 1.,
            blend: BlendMode::SourceOver,
            clip: None,
            soft: None,
            font: None,
            font_name: "".into(),
            size: 1.,
            gap: 0.,
            word_gap: 0.,
            wide: 1.,
            leading: 0.,
            rise: 0.,
            mode: 0,
            fixed: false,
        }
    }
    fn mask(&self) -> Option<Arc<Mask>> {
        match (&self.clip, &self.soft) {
            (Some(a), Some(b)) => Some(Arc::new(product(a, b))),
            (a, b) => a.clone().or_else(|| b.clone()),
        }
    }
}
fn product(a: &Mask, b: &Mask) -> Mask {
    let mut out = a.clone();
    out.data_mut().iter_mut().zip(b.data()).for_each(|(a, b)| *a = ((*a as u16 * *b as u16 + 127) / 255) as u8);
    out
}
/// How much one unit becomes.
fn scale_of(t: &Transform) -> f32 {
    (t.sx * t.sy - t.kx * t.ky).abs().sqrt()
}
fn fits(t: &Transform) -> bool {
    [t.sx, t.kx, t.ky, t.sy, t.tx, t.ty].iter().all(|v| v.is_finite() && v.abs() < 1e7)
}

/// A path that tiny-skia can draw. It goes wrong, or takes forever, where
/// something is very far outside of the picture, so that is brought nearer.
fn near<'a>(path: &'a Path, at: Transform) -> Option<(Cow<'a, Path>, Transform)> {
    const FAR: std::ops::RangeInclusive<f32> = -18_000. ..=30_000.;
    let b = path.bounds();
    let mut corners = [Point::from_xy(b.left(), b.top()), Point::from_xy(b.right(), b.top()), Point::from_xy(b.left(), b.bottom()), Point::from_xy(b.right(), b.bottom())];
    at.map_points(&mut corners);
    if corners.iter().all(|p| FAR.contains(&p.x) && FAR.contains(&p.y)) {
        return Some((Cow::Borrowed(path), at));
    }
    let to = |mut p: Point| {
        at.map_point(&mut p);
        let fix = |v: f32| if v.is_nan() { 0. } else { v.clamp(*FAR.start(), *FAR.end()) };
        Point::from_xy(fix(p.x), fix(p.y))
    };
    let mut out = PathBuilder::new();
    for s in path.segments() {
        match s {
            PathSegment::MoveTo(p) => {
                let p = to(p);
                out.move_to(p.x, p.y);
            }
            PathSegment::LineTo(p) => {
                let p = to(p);
                out.line_to(p.x, p.y);
            }
            PathSegment::QuadTo(a, p) => {
                let (a, p) = (to(a), to(p));
                out.quad_to(a.x, a.y, p.x, p.y);
            }
            PathSegment::CubicTo(a, b, p) => {
                let (a, b, p) = (to(a), to(b), to(p));
                out.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y);
            }
            PathSegment::Close => out.close(),
        }
    }
    Some((Cow::Owned(out.finish()?), Transform::identity()))
}

struct Shade {
    kind: i64,
    coords: Vec<f32>,
    domain: Vec<f32>,
    extend: (bool, bool),
    /// From its own space to pixels, the other way round.
    back: Transform,
    /// Its colors along the way, or a function of the place.
    colors: Vec<Rgb>,
    space: Arc<Space>,
    of_place: Vec<Function>,
    ground: Option<Rgb>,
}
impl Shade {
    fn at(&self, x: f32, y: f32) -> Option<Rgb> {
        let mut p = Point::from_xy(x, y);
        self.back.map_point(&mut p);
        let c = &self.coords;
        let t = match self.kind {
            1 => {
                let d = &self.domain;
                let inside = p.x >= d[0] && p.x <= d[1] && p.y >= d[2] && p.y <= d[3];
                return if inside { Some(self.space.rgb(&Function::all(&self.of_place, &[p.x, p.y]))) } else { self.ground };
            }
            2 => {
                let (dx, dy) = (c[2] - c[0], c[3] - c[1]);
                let len = dx * dx + dy * dy;
                if len == 0. { return self.ground }
                ((p.x - c[0]) * dx + (p.y - c[1]) * dy) / len
            }
            _ => {
                // The larger circle of those through this place.
                let (dx, dy, dr) = (c[3] - c[0], c[4] - c[1], c[5] - c[2]);
                let (px, py) = (p.x - c[0], p.y - c[1]);
                let a = dx * dx + dy * dy - dr * dr;
                let b = px * dx + py * dy + c[2] * dr;
                let q = px * px + py * py - c[2] * c[2];
                let fine = |t: &f32| t.is_finite() && c[2] + t * dr >= 0. && (*t >= 0. || self.extend.0) && (*t <= 1. || self.extend.1);
                let found = if a.abs() < 1e-6 {
                    [q / (2. * b), f32::NAN]
                } else {
                    let root = b * b - a * q;
                    if root < 0. { return self.ground }
                    let (m, n) = ((b + root.sqrt()) / a, (b - root.sqrt()) / a);
                    [m.max(n), m.min(n)]
                };
                match found.into_iter().find(fine) {
                    Some(t) => t,
                    None => return self.ground,
                }
            }
        };
        if t < 0. && !self.extend.0 || t > 1. && !self.extend.1 {
            return self.ground;
        }
        self.colors.get((t.clamp(0., 1.) * (self.colors.len() - 1) as f32 + 0.5) as usize).copied()
    }
}

struct Painter<'a> {
    doc: &'a Doc,
    engine: &'a mut Engine,
    map: Pixmap,
    letters: Vec<Letter>,
    until: Instant,
    /// From pixels to the page.
    back: Transform,
    hidden: Vec<u32>,
    /// Counts the page's own operations, as `edit` does.
    step: usize,
    /// Only the text counts: nothing is drawn.
    dry: bool,
    /// Patterns that are being drawn: one can be filled with others, and in a
    /// damaged file with itself.
    tiles: usize,
}

impl Painter<'_> {
    fn late(&self) -> bool {
        Instant::now() > self.until
    }
    fn paint_path(&mut self, path: &Path, ink: &Ink, rule: FillRule, at: Transform, s: &State, alpha: f32) {
        if !fits(&at) || self.dry {
            return;
        }
        let Some((path, at)) = near(path, at) else { return };
        let path = &*path;
        let mask = s.mask();
        match ink {
            Ink::Color(c) => {
                let mut paint = Paint { anti_alias: true, blend_mode: s.blend, ..Default::default() };
                paint.shader = Shader::SolidColor(Color::from_rgba(c[0], c[1], c[2], alpha.clamp(0., 1.)).unwrap_or(Color::BLACK));
                // One that is thinner than a pixel would be gone.
                let b = path.bounds();
                let thin = (b.width() * length(at.sx, at.ky)).min(b.height() * length(at.sy, at.kx)) < 1.;
                paint.anti_alias = !(thin && at.is_scale_translate() && path.len() <= 6);
                self.map.fill_path(path, &paint, rule, at, mask.as_deref());
            }
            _ => {
                let Some(mut inside) = Mask::new(self.map.width(), self.map.height()) else { return };
                inside.fill_path(path, rule, true, at);
                if let Some(m) = mask {
                    inside = product(&inside, &m);
                }
                self.paint_inside(&inside, ink, s, alpha);
            }
        }
    }
    /// Fills with a pattern.
    fn paint_inside(&mut self, inside: &Mask, ink: &Ink, s: &State, alpha: f32) {
        let paint = PixmapPaint { opacity: alpha.clamp(0., 1.), blend_mode: s.blend, quality: FilterQuality::Nearest };
        match ink {
            Ink::Shade(shade) => {
                let Some(mut layer) = Pixmap::new(self.map.width(), self.map.height()) else { return };
                let w = layer.width() as usize;
                for (y, row) in layer.data_mut().chunks_exact_mut(w * 4).enumerate() {
                    for (x, px) in row.chunks_exact_mut(4).enumerate() {
                        if inside.data()[y * w + x] == 0 {
                            continue;
                        }
                        if let Some(c) = shade.at(x as f32 + 0.5, y as f32 + 0.5) {
                            px.copy_from_slice(&[(c[0] * 255. + 0.5) as u8, (c[1] * 255. + 0.5) as u8, (c[2] * 255. + 0.5) as u8, 255]);
                        }
                    }
                }
                self.map.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), Some(inside));
            }
            Ink::Tiles(tile, color, base) => {
                let d = &tile.dict;
                let at = font::matrix(self.doc, d.get("Matrix")).unwrap_or_default().post_concat(*base);
                let Some(b) = self.doc.rect(d.get("BBox")) else { return };
                let step = |key: &str, usual: f32| self.doc.of(d, key).num().map(f32::abs).filter(|v| *v > 0.01).unwrap_or(usual);
                let (sx, sy) = (step("XStep", b[2] - b[0]), step("YStep", b[3] - b[1]));
                let (kx, ky) = (length(at.sx, at.ky), length(at.kx, at.sy));
                let (w, h) = ((sx * kx).ceil().clamp(1., 3000.), (sy * ky).ceil().clamp(1., 3000.));
                let Some(cell) = Pixmap::new(w as u32, h as u32) else { return };
                if !fits(&at) || self.late() || self.tiles == 3 {
                    return;
                }
                let (cx, cy) = (w / sx, h / sy);
                let mut inner = State::new(Transform::from_row(cx, 0., 0., cy, -b[0] * cx, -b[1] * cy));
                if self.doc.of(d, "PaintType").int() == Some(2) {
                    (inner.fill, inner.stroke, inner.fixed) = (Ink::Color(*color), Ink::Color(*color), true);
                }
                let resources = self.doc.of(d, "Resources").dict();
                let data = self.doc.data(tile).unwrap_or_default();
                let whole = std::mem::replace(&mut self.map, cell);
                let kept = self.letters.len();
                self.tiles += 1;
                self.run(&data, &resources, inner, DEEP - 3);
                self.tiles -= 1;
                self.letters.truncate(kept);
                let cell = std::mem::replace(&mut self.map, whole);
                let place = Transform::from_row(1. / cx, 0., 0., 1. / cy, b[0], b[1]).post_concat(at);
                let fill = Paint { shader: Pattern::new(cell.as_ref(), SpreadMode::Repeat, FilterQuality::Bilinear, alpha.clamp(0., 1.), place), blend_mode: s.blend, anti_alias: false, ..Default::default() };
                if let Some(all) = Rect::from_xywh(0., 0., self.map.width() as f32, self.map.height() as f32) {
                    self.map.fill_rect(all, &fill, Transform::identity(), Some(inside));
                }
            }
            Ink::Color(_) => {}
        }
    }
    fn stroke_path(&mut self, path: &Path, s: &State) {
        let scale = scale_of(&s.at);
        if !fits(&s.at) || scale <= 0. || self.dry {
            return;
        }
        let mut line = s.line.clone();
        // Never thinner than can be seen.
        line.width = line.width.clamp(0.8 / scale, 30_000. / scale);
        let Some((path, at)) = near(path, s.at) else { return };
        if at != s.at {
            line.width *= scale;
            line.dash = None;
        }
        let path = &*path;
        let scale = if at == s.at { scale } else { 1. };
        let plain = line.width * scale < 500.;
        if let (Ink::Color(c), true) = (&s.stroke, plain) {
            let mut paint = Paint { anti_alias: true, blend_mode: s.blend, ..Default::default() };
            paint.shader = Shader::SolidColor(Color::from_rgba(c[0], c[1], c[2], s.stroke_alpha.clamp(0., 1.)).unwrap_or(Color::BLACK));
            self.map.stroke_path(path, &paint, &line, at, s.mask().as_deref());
        } else if let Some(p) = path.stroke(&line, scale.max(1.)) {
            self.paint_path(&p, &s.stroke.clone(), FillRule::Winding, at, s, s.stroke_alpha);
        }
    }
    fn clip(&self, s: &mut State, path: &Path, rule: FillRule, at: Transform) {
        if self.dry {
            return;
        }
        let far = !fits(&at);
        let Some((path, at)) = near(path, at) else { return };
        let path = &*path;
        let mut m = match &s.clip {
            Some(m) => {
                let mut m = (**m).clone();
                m.intersect_path(path, rule, true, at);
                m
            }
            None => {
                let Some(mut m) = Mask::new(self.map.width(), self.map.height()) else { return };
                m.fill_path(path, rule, true, at);
                m
            }
        };
        if far {
            m.clear();
        }
        s.clip = Some(Arc::new(m));
    }
    fn picture(&mut self, pic: &Stream, resources: &Dict, s: &State) {
        if self.dry {
            return;
        }
        let doc = self.doc;
        let spaces = doc.of(resources, "ColorSpace").dict();
        let ink = if let Ink::Color(c) = s.fill { c } else { [0.5; 3] };
        let Some(mut map) = image::read(doc, pic, &|n| doc.of(&spaces, n), ink) else {
            // Shows that something is missing.
            if let Some(p) = Rect::from_xywh(0., 0., 1., 1.).map(PathBuilder::from_rect) {
                self.paint_path(&p, &Ink::Color([0.88; 3]), FillRule::Winding, s.at, s, s.fill_alpha);
            }
            return;
        };
        let shown = (length(s.at.sx, s.at.ky), length(s.at.kx, s.at.sy));
        let times = (map.width() as f32 / shown.0.max(1.)).min(map.height() as f32 / shown.1.max(1.));
        if times >= 2. {
            map = image::smaller(map, times as usize);
        }
        let at = Transform::from_row(1. / map.width() as f32, 0., 0., -1. / map.height() as f32, 0., 1.).post_concat(s.at);
        if fits(&at) {
            let quality = if times < 0.34 { FilterQuality::Nearest } else { FilterQuality::Bilinear };
            self.map.draw_pixmap(0, 0, map.as_ref(), &PixmapPaint { opacity: s.fill_alpha.clamp(0., 1.), blend_mode: s.blend, quality }, at, s.mask().as_deref());
        }
    }
    /// A part with a name, drawn like a page.
    fn form(&mut self, form: &Stream, resources: &Dict, s: &State, depth: usize) {
        if depth >= DEEP || self.late() {
            return;
        }
        let doc = self.doc;
        let d = &form.dict;
        let mut inner = s.clone();
        inner.at = font::matrix(doc, d.get("Matrix")).unwrap_or_default().post_concat(s.at);
        inner.base = inner.at;
        if let Some(p) = doc.rect(d.get("BBox")).and_then(|b| Rect::from_ltrb(b[0], b[1], b[2], b[3])).map(PathBuilder::from_rect) {
            let at = inner.at;
            self.clip(&mut inner, &p, FillRule::Winding, at);
        }
        let own = doc.of(d, "Resources");
        let resources = if own.is_null() { resources.clone() } else { own.dict() };
        let data = doc.data(form).unwrap_or_default();
        // What overlaps in a group is seen through only once.
        let group = d.has("Group") && (s.fill_alpha < 1. || s.blend != BlendMode::SourceOver || s.soft.is_some());
        let Some(layer) = group.then(|| Pixmap::new(self.map.width(), self.map.height())).flatten() else {
            return self.run(&data, &resources, inner, depth + 1);
        };
        (inner.fill_alpha, inner.stroke_alpha, inner.blend, inner.soft) = (1., 1., BlendMode::SourceOver, None);
        let below = std::mem::replace(&mut self.map, layer);
        self.run(&data, &resources, inner, depth + 1);
        let layer = std::mem::replace(&mut self.map, below);
        self.map.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint { opacity: s.fill_alpha.clamp(0., 1.), blend_mode: s.blend, quality: FilterQuality::Nearest }, Transform::identity(), s.soft.as_deref());
    }
    fn annotation(&mut self, a: &Dict, base: Transform) {
        let doc = self.doc;
        let flags = doc.of(a, "F").int().unwrap_or(0);
        let hidden = if self.engine.paper { flags & (2 | 4) != 4 } else { flags & (2 | 32) != 0 };
        if hidden || doc.of(a, "Subtype").as_name() == "Popup" || self.skipped(a.get("OC")) {
            return;
        }
        let looks = doc.of(&doc.of(a, "AP").dict(), "N");
        let looks = if let Obj::Dict(states) = &looks { doc.of(states, doc.of(a, "AS").as_name()) } else { looks };
        let (Obj::Stream(form), Some(r)) = (looks, doc.rect(a.get("Rect"))) else { return };
        let own = font::matrix(doc, form.dict.get("Matrix")).unwrap_or_default();
        let Some(b) = doc.rect(form.dict.get("BBox")).and_then(|b| Rect::from_ltrb(b[0], b[1], b[2], b[3])).and_then(|b| b.transform(own)) else { return };
        // It fills its place.
        let part = |to: f32, from: f32| if from > 0. { to / from } else { 1. };
        let (x, y) = (part(r[2] - r[0], b.width()), part(r[3] - r[1], b.height()));
        let place = Transform::from_row(x, 0., 0., y, r[0] - b.left() * x, r[1] - b.top() * y).post_concat(base);
        let kept = self.letters.len();
        self.form(&form, &Dict::default(), &State::new(place), 1);
        self.letters.truncate(kept);
    }
    fn skipped(&self, layer: &Obj) -> bool {
        let is = |o: &Obj| matches!(o, Obj::Ref(n, _) if self.hidden.contains(n));
        let list = self.doc.of(&self.doc.get(layer).dict(), "OCGs");
        is(layer) || if let Obj::Array(a) = &list { !a.is_empty() && a.iter().all(is) } else { is(self.doc.get(layer).dict().get("OCGs")) }
    }
    fn shade(&self, o: &Obj, at: Transform, resources: &Dict) -> Option<Shade> {
        let doc = self.doc;
        let d = doc.get(o).dict();
        let nums = |key: &str| doc.of(&d, key).array().iter().filter_map(|n| doc.get(n).num()).collect::<Vec<_>>();
        let spaces = doc.of(resources, "ColorSpace").dict();
        let space = Space::read(doc, d.get("ColorSpace"), &|n| doc.of(&spaces, n), 0);
        let kind = doc.of(&d, "ShadingType").int()?;
        let of_place = Function::read(doc, d.get("Function"));
        let coords = nums("Coords");
        let domain = Some(nums("Domain")).filter(|v| v.len() >= if kind == 1 { 4 } else { 2 }).unwrap_or(vec![0., 1., 0., 1.]);
        let at = if kind == 1 { font::matrix(doc, d.get("Matrix")).unwrap_or_default().post_concat(at) } else { at };
        if !matches!((kind, coords.len()), (1, _) | (2, 4) | (3, 6)) || of_place.is_empty() {
            return None;
        }
        let colors = if kind == 1 { vec![] } else { (0..=255).map(|i| space.rgb(&Function::all(&of_place, &[domain[0] + (domain[1] - domain[0]) * i as f32 / 255.]))).collect() };
        let extend = doc.of(&d, "Extend");
        let on = |i: usize| extend.array().get(i) == Some(&Obj::Bool(true));
        let ground = Some(nums("Background")).filter(|b| !b.is_empty()).map(|b| space.rgb(&b));
        Some(Shade { kind, coords, domain, extend: (on(0), on(1)), back: at.invert()?, colors, space, of_place, ground })
    }
    fn set_state(&mut self, s: &mut State, d: &Dict, resources: &Dict, depth: usize) {
        let doc = self.doc;
        for (key, v) in d.iter() {
            let v = doc.get(v);
            let n = v.num();
            match (key, n) {
                ("LW", Some(n)) => s.line.width = n,
                ("LC", Some(n)) => s.line.line_cap = cap(n),
                ("LJ", Some(n)) => s.line.line_join = join(n),
                ("ML", Some(n)) => s.line.miter_limit = n,
                ("ca", Some(n)) => s.fill_alpha = n,
                ("CA", Some(n)) => s.stroke_alpha = n,
                ("D", _) => s.line.dash = dash(v.array().first().unwrap_or(&Obj::Null), v.array().get(1).and_then(Obj::num), scale_of(&s.at)),
                ("Font", _) => {
                    let list = Dict::new([("Font", Dict::new([("F", v.array().first().cloned().unwrap_or_default())]).into())]);
                    s.font = self.engine.font(doc, &list, "F");
                    s.size = v.array().get(1).and_then(Obj::num).unwrap_or(1.);
                }
                ("BM", _) => s.blend = blend(v.array().first().unwrap_or(&v).as_name()),
                ("SMask", _) => {
                    s.soft = None;
                    let how = v.dict();
                    let Obj::Stream(form) = doc.of(&how, "G") else { continue };
                    if depth >= DEEP {
                        continue;
                    }
                    let light = doc.of(&how, "S").as_name() == "Luminosity";
                    let Some(mut layer) = Pixmap::new(self.map.width(), self.map.height()) else { continue };
                    if light {
                        layer.fill(Color::BLACK);
                    }
                    let below = std::mem::replace(&mut self.map, layer);
                    let kept = self.letters.len();
                    self.form(&form, resources, &State::new(s.at), depth + 1);
                    self.letters.truncate(kept);
                    let layer = std::mem::replace(&mut self.map, below);
                    s.soft = Some(Arc::new(Mask::from_pixmap(layer.as_ref(), if light { MaskType::Luminance } else { MaskType::Alpha })));
                }
                _ => {}
            }
        }
    }
    /// Shows a string and returns how far that goes.
    #[allow(clippy::too_many_arguments)]
    fn show(&mut self, text: &[u8], s: &State, at: Transform, first: usize, own: bool, outline: &mut PathBuilder, depth: usize) -> (f32, usize) {
        let Some(font) = s.font.clone() else { return (0., 0) };
        let mut x = 0.;
        let chars = font.chars(text);
        for (i, c) in chars.iter().enumerate() {
            let width = advance(&font, c, &mut self.engine.outlines);
            let place = Transform::from_row(s.size * s.wide, 0., 0., s.size, x, s.rise).post_concat(at);
            let whole = place.post_concat(s.at);
            if s.mode != 3 && fits(&whole) && !self.dry {
                if let Some(t) = &font.type3 {
                    if let (Obj::Stream(draw), true) = (self.doc.of(&t.procs, font.glyph_name(c.code)), depth < DEEP) {
                        let mut inner = s.clone();
                        inner.at = t.matrix.post_concat(whole);
                        inner.stroke = s.fill.clone();
                        (inner.line, inner.mode) = (Stroke::default(), 0);
                        let data = self.doc.data(&draw).unwrap_or_default();
                        inner.fixed = !data.windows(3).take(200).any(|w| w == b" d0");
                        let resources = t.resources.clone();
                        let kept = self.letters.len();
                        self.run(&data, &resources, inner, depth + 3);
                        self.letters.truncate(kept);
                    }
                } else if let Some(p) = font.shape(c.code, &mut self.engine.outlines) {
                    if matches!(s.mode, 0 | 2 | 4 | 6) {
                        self.paint_path(&p, &s.fill.clone(), FillRule::Winding, whole, s, s.fill_alpha);
                    }
                    if matches!(s.mode, 1 | 2 | 5 | 6) {
                        if let Some(p) = (*p).clone().transform(place) {
                            self.stroke_path(&p, s);
                        }
                    }
                    if s.mode > 3 {
                        if let Some(p) = (*p).clone().transform(whole) {
                            outline.push_path(&p);
                        }
                    }
                }
            }
            let to_page = whole.post_concat(self.back);
            let map = |x: f32, y: f32| {
                let mut p = Point::from_xy(x, y);
                to_page.map_point(&mut p);
                (p.x, p.y)
            };
            let corners = [map(0., -0.22), map(width, -0.22), map(0., 0.78), map(width, 0.78)];
            let (o, e, u) = (map(0., 0.), map(1., 0.), map(0., 1.));
            let len = length(e.0 - o.0, e.1 - o.1).max(1e-6);
            let far = |f: fn(f32, f32) -> f32, v: [f32; 4]| v.into_iter().reduce(f).unwrap_or(0.);
            let (xs, ys) = (corners.map(|c| c.0), corners.map(|c| c.1));
            if self.letters.len() < 500_000 {
                self.letters.push(Letter {
                    text: font.text(c.code),
                    area: [far(f32::min, xs), far(f32::min, ys), far(f32::max, xs), far(f32::max, ys)],
                    at: o,
                    along: ((e.0 - o.0) / len, (e.1 - o.1) / len),
                    size: length(u.0 - o.0, u.1 - o.1),
                    font: s.font_name.clone(),
                    from: own.then_some((self.step, first + i)),
                });
            }
            x += step_of(s.size, s.gap, s.word_gap, s.wide, width, c);
        }
        (x, chars.len())
    }

    fn run(&mut self, data: &[u8], resources: &Dict, state: State, depth: usize) {
        let doc = self.doc;
        let top = depth == 0;
        let mut s = state;
        let mut stack: Vec<State> = vec![];
        let mut args: Vec<Obj> = vec![];
        let mut path = PathBuilder::new();
        let mut now = (0., 0.);
        let mut start = (0., 0.);
        let mut clip: Option<FillRule> = None;
        let (mut tm, mut line) = (Transform::identity(), Transform::identity());
        let mut outline = PathBuilder::new();
        // Marked parts, and how many of them are of a layer that isn't shown.
        let mut marks: Vec<bool> = vec![];
        let mut l = Lexer::content(data);
        let mut count = 0usize;
        while let Some(t) = l.next() {
            let op = match t {
                Token::Obj(o) => {
                    if args.len() < 1000 {
                        args.push(o);
                    }
                    continue;
                }
                Token::Word(w) => w,
            };
            count += 1;
            if count % 64 == 0 && self.late() {
                return;
            }
            if top {
                self.step += 1;
            }
            let n = |i: usize| args.get(i).and_then(Obj::num).unwrap_or(0.);
            let shown = !marks.iter().any(|m| *m);
            match op.as_str() {
                "q" => if stack.len() < 200 { stack.push(s.clone()) },
                "Q" => if let Some(old) = stack.pop() { s = old },
                "cm" => s.at = Transform::from_row(n(0), n(1), n(2), n(3), n(4), n(5)).post_concat(s.at),
                "w" => s.line.width = n(0).abs(),
                "J" => s.line.line_cap = cap(n(0)),
                "j" => s.line.line_join = join(n(0)),
                "M" => s.line.miter_limit = n(0),
                "d" => s.line.dash = dash(args.first().unwrap_or(&Obj::Null), args.get(1).and_then(Obj::num), scale_of(&s.at)),
                "gs" => {
                    let d = doc.of(&doc.of(resources, "ExtGState").dict(), args.first().map_or("", Obj::as_name)).dict();
                    self.set_state(&mut s, &d, resources, depth);
                }
                "m" => {
                    path.move_to(n(0), n(1));
                    (now, start) = ((n(0), n(1)), (n(0), n(1)));
                }
                "l" => {
                    path.line_to(n(0), n(1));
                    now = (n(0), n(1));
                }
                "c" | "v" | "y" => {
                    let p = match op.as_str() {
                        "c" => [n(0), n(1), n(2), n(3), n(4), n(5)],
                        "v" => [now.0, now.1, n(0), n(1), n(2), n(3)],
                        _ => [n(0), n(1), n(2), n(3), n(2), n(3)],
                    };
                    path.cubic_to(p[0], p[1], p[2], p[3], p[4], p[5]);
                    now = (p[4], p[5]);
                }
                "h" => {
                    path.close();
                    now = start;
                }
                "re" => {
                    let (x, y, w, h) = (n(0), n(1), n(2), n(3));
                    path.move_to(x, y);
                    path.line_to(x + w, y);
                    path.line_to(x + w, y + h);
                    path.line_to(x, y + h);
                    path.close();
                    (now, start) = ((x, y), (x, y));
                }
                "W" => clip = Some(FillRule::Winding),
                "W*" => clip = Some(FillRule::EvenOdd),
                "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "n" => {
                    if matches!(op.as_str(), "s" | "b" | "b*") {
                        path.close();
                    }
                    if let Some(p) = std::mem::replace(&mut path, PathBuilder::new()).finish() {
                        let rule = if op.ends_with('*') { FillRule::EvenOdd } else { FillRule::Winding };
                        if shown && matches!(op.as_bytes()[0], b'f' | b'F' | b'B' | b'b') {
                            self.paint_path(&p, &s.fill.clone(), rule, s.at, &s, s.fill_alpha);
                        }
                        if shown && matches!(op.as_bytes()[0], b'S' | b's' | b'B' | b'b') {
                            self.stroke_path(&p, &s);
                        }
                        if let Some(rule) = clip {
                            let at = s.at;
                            self.clip(&mut s, &p, rule, at);
                        }
                    } else if clip.is_some() {
                        // Nothing is inside of an empty path.
                        s.clip = Mask::new(self.map.width(), self.map.height()).map(Arc::new);
                    }
                    clip = None;
                }
                "g" | "rg" | "k" | "G" | "RG" | "K" | "cs" | "CS" | "sc" | "scn" | "SC" | "SCN" if !s.fixed => {
                    let fill = op.as_bytes()[0].is_ascii_lowercase();
                    let spaces = doc.of(resources, "ColorSpace").dict();
                    let space = match op.to_ascii_lowercase().as_str() {
                        "g" => Some(Space::Gray.into()),
                        "rg" => Some(Space::Rgb.into()),
                        "k" => Some(Space::Cmyk.into()),
                        "cs" => Some(Space::read(doc, args.first().unwrap_or(&Obj::Null), &|n| doc.of(&spaces, n), 0)),
                        _ => None,
                    };
                    let is = space.unwrap_or_else(|| if fill { s.fill_space.clone() } else { s.stroke_space.clone() });
                    let nums: Vec<f32> = args.iter().filter_map(Obj::num).collect();
                    let ink = if op.eq_ignore_ascii_case("cs") {
                        Ink::Color(is.initial())
                    } else if let (Space::Pattern(_), Some(Obj::Name(name))) = (&*is, args.last()) {
                        match doc.of(&doc.of(resources, "Pattern").dict(), name) {
                            Obj::Stream(tile) => Ink::Tiles(tile, is.rgb(&nums), s.base),
                            o => {
                                let d = o.dict();
                                let at = font::matrix(doc, d.get("Matrix")).unwrap_or_default().post_concat(s.base);
                                self.shade(d.get("Shading"), at, resources).map_or(Ink::Color([0.5; 3]), |s| Ink::Shade(s.into()))
                            }
                        }
                    } else {
                        Ink::Color(is.rgb(&nums))
                    };
                    if fill {
                        (s.fill, s.fill_space) = (ink, is);
                    } else {
                        (s.stroke, s.stroke_space) = (ink, is);
                    }
                }
                "sh" => {
                    let o = doc.of(resources, "Shading").dict().get(args.first().map_or("", Obj::as_name)).clone();
                    if let (true, Some(shade)) = (shown, self.shade(&o, s.at, resources)) {
                        let all = s.mask().map(|m| (*m).clone()).or_else(|| {
                            let mut m = Mask::new(self.map.width(), self.map.height())?;
                            m.data_mut().fill(255);
                            Some(m)
                        });
                        if let Some(m) = all {
                            self.paint_inside(&m, &Ink::Shade(shade.into()), &s, s.fill_alpha);
                        }
                    }
                }
                "Do" => {
                    if let (true, Obj::Stream(x)) = (shown, doc.of(&doc.of(resources, "XObject").dict(), args.first().map_or("", Obj::as_name))) {
                        if self.skipped(x.dict.get("OC")) {
                        } else if doc.of(&x.dict, "Subtype").as_name() == "Image" {
                            self.picture(&x, resources, &s);
                        } else {
                            self.form(&x, resources, &s, depth);
                        }
                    }
                }
                "BI" => {
                    if let Some(pic) = inline(&mut l) {
                        if shown {
                            self.picture(&pic, resources, &s);
                        }
                    }
                }
                "BT" => (tm, line) = (Transform::identity(), Transform::identity()),
                "ET" => {
                    if let Some(p) = std::mem::replace(&mut outline, PathBuilder::new()).finish() {
                        self.clip(&mut s, &p, FillRule::Winding, Transform::identity());
                    }
                }
                "Tc" => s.gap = n(0),
                "Tw" => s.word_gap = n(0),
                "Tz" => s.wide = n(0) / 100.,
                "TL" => s.leading = n(0),
                "Ts" => s.rise = n(0),
                "Tr" => s.mode = n(0) as i64,
                "Tf" => {
                    s.font_name = args.first().map_or("", Obj::as_name).into();
                    s.font = self.engine.font(doc, resources, &s.font_name);
                    s.size = n(1);
                }
                "Td" | "TD" | "T*" | "Tm" | "'" | "\"" | "Tj" | "TJ" => {
                    if op == "\"" {
                        (s.word_gap, s.gap) = (n(0), n(1));
                    }
                    match op.as_str() {
                        "Td" | "TD" => {
                            if op == "TD" {
                                s.leading = -n(1);
                            }
                            line = Transform::from_translate(n(0), n(1)).post_concat(line);
                            tm = line;
                        }
                        "T*" | "'" | "\"" => {
                            line = Transform::from_translate(0., -s.leading).post_concat(line);
                            tm = line;
                        }
                        "Tm" => {
                            line = Transform::from_row(n(0), n(1), n(2), n(3), n(4), n(5));
                            tm = line;
                        }
                        _ => {}
                    }
                    let mut index = 0;
                    let parts = match args.last() {
                        Some(Obj::Array(a)) if op == "TJ" => a.to_vec(),
                        Some(o @ Obj::Str(_)) if matches!(op.as_str(), "Tj" | "'" | "\"") => vec![o.clone()],
                        _ => vec![],
                    };
                    for part in parts {
                        let by = match &part {
                            Obj::Num(n) => -*n as f32 / 1000. * s.size * s.wide,
                            o if shown => {
                                let (by, count) = self.show(o.bytes(), &s, tm, index, top, &mut outline, depth);
                                index += count;
                                by
                            }
                            _ => 0.,
                        };
                        tm = Transform::from_translate(by, 0.).post_concat(tm);
                    }
                }
                "BMC" => marks.push(false),
                "BDC" => {
                    let layer = args.first().is_some_and(|o| o.as_name() == "OC");
                    let list = doc.of(resources, "Properties").dict();
                    marks.push(layer && self.skipped(list.get(args.get(1).map_or("", Obj::as_name))));
                }
                "EMC" => drop(marks.pop()),
                _ => {}
            }
            args.clear();
        }
    }
}
/// How wide a letter is for a font size of 1.
pub fn advance(font: &Font, c: &Char, outlines: &mut Outlines) -> f32 {
    if c.width >= 0. { c.width } else { font.natural(c.code, outlines) }
}
/// How far the next letter is.
pub fn step_of(size: f32, gap: f32, word_gap: f32, wide: f32, width: f32, c: &Char) -> f32 {
    let word = if c.len == 1 && c.code == 32 { word_gap } else { 0. };
    (width * size + gap + word) * wide
}
/// A picture that is written where it is drawn.
pub fn inline(l: &mut Lexer) -> Option<Stream> {
    let mut d = Dict::default();
    loop {
        match l.next()? {
            Token::Obj(Obj::Name(key)) => match l.next()? {
                Token::Obj(v) => d.set(&key, v),
                Token::Word(_) => {}
            },
            Token::Word(w) if w == "ID" => break,
            _ => {}
        }
    }
    let from = l.at + 1;
    // It ends with a word of its own that is followed by more of the page.
    let mut at = from;
    let end = loop {
        let i = l.data.get(at..)?.windows(2).position(|w| w == b"EI")? + at;
        let alone = |b: Option<&u8>| b.is_none_or(|b| matches!(b, 0 | 9 | 10 | 12 | 13 | 32));
        let after = &l.data[i + 2..(i + 12).min(l.data.len())];
        if alone(l.data.get(i.wrapping_sub(1))) && alone(after.first()) && after.iter().all(|b| matches!(b, 9 | 10 | 13 | 32..=126)) {
            break i;
        }
        at = i + 2;
    };
    l.at = end + 2;
    Some(Doc::inline(d, &l.data[from..end.saturating_sub(1).max(from)]))
}
fn cap(n: f32) -> LineCap {
    match n as i32 {
        1 => LineCap::Round,
        2 => LineCap::Square,
        _ => LineCap::Butt,
    }
}
fn join(n: f32) -> LineJoin {
    match n as i32 {
        1 => LineJoin::Round,
        2 => LineJoin::Bevel,
        _ => LineJoin::Miter,
    }
}
fn dash(list: &Obj, phase: Option<f32>, scale: f32) -> Option<StrokeDash> {
    let mut list: Vec<f32> = list.array().iter().take(32).filter_map(Obj::num).map(|n| n.max(0.)).collect();
    if list.len() % 2 == 1 {
        list.extend_from_within(..);
    }
    if list.iter().sum::<f32>() * scale < 0.2 {
        return None; // Too fine to be seen, and there would be millions.
    }
    StrokeDash::new(list, phase.unwrap_or(0.))
}
fn blend(name: &str) -> BlendMode {
    match name {
        "Multiply" => BlendMode::Multiply,
        "Screen" => BlendMode::Screen,
        "Overlay" => BlendMode::Overlay,
        "Darken" => BlendMode::Darken,
        "Lighten" => BlendMode::Lighten,
        "ColorDodge" => BlendMode::ColorDodge,
        "ColorBurn" => BlendMode::ColorBurn,
        "HardLight" => BlendMode::HardLight,
        "SoftLight" => BlendMode::SoftLight,
        "Difference" => BlendMode::Difference,
        "Exclusion" => BlendMode::Exclusion,
        "Hue" => BlendMode::Hue,
        "Saturation" => BlendMode::Saturation,
        "Color" => BlendMode::Color,
        "Luminosity" => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}
