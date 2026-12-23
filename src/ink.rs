//! Ink drawn straight onto a notebook page with the Draw button. Strokes
//! are kept in page twips and turned into one transparent picture placed on
//! the page, which grows with each stroke until drawing stops.
use crate::layout::Picture;
use std::sync::Arc;

/// The pen's width, in twips (1.5 points).
pub const PEN: i32 = 30;
/// The pen's color, 0xRRGGBB: a blue that reads on white pages and on dark
/// mode's dark ones.
pub const COLOR: u32 = 0x1e6fd9;
/// Pixels per twip in the picture: twice the screen's 96 dots per inch.
const SCALE: f32 = 2. / 15.;

/// A stroke: its pen color (0xRRGGBB) and its points in page twips.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub color: u32,
    pub points: Vec<(i32, i32)>,
}

/// A drawing session on one page.
pub struct Ink {
    /// Strokes already in the picture.
    pub strokes: Vec<Stroke>,
    /// The stroke being drawn, in page twips.
    pub current: Vec<(i32, i32)>,
    /// The pen color for the next strokes, 0xRRGGBB.
    pub color: u32,
    /// The picture on the page that holds `strokes`.
    pub last: Option<Arc<[u8]>>,
}

/// What to do with the page after a stroke.
pub struct Placed {
    pub picture: Picture,
    /// The picture to replace, if the drawing is already on the page.
    pub replaces: Option<Arc<[u8]>>,
}

impl Default for Ink {
    fn default() -> Self {
        Ink { strokes: vec![], current: vec![], color: COLOR, last: None }
    }
}

impl Ink {
    pub fn with_color(color: u32) -> Self {
        Ink { color, ..Default::default() }
    }
    pub fn point(&mut self, at: (i32, i32)) {
        if self.current.last() != Some(&at) {
            self.current.push(at);
        }
    }
    /// Ends the stroke being drawn. `on_page` tells whether a picture is
    /// still on the page (undo may have taken the drawing away, and then a
    /// new drawing starts).
    pub fn finish(&mut self, on_page: impl Fn(&Arc<[u8]>) -> bool) -> Option<Placed> {
        let stroke = std::mem::take(&mut self.current);
        if stroke.is_empty() {
            return None;
        }
        if !self.last.as_ref().is_some_and(on_page) {
            self.strokes.clear();
            self.last = None;
        }
        self.strokes.push(Stroke { color: self.color, points: stroke });
        let picture = picture(&self.strokes)?;
        let replaces = self.last.replace(picture.data.clone());
        Some(Placed { picture, replaces })
    }
}

/// How ink of this color shows on dark mode's dark page: black as near
/// white, and dark colors a little lighter. Only what is shown changes.
pub fn on_dark(rgb: u32) -> u32 {
    let c = [rgb >> 16 & 255, rgb >> 8 & 255, rgb & 255];
    let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let light = (299 * c[0] + 587 * c[1] + 114 * c[2]) / 1000;
    const ENOUGH: u32 = 90;
    if light >= ENOUGH {
        return rgb;
    }
    if hi - lo < 40 {
        return (240 - light) * 0x010101;
    }
    let up = |v: u32| v + (255 - v) * (ENOUGH - light) / (255 - light);
    up(c[0]) << 16 | up(c[1]) << 8 | up(c[2])
}
/// Whether a picture is mostly see-through, as drawings are.
pub fn is_drawing(data: &[u8]) -> bool {
    // PNG color type 6 is the one with transparency.
    data.starts_with(b"\x89PNG")
        && data.get(25) == Some(&6)
        && tiny_skia::Pixmap::decode_png(data)
            .is_ok_and(|p| p.pixels().iter().filter(|p| p.alpha() == 0).count() * 2 > p.pixels().len())
}
/// A drawing as dark mode shows it. Other pictures come back as they are.
pub fn for_dark(data: &Arc<[u8]>) -> Arc<[u8]> {
    thread_local! {
        static SHOWN: std::cell::RefCell<Vec<(Arc<[u8]>, Arc<[u8]>)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    SHOWN.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((_, shown)) = cache.iter().find(|c| Arc::ptr_eq(&c.0, data)) {
            return shown.clone();
        }
        let lighter = || {
            let mut map = is_drawing(data).then(|| tiny_skia::Pixmap::decode_png(data).ok()).flatten()?;
            for p in map.pixels_mut() {
                let c = p.demultiply();
                let to = on_dark((c.red() as u32) << 16 | (c.green() as u32) << 8 | c.blue() as u32);
                *p = tiny_skia::ColorU8::from_rgba((to >> 16) as u8, (to >> 8) as u8, to as u8, c.alpha()).premultiply();
            }
            map.encode_png().ok()
        };
        let shown = lighter().map_or_else(|| data.clone(), Arc::from);
        if cache.len() >= 32 {
            cache.remove(0);
        }
        cache.push((data.clone(), shown.clone()));
        shown
    })
}

/// The strokes as a transparent PNG picture placed where they were drawn.
pub fn picture(strokes: &[Stroke]) -> Option<Picture> {
    let points = || strokes.iter().flat_map(|s| &s.points);
    let pad = PEN;
    let left = (points().map(|p| p.0).min()? - pad).max(0);
    let top = (points().map(|p| p.1).min()? - pad).max(0);
    let right = points().map(|p| p.0).max()? + pad;
    let bottom = points().map(|p| p.1).max()? + pad;
    let (w, h) = ((right - left).max(60), (bottom - top).max(60));
    let px = |v: i32| (v as f32 * SCALE).ceil().clamp(1., 8192.) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(px(w), px(h))?;
    let mut paint = tiny_skia::Paint::default();
    paint.anti_alias = true;
    let stroke = tiny_skia::Stroke {
        width: PEN as f32 * SCALE,
        line_cap: tiny_skia::LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Default::default()
    };
    let at = |p: &(i32, i32)| ((p.0 - left) as f32 * SCALE, (p.1 - top) as f32 * SCALE);
    for stroke_of in strokes {
        let (c, s) = (stroke_of.color, &stroke_of.points);
        paint.set_color_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, 255);
        let mut path = tiny_skia::PathBuilder::new();
        let (x, y) = at(&s[0]);
        if s.len() == 1 {
            // A dot.
            path.push_circle(x, y, stroke.width / 2.);
            if let Some(dot) = path.finish() {
                pixmap.fill_path(&dot, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
            }
            continue;
        }
        path.move_to(x, y);
        for p in &s[1..] {
            let (x, y) = at(p);
            path.line_to(x, y);
        }
        if let Some(line) = path.finish() {
            pixmap.stroke_path(&line, &paint, &stroke, tiny_skia::Transform::identity(), None);
        }
    }
    let data = pixmap.encode_png().ok()?;
    Some(Picture {
        data: data.into(),
        right: false,
        width: w,
        height: h,
        y: 0,
        at: Some((left, top)),
        original: None,
    })
}
