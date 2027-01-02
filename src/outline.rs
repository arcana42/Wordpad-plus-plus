//! The shapes of letters, from the fonts of this computer. PDF files get text
//! as these shapes, and show text whose font they don't bring along with them.
use crate::{files::Result, odt::Font};
use std::{collections::HashMap, sync::Arc};

/// A part of a shape. The font size is 1, the baseline 0, and y goes up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Curve(f32, f32, f32, f32, f32, f32),
    Close,
}
#[derive(Debug, Default)]
pub struct Outline {
    pub segs: Vec<Seg>,
    pub advance: f32,
}
/// A family, and whether it is bold and italic.
pub type Face = (String, bool, bool);
pub fn face(f: &Font) -> Face {
    (f.face.clone(), f.effects & 1 != 0, f.effects & 2 != 0)
}
/// Text in the parts that are drawn on their own: letters, or whole words in
/// scripts whose letters join or combine.
pub fn clusters(text: &str) -> Vec<&str> {
    let joins = |c: char| matches!(c as u32, 0x300..=0x36f | 0x590..=0x109f | 0x1780..=0x18af | 0x200c..=0x200d | 0x20d0..=0x20ff | 0xfb1d..=0xfdff | 0xfe00..=0xfe0f | 0xfe70..=0xfeff | 0x1f3fb..=0x1f3ff | 0xe0000..=0xe01ef);
    let mut out = vec![];
    for word in text.split_inclusive(' ') {
        if word.chars().any(joins) {
            let end = word.trim_end_matches(' ').len();
            out.push(&word[..end]);
            out.extend(word[end..].split_inclusive(' '));
        } else {
            out.extend(word.char_indices().map(|(i, c)| &word[i..i + c.len_utf8()]));
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

/// Asks the system at this size, in pixels.
const EM: i32 = 1000;

#[cfg(not(windows))]
pub struct Outlines {
    cr: gtk::cairo::Context,
    context: gtk::pango::Context,
    made: HashMap<Face, HashMap<String, Arc<Outline>>>,
}
#[cfg(not(windows))]
impl Outlines {
    pub fn new() -> Result<Self> {
        use gtk::cairo;
        let surface = cairo::ImageSurface::create(cairo::Format::A8, 1, 1).map_err(|e| e.to_string())?;
        let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
        let context = pangocairo::functions::create_context(&cr);
        context.set_round_glyph_positions(false);
        let mut options = cairo::FontOptions::new().map_err(|e| e.to_string())?;
        options.set_hint_metrics(cairo::HintMetrics::Off);
        options.set_hint_style(cairo::HintStyle::None);
        pangocairo::functions::context_set_font_options(&context, Some(&options));
        Ok(Self { cr, context, made: HashMap::new() })
    }
    fn make(&self, (family, bold, italic): &Face, text: &str) -> Outline {
        use gtk::{cairo::PathSegment, pango};
        let mut d = pango::FontDescription::new();
        d.set_family(&crate::linux::canvas::family(family));
        d.set_absolute_size((EM * pango::SCALE) as f64);
        if *bold {
            d.set_weight(pango::Weight::Bold);
        }
        if *italic {
            d.set_style(pango::Style::Italic);
        }
        let layout = pango::Layout::new(&self.context);
        layout.set_font_description(Some(&d));
        layout.set_text(text);
        self.cr.new_path();
        self.cr.move_to(0., 0.);
        pangocairo::functions::layout_path(&self.cr, &layout);
        let (em, base) = (EM as f64, layout.baseline() as f64 / pango::SCALE as f64);
        let at = |(x, y): (f64, f64)| ((x / em) as f32, ((base - y) / em) as f32);
        let mut segs = vec![];
        if let Ok(path) = self.cr.copy_path() {
            for s in path.iter() {
                segs.push(match s {
                    PathSegment::MoveTo(p) => {
                        let (x, y) = at(p);
                        Seg::Move(x, y)
                    }
                    PathSegment::LineTo(p) => {
                        let (x, y) = at(p);
                        Seg::Line(x, y)
                    }
                    PathSegment::CurveTo(a, b, c) => {
                        let (a, b, c) = (at(a), at(b), at(c));
                        Seg::Curve(a.0, a.1, b.0, b.1, c.0, c.1)
                    }
                    PathSegment::ClosePath => Seg::Close,
                });
            }
        }
        Outline { segs, advance: layout.extents().1.width() as f32 / pango::SCALE as f32 / EM as f32 }
    }
}

#[cfg(windows)]
pub struct Outlines {
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    made: HashMap<Face, HashMap<String, Arc<Outline>>>,
}
#[cfg(windows)]
impl Drop for Outlines {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Graphics::Gdi::DeleteDC(self.dc) };
    }
}
#[cfg(windows)]
impl Outlines {
    pub fn new() -> Result<Self> {
        let dc = unsafe { windows_sys::Win32::Graphics::Gdi::CreateCompatibleDC(std::ptr::null_mut()) };
        if dc.is_null() {
            return Err("Insufficient memory for page rendering.".into());
        }
        Ok(Self { dc, made: HashMap::new() })
    }
    fn make(&self, (family, bold, italic): &Face, text: &str) -> Outline {
        use windows_sys::Win32::{Foundation::{POINT, SIZE}, Graphics::Gdi::*};
        let (mut points, mut kinds) = (vec![], vec![]);
        let mut size = SIZE { cx: 0, cy: 0 };
        unsafe {
            let weight = if *bold { 700 } else { 400 };
            let font = CreateFontW(-EM, 0, 0, 0, weight, *italic as _, 0, 0, DEFAULT_CHARSET as _, OUT_TT_PRECIS as _, 0, ANTIALIASED_QUALITY as _, 0, crate::wide(family).as_ptr());
            let old = SelectObject(self.dc, font);
            let u: Vec<u16> = text.encode_utf16().collect();
            GetTextExtentPoint32W(self.dc, u.as_ptr(), u.len() as _, &mut size);
            SetTextAlign(self.dc, TA_BASELINE | TA_LEFT);
            SetBkMode(self.dc, TRANSPARENT as _);
            BeginPath(self.dc);
            TextOutW(self.dc, 0, 0, u.as_ptr(), u.len() as _);
            EndPath(self.dc);
            let n = GetPath(self.dc, std::ptr::null_mut(), std::ptr::null_mut(), 0);
            if n > 0 {
                points = vec![POINT { x: 0, y: 0 }; n as usize];
                kinds = vec![0u8; n as usize];
                if GetPath(self.dc, points.as_mut_ptr(), kinds.as_mut_ptr(), n) != n {
                    points.clear();
                    kinds.clear();
                }
            }
            AbortPath(self.dc);
            SelectObject(self.dc, old);
            DeleteObject(font);
        }
        let at = |i: usize| (points[i].x as f32 / EM as f32, -points[i].y as f32 / EM as f32);
        let mut segs = vec![];
        let mut i = 0;
        while i < kinds.len() {
            let mut last = i;
            match kinds[i] as u32 & !PT_CLOSEFIGURE {
                PT_MOVETO => segs.push(Seg::Move(at(i).0, at(i).1)),
                PT_BEZIERTO if i + 2 < kinds.len() => {
                    let (a, b, c) = (at(i), at(i + 1), at(i + 2));
                    segs.push(Seg::Curve(a.0, a.1, b.0, b.1, c.0, c.1));
                    last = i + 2;
                }
                _ => segs.push(Seg::Line(at(i).0, at(i).1)),
            }
            if kinds[last] as u32 & PT_CLOSEFIGURE != 0 {
                segs.push(Seg::Close);
            }
            i = last + 1;
        }
        Outline { segs, advance: size.cx as f32 / EM as f32 }
    }
}
impl Outlines {
    pub fn get(&mut self, face: &Face, text: &str) -> Arc<Outline> {
        if let Some(o) = self.made.get(face).and_then(|m| m.get(text)) {
            return o.clone();
        }
        if self.made.values().map(HashMap::len).sum::<usize>() > 20_000 {
            self.made.clear();
        }
        let mut o = self.make(face, text);
        // A space has no shape. A letter that is a picture, such as an emoji in
        // color, comes as the edges of its pixels, which are no shape either.
        if o.segs.len() > 5000 || !o.segs.iter().any(|s| matches!(s, Seg::Line(..) | Seg::Curve(..))) {
            o.segs.clear();
        }
        let o = Arc::new(o);
        self.made.entry(face.clone()).or_default().insert(text.to_owned(), o.clone());
        o
    }
}
