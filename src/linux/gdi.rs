//! A small subset of the Windows GDI drawing API on top of Cairo and Pango.
//! The shared chart and shape importers draw their static previews through
//! these functions, so the same code produces the pictures on both systems.
//! Only what those importers use is provided. Colors are GDI COLORREF values.
#![allow(
    non_snake_case,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    dead_code
)]
use gtk::{cairo, pango};
use std::cell::RefCell;

pub type HGDIOBJ = isize;
pub type HBRUSH = HGDIOBJ;
pub type HPEN = HGDIOBJ;
pub type HFONT = HGDIOBJ;
pub type HDC = *mut Dc;
pub type COLORREF = u32;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub const TRANSPARENT: u32 = 1;
pub const OPAQUE: u32 = 2;
pub const PS_SOLID: i32 = 0;
pub const WHITE_BRUSH: i32 = 0;
pub const BLACK_BRUSH: i32 = 4;
pub const NULL_BRUSH: i32 = 5;
pub const WHITE_PEN: i32 = 6;
pub const BLACK_PEN: i32 = 7;
pub const NULL_PEN: i32 = 8;
pub const DT_CENTER: u32 = 1;
pub const DT_VCENTER: u32 = 4;
pub const DT_SINGLELINE: u32 = 0x20;
pub const DT_NOPREFIX: u32 = 0x800;
pub const DT_END_ELLIPSIS: u32 = 0x8000;

#[derive(Clone, Debug)]
enum Object {
    Pen(Option<(COLORREF, i32)>),
    Brush(Option<COLORREF>),
    Font {
        height: i32,
        weight: i32,
        face: String,
    },
}

thread_local! {
    static OBJECTS: RefCell<Vec<Option<Object>>> = const { RefCell::new(Vec::new()) };
}
// Stock objects use negative handles so they never collide with created ones.
fn stock(id: i32) -> Option<Object> {
    Some(match id {
        WHITE_BRUSH => Object::Brush(Some(0xffffff)),
        BLACK_BRUSH => Object::Brush(Some(0)),
        NULL_BRUSH => Object::Brush(None),
        WHITE_PEN => Object::Pen(Some((0xffffff, 1))),
        BLACK_PEN => Object::Pen(Some((0, 1))),
        NULL_PEN => Object::Pen(None),
        _ => return None,
    })
}
fn create(o: Object) -> HGDIOBJ {
    OBJECTS.with(|v| {
        let mut v = v.borrow_mut();
        if let Some(i) = v.iter().position(Option::is_none) {
            v[i] = Some(o);
            i as isize + 1
        } else {
            v.push(Some(o));
            v.len() as isize
        }
    })
}
fn lookup(h: HGDIOBJ) -> Option<Object> {
    if h < 0 {
        return stock((-h - 1) as i32);
    }
    OBJECTS.with(|v| {
        v.borrow()
            .get((h as usize).wrapping_sub(1))
            .cloned()
            .flatten()
    })
}

/// The drawing state behind an HDC.
pub struct Dc {
    pub cr: cairo::Context,
    pen: HGDIOBJ,
    brush: HGDIOBJ,
    font: HGDIOBJ,
    text: COLORREF,
    position: (f64, f64),
}
impl Dc {
    pub fn new(cr: cairo::Context) -> Self {
        Self {
            cr,
            pen: -(BLACK_PEN as isize) - 1,
            brush: -(WHITE_BRUSH as isize) - 1,
            font: 0,
            text: 0,
            position: (0., 0.),
        }
    }
    fn color(&self, c: COLORREF) {
        self.cr.set_source_rgb(
            (c & 255) as f64 / 255.,
            (c >> 8 & 255) as f64 / 255.,
            (c >> 16 & 255) as f64 / 255.,
        );
    }
    fn pen(&self) -> Option<(COLORREF, i32)> {
        match lookup(self.pen) {
            Some(Object::Pen(p)) => p,
            _ => Some((0, 1)),
        }
    }
    fn brush(&self) -> Option<COLORREF> {
        match lookup(self.brush) {
            Some(Object::Brush(b)) => b,
            _ => None,
        }
    }
    /// Fill the current path with the brush, then stroke it with the pen.
    fn paint(&self) {
        if let Some(c) = self.brush() {
            self.color(c);
            let _ = self.cr.fill_preserve();
        }
        self.outline();
    }
    fn outline(&self) {
        if let Some((c, w)) = self.pen() {
            self.color(c);
            self.cr.set_line_width(w.max(1) as f64);
            let _ = self.cr.stroke();
        } else {
            self.cr.new_path();
        }
    }
}

pub fn GetStockObject(id: i32) -> HGDIOBJ {
    -(id as isize) - 1
}
pub fn CreateSolidBrush(color: COLORREF) -> HBRUSH {
    create(Object::Brush(Some(color)))
}
pub fn CreatePen(_style: i32, width: i32, color: COLORREF) -> HPEN {
    create(Object::Pen(Some((color, width))))
}
pub fn DeleteObject(h: HGDIOBJ) -> i32 {
    if h > 0 {
        OBJECTS.with(|v| {
            if let Some(slot) = v.borrow_mut().get_mut(h as usize - 1) {
                *slot = None;
            }
        });
    }
    1
}
/// `height` is the character height in pixels, as for CreateFontW(-height).
pub fn font(height: i32, weight: i32, name: &str) -> HFONT {
    create(Object::Font {
        height,
        weight,
        face: name.into(),
    })
}
pub unsafe fn SelectObject(dc: HDC, h: HGDIOBJ) -> HGDIOBJ {
    let dc = &mut *dc;
    match lookup(h) {
        Some(Object::Pen(_)) => std::mem::replace(&mut dc.pen, h),
        Some(Object::Brush(_)) => std::mem::replace(&mut dc.brush, h),
        Some(Object::Font { .. }) => std::mem::replace(&mut dc.font, h),
        None => 0,
    }
}
pub unsafe fn SetBkMode(_dc: HDC, _mode: i32) -> i32 {
    TRANSPARENT as i32
}
pub unsafe fn SetTextColor(dc: HDC, color: COLORREF) -> COLORREF {
    std::mem::replace(&mut (*dc).text, color)
}
pub unsafe fn MoveToEx(dc: HDC, x: i32, y: i32, _old: *mut POINT) -> i32 {
    (*dc).position = (x as f64, y as f64);
    1
}
pub unsafe fn LineTo(dc: HDC, x: i32, y: i32) -> i32 {
    let dc = &mut *dc;
    dc.cr.move_to(dc.position.0, dc.position.1);
    dc.cr.line_to(x as f64, y as f64);
    dc.outline();
    dc.position = (x as f64, y as f64);
    1
}
unsafe fn points<'a>(p: *const POINT, n: i32) -> &'a [POINT] {
    if p.is_null() || n <= 0 {
        &[]
    } else {
        std::slice::from_raw_parts(p, n as usize)
    }
}
pub unsafe fn Polyline(dc: HDC, p: *const POINT, n: i32) -> i32 {
    let dc = &*dc;
    for (i, pt) in points(p, n).iter().enumerate() {
        if i == 0 {
            dc.cr.move_to(pt.x as f64, pt.y as f64);
        } else {
            dc.cr.line_to(pt.x as f64, pt.y as f64);
        }
    }
    dc.outline();
    1
}
pub unsafe fn Polygon(dc: HDC, p: *const POINT, n: i32) -> i32 {
    let dc = &*dc;
    for (i, pt) in points(p, n).iter().enumerate() {
        if i == 0 {
            dc.cr.move_to(pt.x as f64, pt.y as f64);
        } else {
            dc.cr.line_to(pt.x as f64, pt.y as f64);
        }
    }
    dc.cr.close_path();
    dc.paint();
    1
}
pub unsafe fn Rectangle(dc: HDC, l: i32, t: i32, r: i32, b: i32) -> i32 {
    let dc = &*dc;
    dc.cr
        .rectangle(l as f64, t as f64, (r - l) as f64, (b - t) as f64);
    dc.paint();
    1
}
fn ellipse_path(cr: &cairo::Context, l: i32, t: i32, r: i32, b: i32) {
    let (w, h) = ((r - l).max(1) as f64, (b - t).max(1) as f64);
    cr.save().ok();
    cr.translate(l as f64 + w / 2., t as f64 + h / 2.);
    cr.scale(w / 2., h / 2.);
    cr.arc(0., 0., 1., 0., std::f64::consts::TAU);
    cr.restore().ok();
}
pub unsafe fn Ellipse(dc: HDC, l: i32, t: i32, r: i32, b: i32) -> i32 {
    let dc = &*dc;
    ellipse_path(&dc.cr, l, t, r, b);
    dc.paint();
    1
}
pub unsafe fn RoundRect(dc: HDC, l: i32, t: i32, r: i32, b: i32, w: i32, h: i32) -> i32 {
    let dc = &*dc;
    let (x, y, ww, hh) = (l as f64, t as f64, (r - l) as f64, (b - t) as f64);
    let rad = (w.min(h) as f64 / 2.).min(ww / 2.).min(hh / 2.).max(0.);
    let cr = &dc.cr;
    use std::f64::consts::FRAC_PI_2;
    cr.new_sub_path();
    cr.arc(x + ww - rad, y + rad, rad, -FRAC_PI_2, 0.);
    cr.arc(x + ww - rad, y + hh - rad, rad, 0., FRAC_PI_2);
    cr.arc(x + rad, y + hh - rad, rad, FRAC_PI_2, 2. * FRAC_PI_2);
    cr.arc(x + rad, y + rad, rad, 2. * FRAC_PI_2, 3. * FRAC_PI_2);
    cr.close_path();
    dc.paint();
    1
}
/// Draw a wedge counterclockwise from the first radial to the second,
/// as GDI does in its default arc direction.
#[allow(clippy::too_many_arguments)]
pub unsafe fn Pie(
    dc: HDC,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
) -> i32 {
    let dc = &*dc;
    let (cx, cy) = ((l + r) as f64 / 2., (t + b) as f64 / 2.);
    let (rx, ry) = (
        ((r - l) as f64 / 2.).max(0.5),
        ((b - t) as f64 / 2.).max(0.5),
    );
    let a1 = ((y1 as f64 - cy) / ry).atan2((x1 as f64 - cx) / rx);
    let mut a2 = ((y2 as f64 - cy) / ry).atan2((x2 as f64 - cx) / rx);
    if a2 >= a1 {
        a2 -= std::f64::consts::TAU;
    }
    let cr = &dc.cr;
    cr.save().ok();
    cr.translate(cx, cy);
    cr.scale(rx, ry);
    cr.move_to(0., 0.);
    cr.arc_negative(0., 0., 1., a1, a2);
    cr.close_path();
    cr.restore().ok();
    dc.paint();
    1
}
pub unsafe fn FillRect(dc: HDC, r: *const RECT, brush: HBRUSH) -> i32 {
    let dc = &*dc;
    let r = &*r;
    if let Some(Object::Brush(Some(c))) = lookup(brush) {
        dc.color(c);
        dc.cr.rectangle(
            r.left as f64,
            r.top as f64,
            (r.right - r.left) as f64,
            (r.bottom - r.top) as f64,
        );
        let _ = dc.cr.fill();
    }
    1
}
pub unsafe fn FrameRect(dc: HDC, r: *const RECT, brush: HBRUSH) -> i32 {
    let dc = &*dc;
    let r = &*r;
    if let Some(Object::Brush(Some(c))) = lookup(brush) {
        dc.color(c);
        dc.cr.set_line_width(1.);
        dc.cr.rectangle(
            r.left as f64 + 0.5,
            r.top as f64 + 0.5,
            (r.right - r.left - 1).max(0) as f64,
            (r.bottom - r.top - 1).max(0) as f64,
        );
        let _ = dc.cr.stroke();
    }
    1
}
pub fn description(height: i32, weight: i32, face: &str) -> pango::FontDescription {
    let mut d = pango::FontDescription::new();
    d.set_family(&super::canvas::family(face));
    d.set_weight(if weight >= 600 {
        pango::Weight::Bold
    } else {
        pango::Weight::Normal
    });
    d.set_absolute_size(height.max(1) as f64 * pango::SCALE as f64);
    d
}
pub unsafe fn DrawTextW(dc: HDC, text: *const u16, len: i32, r: *mut RECT, flags: u32) -> i32 {
    let dc = &*dc;
    let r = &*r;
    let mut n = 0usize;
    if len < 0 {
        while *text.add(n) != 0 {
            n += 1;
        }
    } else {
        n = len as usize;
    }
    let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
    let Some(Object::Font {
        height,
        weight,
        face,
    }) = lookup(dc.font)
    else {
        return 0;
    };
    let layout = pangocairo::functions::create_layout(&dc.cr);
    layout.set_font_description(Some(&description(height, weight, &face)));
    layout.set_text(&s);
    let width = (r.right - r.left).max(1);
    layout.set_width(width * pango::SCALE);
    if flags & DT_END_ELLIPSIS != 0 {
        layout.set_ellipsize(pango::EllipsizeMode::End);
    }
    if flags & DT_CENTER != 0 {
        layout.set_alignment(pango::Alignment::Center);
    }
    let (_, h) = layout.pixel_size();
    let y = if flags & DT_VCENTER != 0 {
        r.top + ((r.bottom - r.top) - h) / 2
    } else {
        r.top
    };
    dc.color(dc.text);
    dc.cr.move_to(r.left as f64, y as f64);
    pangocairo::functions::show_layout(&dc.cr, &layout);
    h
}
