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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strokes_become_one_transparent_picture() {
        let mut ink = Ink::default();
        for p in [(1500, 1500), (1800, 1650), (2100, 1500)] {
            ink.point(p);
        }
        let first = ink.finish(|_| true).unwrap();
        assert!(first.replaces.is_none());
        let pic = &first.picture;
        assert_eq!(pic.at, Some((1500 - PEN, 1500 - PEN)));
        assert_eq!((pic.width, pic.height), (600 + 2 * PEN, 150 + 2 * PEN));
        let png = tiny_skia::Pixmap::decode_png(&pic.data).unwrap();
        assert_eq!(png.pixel(0, png.height() - 1).unwrap().alpha(), 0, "transparent around the ink");
        // The bottom of the V, at (1800, 1650) twips.
        let mid = png.pixel(((1800 - 1470) * 2 / 15) as u32, ((1650 - 1470) * 2 / 15) as u32).unwrap();
        assert!(mid.alpha() > 0, "the stroke is drawn");
        assert!(mid.blue() > mid.red(), "in the blue pen");
        // A stroke in another color keeps its own color.
        ink.color = 0xff5f1f;
        ink.point((1500, 2400));
        ink.point((2100, 2400));
        let orange = ink.finish(|_| true).unwrap();
        let png = tiny_skia::Pixmap::decode_png(&orange.picture.data).unwrap();
        let p = png.pixel(((1800 - 1470) * 2 / 15) as u32, ((2400 - 1470) * 2 / 15) as u32).unwrap();
        assert!(p.alpha() == 255 && p.red() > 200 && p.blue() < 80, "{p:?}");
        assert_eq!(ink.strokes[0].color, COLOR);
        ink.color = COLOR;
        // A dot grows the same picture.
        ink.point((3000, 3000));
        let second = ink.finish(|_| true).unwrap();
        assert_eq!(second.replaces.as_ref(), Some(&orange.picture.data));
        assert_eq!(second.picture.at, Some((1500 - PEN, 1500 - PEN)));
        assert_eq!(second.picture.height, 1500 + 2 * PEN);
        // If undo took the picture away, the next stroke starts afresh.
        ink.point((100, 100));
        ink.point((400, 100));
        let third = ink.finish(|_| false).unwrap();
        assert!(third.replaces.is_none());
        assert_eq!(ink.strokes.len(), 1);
        assert!(ink.finish(|_| true).is_none(), "no stroke, nothing to place");
    }
}
