//! Page layout shared by the native preview, printing and the PDF writer.
//! All distances in this module are 1/216 inch (three pixels per point).
use super::*;
use files::Result;
use layout::{Columns, Picture};
use odt::{Block, Font, Leading, Paragraph, Table};
use std::collections::HashMap;
#[cfg(windows)]
use windows_sys::Win32::{
    Graphics::GdiPlus::{
        GdipCreateFromHDC, GdipDeleteGraphics, GdipDisposeImage, GdipDrawImageRectI,
        GdipGetImageHeight, GdipGetImageWidth, GdipLoadImageFromStream, GdiplusShutdown,
        GdiplusStartup, GdiplusStartupInput, GpImage,
    },
    UI::Shell::SHCreateMemStream,
};
// Linux draws pages with Cairo and Pango, and decodes pictures with GdkPixbuf.
#[cfg(not(windows))]
pub use crate::linux::canvas::{draw_embedded, picture, raster_image, Canvas};
pub const W: i32 = 1836;
pub const H: i32 = 2376;
// GDI uses a DWORD-aligned stride for 24-bit DIBs. Keep the page width
// divisible by four so the PDF writer can consume the same pixel buffer.
#[derive(Clone, Copy, PartialEq)]
struct Area {
    w: i32,
    h: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
impl From<layout::Paper> for Area {
    fn from(p: layout::Paper) -> Self {
        let w = (px(p.width).clamp(432, 4608) + 2) & !3;
        let h = px(p.height).clamp(432, 4608);
        let inset = |n, total| px(n).clamp(0, (total - 240) / 2);
        Self {
            w,
            h,
            left: inset(p.left, w),
            right: w - inset(p.right, w),
            top: inset(p.top, h),
            bottom: h - inset(p.bottom, h),
        }
    }
}
impl Default for Area {
    fn default() -> Self {
        layout::Paper::default().into()
    }
}
pub struct Sheet {
    pub size: (i32, i32),
    ops: Page,
}
impl Sheet {
    fn new(a: Area) -> Self {
        Self {
            size: (a.w, a.h),
            ops: vec![],
        }
    }
}
impl std::ops::Deref for Sheet {
    type Target = Page;
    fn deref(&self) -> &Page {
        &self.ops
    }
}
impl std::ops::DerefMut for Sheet {
    fn deref_mut(&mut self) -> &mut Page {
        &mut self.ops
    }
}
impl<'a> IntoIterator for &'a Sheet {
    type Item = &'a Op;
    type IntoIter = std::slice::Iter<'a, Op>;
    fn into_iter(self) -> Self::IntoIter {
        self.ops.iter()
    }
}
fn px(t: i32) -> i32 {
    (t.clamp(-31000, 31000) * 3) / 20
}

#[cfg(windows)]
struct Image {
    image: *mut GpImage,
    stream: *mut std::ffi::c_void,
    token: usize,
}
#[cfg(windows)]
impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            if !self.image.is_null() {
                GdipDisposeImage(self.image);
            }
            if !self.stream.is_null() {
                // IUnknown::Release is slot 2 in every COM interface vtable.
                let vt = *(self.stream as *const *const *const std::ffi::c_void);
                let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
                    std::mem::transmute(*vt.add(2));
                release(self.stream);
            }
            GdiplusShutdown(self.token);
        }
    }
}
#[cfg(windows)]
impl Image {
    fn read(data: &[u8]) -> Result<(Self, u32, u32)> {
        unsafe {
            let mut token = 0;
            let input = GdiplusStartupInput {
                GdiplusVersion: 1,
                SuppressExternalCodecs: 1,
                ..zeroed()
            };
            if GdiplusStartup(&mut token, &input, null_mut()) != 0 {
                return Err("Windows imaging could not start.".into());
            }
            let mut img = Image {
                image: null_mut(),
                stream: SHCreateMemStream(data.as_ptr(), data.len() as _),
                token,
            };
            if img.stream.is_null() || GdipLoadImageFromStream(img.stream, &mut img.image) != 0 {
                return Err("Cannot decode the embedded picture.".into());
            }
            let (mut w, mut h) = (0, 0);
            GdipGetImageWidth(img.image, &mut w);
            GdipGetImageHeight(img.image, &mut h);
            // Metafiles use logical units. raster_image caps the actual
            // destination bitmap before asking GDI+ to draw the vector.
            let vector = data.starts_with(&[0xd7, 0xcd, 0xc6, 0x9a]) && w <= 65535 && h <= 65535;
            if w == 0 || h == 0 || !vector && w as u64 * h as u64 > 50_000_000 {
                return Err("Invalid picture or picture exceeds 50 megapixels.".into());
            }
            Ok((img, w, h))
        }
    }
}
/// Apply a source rectangle before rotation, so Rich Edit and the page
/// compositor see the same pixels. Keep the untouched package for saving.
#[cfg(windows)]
pub fn raster_image(data: &[u8], crop: [f32; 4], degrees: f32) -> Result<Vec<u8>> {
    use windows_sys::Win32::Graphics::GdiPlus::{
        GdipDrawImageRectRect, GdipRotateWorldTransform, GdipTranslateWorldTransform,
        MatrixOrderPrepend, UnitPixel,
    };
    let (img, w, h) = Image::read(data)?;
    let [left, top, right, bottom] = crop;
    if !crop.iter().all(|v| v.is_finite() && v.abs() < 10.)
        || left + right >= 1.
        || top + bottom >= 1.
    {
        return Err("Invalid crop".into());
    }
    let (w, h) = (w as f32, h as f32);
    let (sw, sh) = (w * (1. - left - right), h * (1. - top - bottom));
    let scale = (2048. / sw.max(sh)).min(1.);
    let (dw, dh) = (sw * scale, sh * scale);
    let (s, c) = degrees.to_radians().sin_cos();
    let width = (dw * c.abs() + dh * s.abs()).ceil().max(1.) as i32;
    let height = (dh * c.abs() + dw * s.abs()).ceil().max(1.) as i32;
    let mut drawn = false;
    let bytes = unsafe {
        raster::png(width, height, |dc| {
            let mut g = null_mut();
            if GdipCreateFromHDC(dc, &mut g) != 0 {
                return;
            }
            GdipTranslateWorldTransform(
                g,
                width as f32 / 2.,
                height as f32 / 2.,
                MatrixOrderPrepend,
            );
            GdipRotateWorldTransform(g, degrees, MatrixOrderPrepend);
            drawn = GdipDrawImageRectRect(
                g,
                img.image,
                -dw / 2.,
                -dh / 2.,
                dw,
                dh,
                w * left,
                h * top,
                sw,
                sh,
                UnitPixel,
                null(),
                0,
                null_mut(),
            ) == 0;
            GdipDeleteGraphics(g);
        })?
    };
    if !drawn {
        return Err("Cannot transform image".into());
    }
    Ok(bytes)
}

/// Draws a picture, keeping the last few decoded so a page that is
/// scrolled or edited does not decode them again.
#[cfg(windows)]
pub unsafe fn draw_picture(dc: HDC, data: &std::sync::Arc<[u8]>, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
    thread_local! {
        static DECODED: std::cell::RefCell<Vec<(std::sync::Arc<[u8]>, Image)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    DECODED.with(|cache| {
        let mut cache = cache.borrow_mut();
        let i = match cache.iter().position(|(d, _)| std::sync::Arc::ptr_eq(d, data)) {
            Some(i) => i,
            None => {
                let (img, _, _) = Image::read(data)?;
                if cache.len() >= 12 {
                    cache.remove(0);
                }
                cache.push((data.clone(), img));
                cache.len() - 1
            }
        };
        let mut g = null_mut();
        if GdipCreateFromHDC(dc, &mut g) != 0 {
            return Err("Cannot draw picture".into());
        }
        let status = GdipDrawImageRectI(g, cache[i].1.image, x, y, w, h);
        GdipDeleteGraphics(g);
        if status != 0 {
            return Err("Could not draw the picture.".into());
        }
        Ok(())
    })
}
/// A picture as a packed bitmap at most 1600 pixels across, for Rich Edit
/// versions that show no PNG or JPEG pictures.
#[cfg(windows)]
pub fn dib_picture(data: &[u8]) -> Result<Vec<u8>> {
    let (img, w, h) = Image::read(data)?;
    let scale = (1600. / w.max(h) as f32).min(1.);
    let (dw, dh) = (((w as f32 * scale).round() as i32).max(1), ((h as f32 * scale).round() as i32).max(1));
    let mut drawn = false;
    let bytes = unsafe {
        raster::dib(dw, dh, |dc| {
            let mut g = null_mut();
            if GdipCreateFromHDC(dc, &mut g) == 0 {
                drawn = GdipDrawImageRectI(g, img.image, 0, 0, dw, dh) == 0;
                GdipDeleteGraphics(g);
            }
        })?
    };
    if !drawn {
        return Err("Cannot convert the picture.".into());
    }
    Ok(bytes)
}
#[cfg(windows)]
pub unsafe fn draw_embedded(dc: HDC, data: &[u8], x: i32, y: i32, w: i32, h: i32) -> Result<()> {
    let (img, _, _) = Image::read(data)?;
    let mut g = null_mut();
    if GdipCreateFromHDC(dc, &mut g) != 0 {
        return Err("Cannot draw picture".into());
    }
    let status = GdipDrawImageRectI(g, img.image, x, y, w, h);
    GdipDeleteGraphics(g);
    if status != 0 {
        return Err("Could not draw embedded picture.".into());
    }
    Ok(())
}
#[cfg(windows)]
pub fn picture(data: Vec<u8>, right: bool) -> Result<Picture> {
    if !layout::supported(&data) {
        return Err("Select a PNG or JPEG picture.".into());
    }
    let (_, w, h) = Image::read(&data)?;
    let width = 2700
        .min((w * 15) as i32)
        .min((4500. * w as f64 / h as f64) as i32)
        .max(60);
    Ok(Picture {
        data: data.into(),
        right,
        width,
        height: ((width as f64 * h as f64 / w as f64) as i32).clamp(60, 31000),
        y: 0,
        at: None,
    })
}
#[cfg(windows)]
pub struct Canvas {
    size: (i32, i32),
    pub dc: HDC,
    bmp: HBITMAP,
    previous: HGDIOBJ,
    original: HFONT,
    fonts: HashMap<Font, HFONT>,
    pub(super) bits: *mut u8,
}
#[cfg(windows)]
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.original);
            for f in self.fonts.values() {
                DeleteObject(*f);
            }
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}
#[cfg(windows)]
impl Canvas {
    pub fn new() -> Result<Self> {
        Self::for_page(W, H)
    }
    fn for_page(w: i32, h: i32) -> Result<Self> {
        unsafe {
            let mut info: BITMAPINFO = zeroed();
            let b = &mut info.bmiHeader;
            b.biSize = size_of::<BITMAPINFOHEADER>() as _;
            b.biWidth = w;
            b.biHeight = -h;
            b.biPlanes = 1;
            b.biBitCount = 24;
            let dc = CreateCompatibleDC(null_mut());
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if dc.is_null() || bmp.is_null() {
                DeleteDC(dc);
                DeleteObject(bmp);
                return Err("Insufficient memory for page rendering.".into());
            }
            let previous = SelectObject(dc, bmp);
            let original = GetCurrentObject(dc, OBJ_FONT as _);
            SetBkMode(dc, TRANSPARENT as _);
            Ok(Self {
                dc,
                bmp,
                size: (w, h),
                previous,
                original,
                fonts: HashMap::new(),
                bits: bits.cast(),
            })
        }
    }
    fn select(&mut self, f: &Font) {
        unsafe {
            if self.fonts.len() >= 512 && !self.fonts.contains_key(f) {
                SelectObject(self.dc, self.original);
                for (_, h) in self.fonts.drain() {
                    DeleteObject(h);
                }
            }
            let h = self.fonts.entry(f.clone()).or_insert_with(|| {
                CreateFontW(
                    -px(f.size).clamp(6, 480),
                    0,
                    0,
                    0,
                    if f.effects & 1 != 0 { 700 } else { 400 },
                    (f.effects >> 1) & 1,
                    (f.effects >> 2) & 1,
                    (f.effects >> 3) & 1,
                    DEFAULT_CHARSET as _,
                    0,
                    0,
                    ANTIALIASED_QUALITY as _,
                    0,
                    wide(if f.face == "Noto Sans" {
                        "Segoe UI"
                    } else {
                        &f.face
                    })
                    .as_ptr(),
                )
            });
            SelectObject(self.dc, *h);
        }
    }
    fn measure(&mut self, font: &Font, text: &str) -> (i32, i32) {
        self.select(font);
        unsafe {
            let u = wide(text);
            let mut size = zeroed();
            GetTextExtentPoint32W(self.dc, u.as_ptr(), (u.len() - 1) as _, &mut size);
            (
                size.cx,
                if font.face == "Noto Sans" {
                    size.cy.max(px(font.size) * 136 / 100)
                } else {
                    size.cy.max(6)
                },
            )
        }
    }
    pub fn render(&mut self, page: &Sheet) -> Result<()> {
        if self.size != page.size {
            *self = Self::for_page(page.size.0, page.size.1)?;
        }
        self.render_ops(page)
    }
    pub fn render_ops(&mut self, page: &Page) -> Result<()> {
        unsafe {
            PatBlt(self.dc, 0, 0, self.size.0, self.size.1, WHITENESS);
            for op in page {
                match &op.kind {
                    Kind::Text(f, s) => {
                        self.select(f);
                        SetTextColor(self.dc, rgb(f.color.unwrap_or(0x172335)));
                        if let Some(c) = f.back {
                            SetBkMode(self.dc, OPAQUE as _);
                            SetBkColor(self.dc, rgb(c));
                        }
                        let u = wide(s);
                        TextOutW(self.dc, op.x, op.y, u.as_ptr(), (u.len() - 1) as _);
                        SetBkMode(self.dc, TRANSPARENT as _);
                    }
                    Kind::Shape(s) => {
                        let pen = s
                            .outline
                            .or_else(|| s.connector.then_some(0))
                            .map(|v| CreatePen(PS_SOLID, 3, rgb(v)));
                        let brush = s.fill.map(|v| CreateSolidBrush(rgb(v)));
                        let old_pen =
                            SelectObject(self.dc, pen.unwrap_or_else(|| GetStockObject(NULL_PEN)));
                        let old_brush = SelectObject(
                            self.dc,
                            brush.unwrap_or_else(|| GetStockObject(NULL_BRUSH)),
                        );
                        let (x, y, r, b) = (op.x, op.y, op.x + op.w, op.y + op.h);
                        if s.connector {
                            MoveToEx(self.dc, x, y, null_mut());
                            LineTo(self.dc, r, b);
                        } else if s.ellipse {
                            Ellipse(self.dc, x, y, r, b);
                        } else if s.rounded {
                            RoundRect(self.dc, x, y, r, b, 16, 16);
                        } else {
                            Rectangle(self.dc, x, y, r, b);
                        }
                        SelectObject(self.dc, old_pen);
                        SelectObject(self.dc, old_brush);
                        if let Some(obj) = pen {
                            DeleteObject(obj);
                        }
                        if let Some(obj) = brush {
                            DeleteObject(obj);
                        }
                    }
                    Kind::Rule => {
                        let rect = RECT {
                            left: op.x,
                            top: op.y,
                            right: op.x + op.w,
                            bottom: op.y + op.h,
                        };
                        FillRect(self.dc, &rect, GetStockObject(BLACK_BRUSH));
                    }
                    Kind::Fill(color) => {
                        let brush = CreateSolidBrush(rgb(*color));
                        FillRect(
                            self.dc,
                            &RECT {
                                left: op.x,
                                top: op.y,
                                right: op.x + op.w,
                                bottom: op.y + op.h,
                            },
                            brush,
                        );
                        DeleteObject(brush);
                    }
                    Kind::Border(value) => {
                        let brush = CreateSolidBrush(rgb(*value));
                        let rect = RECT {
                            left: op.x,
                            top: op.y,
                            right: op.x + op.w,
                            bottom: op.y + op.h,
                        };
                        FrameRect(self.dc, &rect, brush);
                        if op.h > 3 {
                            FrameRect(
                                self.dc,
                                &RECT {
                                    left: op.x + 1,
                                    top: op.y + 1,
                                    right: rect.right - 1,
                                    bottom: rect.bottom - 1,
                                },
                                brush,
                            );
                        }
                        DeleteObject(brush);
                    }
                    Kind::Image(p) => {
                        draw_embedded(self.dc, &p.data, op.x, op.y, op.w, op.h)?;
                    }
                }
            }
            GdiFlush();
            Ok(())
        }
    }
    pub fn pixels(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.bits, (self.size.0 * self.size.1 * 3) as usize) }
    }
}

pub enum Kind {
    Shape(layout::Drawing),
    Text(Font, String),
    Rule,
    Border(u32),
    Fill(u32),
    Image(Picture),
}
pub struct Op {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub kind: Kind,
}
pub type Page = Vec<Op>;
struct Band {
    split_picture: bool,
    ops: Page,
    h: i32,
    keep_next: bool,
}
#[derive(Default)]
struct Flow {
    area: Area,
    list: u16,
    ordinal: usize,
    bands: Vec<Band>,
    y: i32,
    left: (i32, i32),
    right: (i32, i32),
}
impl Flow {
    fn push(&mut self, h: i32, ops: Page) {
        self.bands.push(Band {
            split_picture: false,
            ops,
            h,
            keep_next: false,
        });
        self.y += h;
    }
    fn clear(&mut self) {
        let extra = self.left.1.max(self.right.1) - self.y;
        if extra > 0 {
            self.push(extra, vec![])
        }
        self.left = (0, 0);
        self.right = (0, 0);
    }
    fn paragraph(&mut self, c: &mut Canvas, p: &Paragraph, width: i32) -> Result<()> {
        if let Some(t) = &p.extra.nested {
            return self.table(c, t, width);
        }
        let l = &p.layout;
        let mut before = px(l.before).max(0);
        let mut trailing = vec![];
        for (idx, pic) in p.extra.images.iter().enumerate() {
            if layout::trails(p, idx) {
                trailing.push(pic);
                continue;
            }
            if self.y < self.left.1.max(self.right.1) {
                self.clear();
            }
            let max_h = self.area.bottom - self.area.top - 60;
            let w = px(pic.width)
                .min(width)
                .min(max_h * pic.width / pic.height.max(1))
                .max(1);
            let h = (w * pic.height / pic.width.max(1)).clamp(1, max_h);
            if let Some(&(x, y)) = p.extra.placement.offsets.get(idx) {
                let x = px(x).clamp(0, width - w);
                let y = px(y).max(0);
                self.push(
                    0,
                    vec![Op {
                        x,
                        y,
                        w,
                        h,
                        kind: Kind::Image(pic.clone()),
                    }],
                );
                if x == 0 {
                    self.left = (w + 10, self.y + y + h)
                } else if x + w >= width * 3 / 4 {
                    self.right = (width - x + 10, self.y + y + h)
                }
                continue;
            }
            if w > width * 3 / 5 || (p.extra.placement.inline && p.runs.is_empty()) {
                self.push(
                    h + 16,
                    vec![Op {
                        x: if pic.right || l.align == 2 {
                            width - w
                        } else if l.align == 3 || p.extra.placement.split_picture {
                            (width - w) / 2
                        } else {
                            0
                        },
                        y: 0,
                        w,
                        h,
                        kind: Kind::Image(pic.clone()),
                    }],
                );
                continue;
            }
            let y = px(pic.y).clamp(0, self.area.bottom - self.area.top - h - 20);
            let x = if pic.right { width - w } else { 0 };
            let stop = (w + 24, self.y + y + h + 18);
            if pic.right {
                self.right = stop
            } else {
                self.left = stop
            }
            self.push(
                0,
                vec![Op {
                    x,
                    y,
                    w,
                    h,
                    kind: Kind::Image(pic.clone()),
                }],
            );
        }
        let mut words = vec![];
        if self.list != l.list {
            self.ordinal = 0;
            self.list = l.list;
        }
        if l.list != 0 {
            self.ordinal = if l.list_start != 0 {
                l.list_start as usize
            } else {
                self.ordinal + 1
            };
            words.push((
                p.runs.first().map(|r| r.0.clone()).unwrap_or_default(),
                crate::tools::list_label(l.list, self.ordinal),
            ));
        }
        for (f, s) in &p.runs {
            let mut f = f.clone();
            if f.effects & (edit::SUPERSCRIPT | edit::SUBSCRIPT) != 0 {
                f.size = f.size * 2 / 3;
            }
            let mut word = String::new();
            for ch in s.chars() {
                if matches!(ch, '\t' | '\u{b}' | '\n') {
                    if !word.is_empty() {
                        words.push((f.clone(), std::mem::take(&mut word)))
                    }
                    words.push((f.clone(), ch.to_string()));
                } else {
                    word.push(ch);
                    if ch == ' ' || word.len() >= 512 {
                        words.push((f.clone(), std::mem::take(&mut word)))
                    }
                }
            }
            if !word.is_empty() {
                words.push((f.clone(), word))
            }
            if words.len() > 150_000 {
                return Err("Paragraph too large for pagination.".into());
            }
        }
        if words.is_empty()
            && !p.extra.images.is_empty()
            && l.rule == 0
            && self.left.1 <= self.y
            && self.right.1 <= self.y
        {
            return Ok(());
        }
        let mut first = true;
        let mut words = std::collections::VecDeque::from(words);
        loop {
            let left = if self.left.1 > self.y { self.left.0 } else { 0 };
            let right = if self.right.1 > self.y {
                self.right.0
            } else {
                0
            };
            let x = left
                + (px(l.left) + if first { px(l.first) } else { 0 })
                    .clamp(0, (width - left - right - 48).max(0));
            let available = (width - right - x - px(l.right).max(0)).max(12);
            let mut used = 0;
            let mut line = vec![];
            let mut height = 0;
            while let Some((font, mut s)) = words.pop_front() {
                if s == "\u{b}" || s == "\n" {
                    break;
                }
                if s == "\t" {
                    let tab = l.tabs.iter().find(|t| px(t.position) > used);
                    let stop = tab.map_or((used / 108 + 1) * 108, |t| px(t.position));
                    let align = tab.map_or(odt::TabAlign::Left, |t| t.align);
                    let mut offset = 0;
                    if matches!(align, odt::TabAlign::Center | odt::TabAlign::Right) {
                        for (f, part) in words
                            .iter()
                            .take_while(|(_, s)| !matches!(s.as_str(), "\t" | "\u{b}" | "\n"))
                        {
                            offset += c.measure(f, part).0;
                            if offset >= available {
                                break;
                            }
                        }
                        if align == odt::TabAlign::Center {
                            offset /= 2;
                        }
                    }
                    used = (stop.min(available) - offset).max(used).min(available - 1);
                    continue;
                }
                let (mut w, h) = c.measure(&font, &s);
                if p.extra.placement.tracking != 0 {
                    w = (w
                        + (p.extra.placement.tracking * 3 * s.chars().count().min(10000) as i32)
                            / 20)
                        .max(1);
                }
                if w + used > available && !line.is_empty() {
                    words.push_front((font, s));
                    break;
                }
                if w + used > available {
                    let mut end = 0;
                    for (idx, ch) in s.char_indices() {
                        if idx > 0
                            && c.measure(&font, &s[..idx + ch.len_utf8()]).0 > available - used
                        {
                            break;
                        }
                        end = idx + ch.len_utf8();
                    }
                    if end < s.len() {
                        words.push_front((font.clone(), s.split_off(end)));
                        w = c.measure(&font, &s).0;
                    }
                }
                height = height.max(h);
                line.push(Op {
                    x: x + used,
                    y: 0,
                    w,
                    h,
                    kind: Kind::Text(font, s),
                });
                used += w;
                if first && l.list != 0 && line.len() == 1 && l.first < 0 {
                    used = used.max((-px(l.first)).min(available));
                }
            }
            if height == 0 {
                height = if p.extra.placement.empty_size > 0 {
                    px(p.extra.placement.empty_size) * 7 / 6
                } else {
                    42
                }
            }
            let offset = match l.align {
                2 => available - used,
                3 => (available - used) / 2,
                _ => 0,
            }
            .max(0);
            let justify =
                l.align == 4 && !words.is_empty() && line.len() > 1 && used > available * 2 / 3;
            let gaps = line.len().saturating_sub(1).max(1);
            for (idx, op) in line.iter_mut().enumerate() {
                op.x += offset;
                if justify {
                    op.x += ((available - used).max(0) as usize * idx / gaps) as i32;
                }
                op.y = before + height - op.h;
                if let Kind::Text(f, _) = &op.kind {
                    if f.effects & edit::SUPERSCRIPT != 0 {
                        op.y = before;
                    } else if f.effects & edit::SUBSCRIPT != 0 {
                        op.y += op.h / 4;
                    }
                }
            }
            let leading = match p.extra.placement.leading.unwrap_or(l.leading) {
                Leading::Multiple(n) => (height * n + 120) / 240,
                Leading::Minimum(t) => px(t).max(height),
                Leading::Exact(t) => px(t),
                Leading::Single => height,
            }
            .clamp(6, 1500);
            let last = words.is_empty();
            if first && l.rule & 1 != 0 {
                line.push(Op {
                    x,
                    y: before,
                    w: available,
                    h: 2,
                    kind: Kind::Rule,
                });
            }
            if last && l.rule & 2 != 0 {
                line.push(Op {
                    x,
                    y: before + leading,
                    w: available,
                    h: 2,
                    kind: Kind::Rule,
                });
            }
            self.push(
                before + leading + if last { px(l.after).max(0) } else { 0 },
                line,
            );
            if last {
                self.bands.last_mut().unwrap().keep_next = p
                    .runs
                    .first()
                    .is_some_and(|r| r.0.effects & 1 != 0 && r.0.size >= 260);
                break;
            }
            first = false;
            before = 0;
        }
        for pic in trailing {
            let w = px(pic.width).clamp(1, width);
            let h = (w * pic.height / pic.width.max(1)).clamp(1, self.area.bottom - self.area.top);
            self.push(
                h,
                vec![Op {
                    x: 0,
                    y: 0,
                    w,
                    h,
                    kind: Kind::Image(pic.clone()),
                }],
            );
        }
        Ok(())
    }
    fn table(&mut self, c: &mut Canvas, t: &Table, width: i32) -> Result<()> {
        self.clear();
        let mut spanning = HashMap::<usize, (usize, i32)>::new();
        for (row_index, row) in t.rows.iter().enumerate() {
            if row.is_empty() {
                continue;
            }
            let Some(meta) = row[0].first().map(|p| &p.extra.placement) else {
                continue;
            };
            let width0 = width;
            let width = if meta.table_width > 0 {
                px(meta.table_width).clamp(1, width)
            } else {
                width
            };
            let origin = if meta.centered_table {
                (width0 - width) / 2
            } else {
                0
            };
            let weights: Vec<_> = row
                .iter()
                .map(|cell| cell.first().map_or(0, |p| p.extra.placement.cell_width))
                .collect();
            let mut cols = if weights.iter().all(|&w| w > 0) {
                Table {
                    rows: vec![],
                    widths: weights,
                }
                .columns(row.len(), width.max(1) as _)
            } else {
                t.columns(row.len(), width.max(1) as _)
            };
            // ODF retains covered cells as placeholders in the grid.
            for (i, cell) in row.iter().enumerate() {
                if cols[i] == 0 {
                    continue;
                }
                let span = cell.first().map_or(0, |p| p.extra.placement.span);
                for j in i + 1..(i + 1 + span).min(cols.len()) {
                    cols[i] += std::mem::take(&mut cols[j]);
                }
            }
            let mut lines = Vec::new();
            let mut x = origin;
            let mut split_picture = false;
            let mut height = px(meta.row_height).max(8);
            for (column, (cell, &w)) in row.iter().zip(&cols).enumerate() {
                if w == 0 {
                    continue;
                }
                let mut inner = Flow {
                    area: self.area,
                    ..Default::default()
                };
                let padding = cell.first().and_then(|p| p.extra.placement.padding).map(px);
                let inset = (w as i32 / 8).min(padding.unwrap_or(12).clamp(0, 100));
                let inner_width = (w as i32 - 2 * inset).max(1);
                for p in cell {
                    split_picture |= p.extra.placement.split_picture;
                    inner.paragraph(c, p, inner_width)?;
                }
                inner.clear();
                let mut y = padding.unwrap_or(0).clamp(0, 100);
                let merge = cell.first().map_or(0, |p| p.extra.placement.vertical_merge);
                let mut need = inner.y + 2 * y;
                if merge == 1 {
                    let span = t.rows[row_index + 1..]
                        .iter()
                        .take_while(|r| {
                            r.get(column)
                                .and_then(|c| c.first())
                                .is_some_and(|p| p.extra.placement.vertical_merge < 0)
                        })
                        .count();
                    if span > 0 {
                        spanning.insert(column, (row_index + span, self.y + need));
                        need = 0;
                    }
                } else if merge < 0 {
                    if let Some(&(last, bottom)) = spanning.get(&column) {
                        need = if last == row_index {
                            (bottom - self.y).max(0)
                        } else {
                            0
                        };
                    }
                }
                if !meta.exact || meta.row_height <= 0 {
                    height = height.max(need);
                }
                for band in inner.bands {
                    split_picture |= band.split_picture;
                    for mut op in band.ops {
                        op.x += x + inset;
                        op.y += y;
                        lines.push(op);
                    }
                    y += band.h;
                }
                x += w as i32;
            }
            // Include the top and bottom border in the minimum row size.
            if !meta.exact
                && meta.table_width > 0
                && !meta.no_border
                && meta.padding.is_none()
                && meta.row_height == 0
            {
                height += 4;
            }
            let mut x = origin;
            let mut fills = vec![];
            for (cell, w) in row.iter().zip(cols) {
                if w == 0 {
                    continue;
                }
                if let Some(fill) = cell.first().and_then(|p| p.layout.cell_fill) {
                    fills.push(Op {
                        x,
                        y: 0,
                        w: w as i32,
                        h: height,
                        kind: Kind::Fill(fill),
                    });
                }
                if cell.first().is_some_and(|p| {
                    p.extra.placement.no_border || p.extra.placement.vertical_merge != 0
                }) {
                    x += w as i32;
                    continue;
                }
                lines.push(Op {
                    x,
                    y: 0,
                    w: w as i32,
                    h: height,
                    kind: Kind::Border(
                        cell.first()
                            .and_then(|p| p.extra.placement.border)
                            .unwrap_or(0x7995bc),
                    ),
                });
                x += w as i32;
            }
            fills.extend(lines);
            let keep = meta.exact
                && row_index + 1 < t.rows.len()
                && fills
                    .iter()
                    .all(|o| matches!(o.kind, Kind::Fill(_) | Kind::Border(_)));
            self.push(height, fills);
            let band = self.bands.last_mut().unwrap();
            band.keep_next = keep;
            band.split_picture = split_picture;
        }
        Ok(())
    }
}

// A saved ODF boundary is a hint. Compensate for small differences
// in line metrics, but let larger changes reflow normally.
fn fit_lines(flow: &mut Flow, available: i32, cols: usize) {
    let target = available * cols as i32 - (cols as i32 - 1) * 40;
    if flow.bands.iter().any(|b| {
        b.h > available * 3 / 4 && b.ops.iter().any(|op| matches!(op.kind, Kind::Image(_)))
    }) || target <= 0
        || flow.y <= target
        || flow.y > target * (if cols > 1 { 126 } else { 112 }) / 100
    {
        return;
    }
    scale_bands(flow, flow.y, target);
}

fn scale_bands(flow: &mut Flow, source: i32, target: i32) {
    let scale = |v: i32| {
        if v > source {
            target + (v - source)
        } else {
            ((v as i64 * target as i64 + (source / 2) as i64) / source as i64) as i32
        }
    };
    flow.y = scale(flow.y);
    let mut at = 0;
    for band in &mut flow.bands {
        for op in &mut band.ops {
            let adjust = at + op.y < source;
            let bottom = scale(at + op.y + op.h);
            let y = scale(at + op.y);
            op.y = y - scale(at);
            op.h = (bottom - y).max(1);
            match &mut op.kind {
                Kind::Image(_) if adjust => {
                    let w = ((op.w as i64 * target as i64) / source as i64).max(1) as i32;
                    if band.split_picture {
                        op.x += (op.w - w) / 2;
                    }
                    op.w = w;
                }
                Kind::Text(f, _) if adjust && source * 100 > target * 105 => {
                    f.size = scale(f.size).max(20)
                }
                _ => {}
            }
        }
        let end = at + band.h;
        band.h = scale(end) - scale(at);
        at = end;
    }
}
fn spread(
    pages: &mut Vec<Sheet>,
    area: Area,
    top: &mut i32,
    section: Columns,
    bands: Vec<Band>,
    width: i32,
    gap: i32,
) -> Result<()> {
    let mut bands = std::collections::VecDeque::from(bands);
    while !bands.is_empty() {
        if pages.len() > 500 {
            return Err("The page limit for preview and export is 500 pages.".into());
        }
        let available = area.bottom - *top;
        let target = if section.count > 1 {
            let total = bands.iter().map(|b| b.h as i64).sum::<i64>();
            ((total / section.count as i64 + 20).min(available as i64)) as i32
        } else {
            available
        };
        let mut deepest = *top;
        for col in 0..section.count {
            let x = area.left + col as i32 * (width + gap);
            let mut y = *top;
            let mut float_end = y;
            while !bands.is_empty() {
                let pair = bands.get(1).map_or(0, |b| b.h);
                let band = bands.front_mut().unwrap();
                let extent = band
                    .ops
                    .iter()
                    .filter(|op| matches!(op.kind, Kind::Image(_)))
                    .map(|op| op.y + op.h)
                    .max()
                    .unwrap_or(0);
                if y > *top && y >= float_end && col + 1 < section.count && y - *top >= target {
                    break;
                }
                if band.keep_next
                    && band.h + pair <= area.bottom - *top
                    && y > *top
                    && (y + band.h + pair >= area.bottom
                        || col + 1 < section.count && y + band.h - *top >= target)
                {
                    break;
                }
                if y + extent > area.bottom && extent > band.h && y != area.top {
                    break;
                }
                if band.h > area.bottom - y {
                    let splittable = (band.h > area.bottom - area.top
                        && (band.h > (area.bottom - area.top) * 13 / 10
                            || y - *top < (area.bottom - area.top) / 12
                            || y - *top > (area.bottom - area.top) / 4))
                        || (band.h > (area.bottom - area.top) / 2
                            && band.h < (area.bottom - area.top) * 9 / 10
                            && band
                                .ops
                                .iter()
                                .any(|o| matches!(o.kind, Kind::Border(_) | Kind::Fill(_))));
                    if y != area.top && !(splittable && area.bottom - y > 250) {
                        break;
                    }
                    // Split oversized rows at a safe line boundary. Carry borders and
                    // remaining operations to the next column instead of dropping the row.
                    let mut cut = area.bottom - y;
                    // A floating picture at a saved row break can straddle
                    // the page edge. Keep both halves, without modifying the
                    // image in the editable document.
                    if band.split_picture {
                        let mut tails = vec![];
                        for op in &mut band.ops {
                            if let Kind::Image(pic) = &mut op.kind {
                                let first = cut - op.y;
                                if first < 12 || op.h - first < 12 {
                                    continue;
                                }
                                let fraction = first as f32 / op.h as f32;
                                if let (Ok(upper), Ok(lower)) = (
                                    raster_image(&pic.data, [0., 0., 0., 1. - fraction], 0.),
                                    raster_image(&pic.data, [0., fraction, 0., 0.], 0.),
                                ) {
                                    let mut tail = pic.clone();
                                    tail.data = lower.into();
                                    pic.data = upper.into();
                                    tails.push(Op {
                                        x: op.x,
                                        y: cut,
                                        w: op.w,
                                        h: op.h - first,
                                        kind: Kind::Image(tail),
                                    });
                                    op.h = first;
                                }
                            }
                        }
                        band.ops.extend(tails);
                    }
                    for _ in 0..32 {
                        let next = band
                            .ops
                            .iter()
                            .filter(|o| {
                                !matches!(o.kind, Kind::Border(_) | Kind::Fill(_))
                                    && o.y < cut
                                    && o.y + o.h > cut
                            })
                            .map(|o| o.y)
                            .min()
                            .unwrap_or(cut);
                        if next == cut {
                            break;
                        }
                        cut = next;
                    }
                    if cut <= 0 {
                        if y != area.top {
                            break;
                        }
                        return Err("A table object is too tall for the page.".into());
                    }
                    let mut rest = vec![];
                    for mut op in band.ops.drain(..) {
                        if op.y >= cut {
                            op.y -= cut;
                            rest.push(op);
                            continue;
                        }
                        if matches!(op.kind, Kind::Border(_) | Kind::Fill(_)) && op.y + op.h > cut {
                            rest.push(Op {
                                x: op.x,
                                y: 0,
                                w: op.w,
                                h: op.y + op.h - cut,
                                kind: match op.kind {
                                    Kind::Fill(color) => Kind::Fill(color),
                                    Kind::Border(value) => Kind::Border(value),
                                    _ => unreachable!(),
                                },
                            });
                            op.h = cut - op.y;
                        }
                        op.x += x;
                        op.y += y;
                        pages.last_mut().unwrap().push(op);
                    }
                    band.h -= cut;
                    band.ops = rest;
                    deepest = area.bottom;
                    break;
                }
                let band = bands.pop_front().unwrap();
                float_end = float_end.max(y + extent);
                for mut op in band.ops {
                    op.x += x;
                    op.y += y;
                    pages.last_mut().unwrap().push(op);
                }
                y += band.h;
                deepest = deepest.max(y.max(float_end));
            }
        }
        if bands.is_empty() {
            *top = deepest;
        } else {
            pages.push(Sheet::new(area));
            *top = area.top;
        }
    }
    Ok(())
}
// Compose running text only after body pagination, so total-page fields
// reflect the same layout that the preview, printer and PDF writer use.
fn add_margin(
    area: Area,
    c: &mut Canvas,
    page: &mut Page,
    doc: &odt::Text,
    number: usize,
    total: usize,
) -> Result<()> {
    let mut doc = doc.clone();
    fill_fields(&mut doc, number, total);
    let mut flow = Flow::default();
    let width = area.right - area.left;
    for block in &doc {
        match block {
            Block::Para(p) => flow.paragraph(c, p, width)?,
            Block::Table(t) => flow.table(c, t, width)?,
        }
        if flow.y > H * 10 {
            return Err("Header is too large to display.".into());
        }
    }
    flow.clear();
    let factor = (((area.top - 28).max(24)) as f64 / flow.y.max(1) as f64).min(1.0);
    let scale = |v: i32| (v as f64 * factor).round() as i32;
    let top = (area.top - scale(flow.y)).max(0) / 2;
    let mut y = 0;
    for band in flow.bands {
        for mut op in band.ops {
            op.x = area.left + scale(op.x);
            op.y = top + scale(op.y + y);
            op.w = scale(op.w).max(1);
            op.h = scale(op.h).max(1);
            if let Kind::Text(font, _) = &mut op.kind {
                font.size = scale(font.size).max(40);
            }
            page.push(op);
        }
        y += band.h;
    }
    Ok(())
}
fn fill_fields(doc: &mut odt::Text, number: usize, total: usize) {
    fn fill(p: &mut Paragraph, n: &str, total: &str) {
        for (_, s) in &mut p.runs {
            *s = s.replace(margins::PAGE, n).replace(margins::TOTAL, total);
        }
        if let Some(t) = &mut p.extra.nested {
            for child in t.rows.iter_mut().flatten().flatten() {
                fill(child, n, total)
            }
        }
    }
    let n = number.to_string();
    let total = total.to_string();
    for b in doc {
        match b {
            Block::Para(p) => fill(p, &n, &total),
            Block::Table(t) => {
                for p in t.rows.iter_mut().flatten().flatten() {
                    fill(p, &n, &total)
                }
            }
        }
    }
}
// The editable stream keeps text-box paragraphs after their anchor.
// Recompose them in the original frames only while the structure matches.
fn draw_frames(
    c: &mut Canvas,
    area: Area,
    top: i32,
    shapes: &[layout::Drawing],
    text: &[Block],
    page: &mut Page,
) -> Result<usize> {
    let used = shapes.iter().map(|s| s.paragraphs).sum::<usize>();
    if shapes.is_empty()
        || used > text.len()
        || text[..used].iter().any(|b| !matches!(b, Block::Para(_)))
    {
        return Ok(0);
    }
    let mut cursor = 0;
    let mut frames = vec![];
    for shape in shapes {
        let w = px(shape.w).clamp(2, area.w);
        let h = px(shape.h).clamp(2, area.h);
        let x = (px(shape.x) + if shape.page_x { 0 } else { area.left }).clamp(0, area.w - w);
        let y = (px(shape.y) + if shape.page_y { 0 } else { top }).clamp(
            0,
            if shape.chain.is_some() {
                area.h - 2
            } else {
                area.h - h
            },
        );
        let h = h.min(area.h - y);
        if shape.fill.is_some() || shape.outline.is_some() || shape.connector {
            page.push(Op {
                x,
                y,
                w,
                h,
                kind: Kind::Shape(shape.clone()),
            });
        }
        frames.push((shape, cursor, x, y, w, h));
        cursor += shape.paragraphs;
    }
    for &(shape, start, x, y, w, h) in &frames {
        if shape.paragraphs == 0 {
            continue;
        }
        let mut targets = vec![(0, x, y, w, h)];
        if let Some(id) = shape.chain {
            for &(next, _, nx, ny, nw, nh) in &frames {
                if next.chain == Some(id) && next.seq > 0 {
                    targets.push((next.seq, nx, ny, nw, nh));
                }
            }
            targets.sort_by_key(|v| v.0);
        }
        let pad = if shape.chain.is_some() {
            0
        } else {
            (w / 16).min(12)
        };
        let mut flow = Flow {
            area,
            ..Default::default()
        };
        for b in &text[start..start + shape.paragraphs] {
            if let Block::Para(p) = b {
                flow.paragraph(c, p, w - 2 * pad)?;
            }
        }
        let total = targets.iter().map(|v| v.4).sum::<i32>();
        let mut factor = (total as f64 / flow.y.max(1) as f64).min(1.);
        if targets.len() > 1 && factor < 1. {
            factor *= 0.97;
        }
        let mut row = if shape.centered {
            (h - (flow.y as f64 * factor) as i32).max(0) / 2
        } else {
            0
        };
        let mut i = 0;
        for band in flow.bands {
            let height = (band.h as f64 * factor).floor() as i32;
            if row + height > targets[i].4 && i + 1 < targets.len() {
                i += 1;
                row = 0;
            }
            let (_, left, top, width, _) = targets[i];
            for mut op in band.ops {
                let dx = ((op.x as f64 * factor) as i32
                    + ((width - 2 * pad) as f64 * (1. - factor) / 2.) as i32)
                    .max(0);
                op.x = (left + pad + dx).min(area.w - 1);
                op.y = (top + row + (op.y as f64 * factor) as i32).clamp(0, area.h - 1);
                op.h = ((op.h as f64 * factor) as i32).clamp(1, area.h - op.y);
                op.w = ((op.w as f64 * factor) as i32).clamp(1, area.w - op.x);
                if let Kind::Text(f, _) = &mut op.kind {
                    f.size = ((f.size as f64 * factor) as i32).max(20);
                }
                page.push(op);
            }
            row += height;
        }
    }
    Ok(used)
}
// Split only the layout copy. A soft break can appear inside a styled
// text run or between table rows and must not change editable text.
fn fragments(doc: &odt::Text) -> odt::Text {
    let mut result = vec![];
    for (index, block) in doc.iter().enumerate() {
        match block {
            Block::Para(p) if p.extra.placement.breaks.iter().any(|&i| i > 0) => {
                let mut tail = p.clone();
                let mut prior = 0;
                for &at in &p.extra.placement.breaks {
                    if at <= prior {
                        continue;
                    }
                    // Keep a short final line with its paragraph when possible.
                    if p.extra.images.is_empty()
                        && index + 1 == doc.len()
                        && p.runs
                            .iter()
                            .map(|r| r.1.len())
                            .sum::<usize>()
                            .saturating_sub(at)
                            < 48
                    {
                        continue;
                    }
                    let mut offset = at - prior;
                    let mut first = vec![];
                    let mut rest = vec![];
                    for (font, mut run) in std::mem::take(&mut tail.runs) {
                        if offset == 0 {
                            rest.push((font, run));
                        } else if offset >= run.len() {
                            offset -= run.len();
                            first.push((font, run));
                        } else if run.is_char_boundary(offset) {
                            rest.push((font.clone(), run.split_off(offset)));
                            first.push((font, run));
                            offset = 0;
                        } else {
                            first.push((font, run));
                            offset = 0;
                        }
                    }
                    tail.runs = first;
                    if rest.is_empty() {
                        break;
                    }
                    tail.layout.after = 0;
                    tail.extra.placement.breaks.retain(|&v| v == 0);
                    let mut next = Paragraph {
                        layout: p.layout.clone(),
                        runs: rest,
                        ..Default::default()
                    };
                    next.layout.before = 0;
                    next.layout.first = 0;
                    next.layout.list = 0;
                    next.extra.placement.breaks.push(0);
                    result.push(Block::Para(tail));
                    tail = next;
                    prior = at;
                }
                result.push(Block::Para(tail));
            }
            Block::Table(t) => {
                let mut rows = vec![];
                for row in &t.rows {
                    if !rows.is_empty()
                        && row
                            .first()
                            .and_then(|c| c.first())
                            .is_some_and(|p| p.extra.placement.breaks.contains(&0))
                    {
                        result.push(Block::Table(Table {
                            rows: std::mem::take(&mut rows),
                            widths: t.widths.clone(),
                        }));
                    }
                    rows.push(row.clone());
                }
                result.push(Block::Table(Table {
                    rows,
                    widths: t.widths.clone(),
                }));
            }
            _ => result.push(block.clone()),
        }
    }
    let mut previous = 0;
    // In a continuous Word section a narrower column grid can leave
    // a new footnote in a later column above the preceding grid's
    // notes. Keep that reference with its note on a fresh page.
    let mut columns = 1;
    let mut cited = false;
    let mut changed_grid = false;
    for block in &mut result {
        if let Some(p) = layout::head_mut(block) {
            if let Some(next) = p.extra.columns {
                changed_grid = cited && next.count > 1 && next.count < columns && !new_page(p);
                columns = next.count;
                cited = false;
            }
            if new_page(p) {
                changed_grid = false;
                cited = false;
            }
            if !p.extra.placement.footnotes.is_empty() {
                if changed_grid {
                    p.extra.placement.hard = true;
                }
                changed_grid = false;
                cited = true;
            }
        }
        if let Block::Para(p) = block {
            if p.extra.placement.word_spacing {
                p.layout.before = (p.layout.before - previous).max(0);
            }
            previous = p.layout.after.max(0);
        } else {
            previous = 0;
        }
    }
    result
}
fn new_page(p: &Paragraph) -> bool {
    p.extra.page_before || p.extra.placement.hard || p.extra.placement.breaks.contains(&0)
}
pub fn paginate(c: &mut Canvas, doc: &odt::Text) -> Result<Vec<Sheet>> {
    let doc = fragments(doc);
    let mut area = Area::default();
    let mut pages = vec![Sheet::new(area)];
    let mut start = 0;
    let mut top = area.top;
    let mut section = Columns::default();
    let mut running = vec![];
    let mut anchored = vec![];
    let mut note_pages = vec![];
    while start < doc.len() {
        if pages.len() > 500 {
            return Err("The page limit for preview and export is 500 pages.".into());
        }
        if let Some(p) = layout::head(&doc[start]) {
            let next = p.extra.placement.paper.map(Area::from).unwrap_or(area);
            let soft = p.extra.placement.breaks.contains(&0);
            let stale=soft && !p.extra.placement.hard && !p.extra.page_before &&
                ((top-area.top<(area.bottom-area.top)/8 && pages.last().unwrap().iter().all(|o|matches!(o.kind,Kind::Border(_)|Kind::Fill(_)))) ||
                (doc.len()-start<=2 && doc[start..].iter().all(|b|matches!(b,Block::Para(q) if q.runs.is_empty()&&q.extra.images.is_empty()))) ||
                (doc.len()-start<=6 && doc[start..].iter().all(|b|matches!(b,Block::Para(q) if q.runs.iter().map(|r|r.1.len()).sum::<usize>()<200&&q.extra.images.is_empty())) && area.bottom-top>70));
            if start > 0
                && top > area.top
                && ((new_page(p) && !stale) || next.w != area.w || next.h != area.h)
            {
                pages.push(Sheet::new(next));
                top = next.top;
            } else if top == area.top {
                top = next.top;
                pages.last_mut().unwrap().size = (next.w, next.h);
            }
            area = next;
            if let Some(parts) = p.extra.margins.as_deref() {
                running.push((pages.len() - 1, parts, area));
            }
            if let Some(col) = p.extra.columns {
                section = col;
            }
        }
        let mut end = start + 1;
        while end < doc.len()
            && !layout::head(&doc[end]).is_some_and(|p| {
                p.extra.columns.is_some()
                    || p.extra.margins.is_some()
                    || p.extra.placement.paper.is_some()
                    || new_page(p)
            })
        {
            end += 1;
        }
        let usable = area.right - area.left;
        let gap = px(section.gap).min(usable / (2 * section.count as i32));
        let width = (usable + gap) / section.count as i32 - gap;
        let mut flow = Flow {
            area,
            ..Default::default()
        };
        let mut footnotes = vec![];
        let mut skip = 0;
        for (index, block) in doc[start..end].iter().enumerate() {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            match block {
                Block::Para(p) => {
                    if p.extra.placement.note {
                        footnotes.push(p.clone());
                        continue;
                    }
                    if !p.extra.placement.footnotes.is_empty() {
                        let mut with_marks = p.clone();
                        for (id, value) in &p.extra.placement.footnotes {
                            let mut f = Font::default();
                            f.size = 200;
                            let mut note = Paragraph::default();
                            note.runs
                                .push((f.clone(), format!("{id}  {}", value.trim())));
                            footnotes.push(note);
                            f.effects |= edit::SUPERSCRIPT;
                            with_marks.runs.push((f, id.to_string()));
                        }
                        flow.paragraph(c, &with_marks, width)?;
                        continue;
                    }
                    if let Some((x, y, n)) = p.extra.placement.page_image {
                        for pic in &p.extra.images {
                            anchored.push((n, x, y, pic));
                        }
                        continue;
                    }
                    if !p.extra.placement.drawings.is_empty() {
                        skip = draw_frames(
                            c,
                            area,
                            top + flow.y,
                            &p.extra.placement.drawings,
                            &doc[start + index + 1..end],
                            pages.last_mut().unwrap(),
                        )?;
                    }
                    flow.paragraph(c, p, width)?;
                }
                Block::Table(t) => flow.table(c, t, width)?,
            }
            if flow.y > H * 4000 || flow.bands.len() > 200000 {
                return Err("Document too large for preview.".into());
            }
        }
        flow.clear();

        // The final empty paragraph required after a table has no ink.
        // It should never create an extra page in the printed document.
        if end == doc.len() && doc[start..end].iter().any(|b| matches!(b, Block::Table(_))) {
            while flow.bands.last().is_some_and(|b| b.ops.is_empty()) {
                flow.y -= flow.bands.pop().unwrap().h;
            }
        }
        if [doc.get(start), doc.get(end)]
            .into_iter()
            .flatten()
            .any(|b| layout::head(b).is_some_and(|p| p.extra.placement.breaks.contains(&0)))
        {
            let mut notes = Flow {
                area,
                ..Default::default()
            };
            for p in &footnotes {
                notes.paragraph(c, p, usable)?;
            }
            let reserve = if footnotes.is_empty() {
                0
            } else {
                notes.y + 26
            };
            fit_lines(
                &mut flow,
                area.bottom - top - reserve,
                section.count as usize,
            );
        } else if section.count > 1
            && flow
                .bands
                .iter()
                .any(|b| b.ops.iter().any(|o| matches!(o.kind, Kind::Border(_))))
        {
            // Allow small rounding differences across a run of table rows
            // when filling several columns leaves a single orphan row.
            let height = area.bottom - area.top;
            let slots = (flow.y + height - 1) / height;
            if slots > 1 && slots % section.count as i32 == 0 && flow.y > slots * height * 95 / 100
            {
                fit_lines(&mut flow, height - height / 45, slots as usize);
            }
        }
        // A break immediately following a picture belongs at its bottom
        // edge. Fit small font-metric discrepancies before slicing the image.
        if section.count == 1 {
            let space = area.bottom - top;
            let mut offset = 0;
            let mut boundary = None;
            for band in &flow.bands {
                if offset >= space {
                    break;
                }
                if band.split_picture {
                    boundary = band
                        .ops
                        .iter()
                        .filter(|o| matches!(o.kind, Kind::Image(_)))
                        .map(|o| offset + o.y + o.h)
                        .find(|&end| end > space && end <= space * 112 / 100);
                    if boundary.is_some() {
                        break;
                    }
                }
                offset += band.h;
            }
            if let Some(end) = boundary {
                scale_bands(&mut flow, end, space);
            }
        }
        let before = top;
        let old = pages.len();
        spread(&mut pages, area, &mut top, section, flow.bands, width, gap)?;
        if pages.len() == old
            && layout::head(&doc[start]).is_some_and(|p| p.extra.placement.separator)
        {
            for col in 1..section.count {
                pages.last_mut().unwrap().push(Op {
                    x: area.left + col as i32 * (width + gap) - gap / 2,
                    y: before,
                    w: 3,
                    h: top - before,
                    kind: Kind::Rule,
                });
            }
        }
        if !footnotes.is_empty() {
            note_pages.push((pages.len() - 1, area, footnotes));
        }
        start = end;
    }
    // Compose footnotes at the bottom, independently of running headers.
    let mut blocks = std::collections::BTreeMap::new();
    for (index, area, notes) in note_pages {
        let flow = blocks.entry(index).or_insert_with(|| Flow {
            area,
            ..Default::default()
        });
        for mut p in notes {
            p.layout.before = 0;
            p.layout.after = 0;
            for (f, _) in &mut p.runs {
                f.size = f.size.min(200);
            }
            flow.paragraph(c, &p, area.right - area.left)?;
        }
    }
    for (index, mut flow) in blocks {
        let area = flow.area;
        let page = &mut pages[index];
        let mut y = area.bottom - flow.y;
        let bottom = page.iter().map(|o| o.y + o.h).max().unwrap_or(area.top);
        if y < bottom + 24 {
            // Never paint notes over the body.
            let mut next = area.top;
            pages.push(Sheet::new(area));
            spread(
                &mut pages,
                area,
                &mut next,
                Columns::default(),
                std::mem::take(&mut flow.bands),
                area.right - area.left,
                0,
            )?;
        } else {
            page.push(Op {
                x: area.left,
                y: y - 10,
                w: (area.right - area.left) / 4,
                h: 2,
                kind: Kind::Rule,
            });
            for band in flow.bands {
                for mut op in band.ops {
                    op.x += area.left;
                    op.y += y;
                    page.push(op);
                }
                y += band.h;
            }
        }
    }
    for (n, x, y, pic) in anchored {
        if let Some(page) = pages.get_mut(n.saturating_sub(1)) {
            let w = px(pic.width).clamp(1, page.size.0);
            let h = px(pic.height).clamp(1, page.size.1);
            let x = px(x).clamp(0, page.size.0 - w);
            let y = px(y).clamp(0, page.size.1 - h);
            page.push(Op {
                x,
                y,
                w,
                h,
                kind: Kind::Image(pic.clone()),
            });
        }
    }
    let total = pages.len();
    let mut number = 1;
    for (index, &(first, parts, area)) in running.iter().enumerate() {
        let end = running.get(index + 1).map_or(total, |v| v.0);
        number = parts
            .start
            .unwrap_or(if index == 0 { first + 1 } else { number });
        for (offset, page) in pages[first..end].iter_mut().enumerate() {
            if let Some(doc) = parts.get(offset == 0, number) {
                add_margin(area, c, page, doc, number, total)?;
            }
            number += 1;
        }
    }
    Ok(pages)
}

#[cfg(windows)]
struct Preview {
    canvas: Canvas,
    pages: Vec<Sheet>,
    size: (i32, i32),
    index: usize,
    dark: bool,
}
#[cfg(windows)]
impl Preview {
    fn count(&self) -> usize {
        self.pages.len()
    }
    unsafe fn render(&mut self) -> Result<()> {
        self.size = self.pages[self.index].size;
        self.canvas.render(&self.pages[self.index])
    }
}
#[cfg(windows)]
unsafe extern "system" fn preview_proc(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    let data = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Preview;
    if data.is_null() {
        return DefWindowProcW(hwnd, msg, w, l);
    }
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let state = &*data;
            let mut ps = zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut bounds = zeroed();
            GetClientRect(hwnd, &mut bounds);
            let bg = CreateSolidBrush(rgb(if state.dark { 0x212121 } else { 0x101722 }));
            FillRect(dc, &bounds, bg);
            DeleteObject(bg);
            let (pw, ph) = state.size;
            let height = (bounds.bottom - 68)
                .min((bounds.right - 36) * ph / pw)
                .max(10);
            let width = height * pw / ph;
            SetStretchBltMode(dc, HALFTONE);
            SetBrushOrgEx(dc, 0, 0, null_mut());
            StretchBlt(
                dc,
                (bounds.right - width) / 2,
                14,
                width,
                height,
                state.canvas.dc,
                0,
                0,
                pw,
                ph,
                SRCCOPY,
            );
            let text = wide(&format!(
                "‹   Page {} of {}   ›       Arrow keys to turn pages     ·     Esc to close",
                state.index + 1,
                state.count()
            ));
            let font = ui::font(15, 400, "Segoe UI");
            let old = SelectObject(dc, font);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(dc, rgb(0xe9f0fc));
            bounds.top = bounds.bottom - 48;
            DrawTextW(
                dc,
                text.as_ptr(),
                -1,
                &mut bounds,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(dc, old);
            DeleteObject(font);
            EndPaint(hwnd, &ps);
            0
        }
        WM_CLOSE => {
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}
#[cfg(windows)]
pub unsafe fn preview(app: &App, doc: &odt::Text) -> Result<()> {
    let mut canvas = Canvas::new()?;
    let pages = paginate(&mut canvas, doc)?;
    app.objects.borrow_mut().page_count = Some(pages.len());
    let title = w!("Page preview — Wordpad++");
    let mut state = Preview {
        size: (W, H),
        canvas,
        pages,
        index: 0,
        dark: app.dark.get(),
    };
    state.render()?;
    let instance = GetModuleHandleW(null());
    let class = WNDCLASSW {
        hInstance: instance,
        lpfnWndProc: Some(preview_proc),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        lpszClassName: w!("WordpadPlusPlusPageView"),
        ..zeroed()
    };
    RegisterClassW(&class);
    let mut r = zeroed();
    GetWindowRect(app.hwnd, &mut r);
    let hwnd = CreateWindowExW(
        0,
        class.lpszClassName,
        title,
        WS_OVERLAPPEDWINDOW,
        r.left,
        r.top,
        (r.right - r.left).max(540),
        (r.bottom - r.top).max(400),
        app.hwnd,
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return Err("Could not open preview.".into());
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, mut_ptr(&mut state));
    ui::dialogs::caption(hwnd, app.dark.get());
    EnableWindow(app.hwnd, 0);
    ShowWindow(hwnd, SW_SHOW);
    let mut result = Ok(());
    while IsWindowVisible(hwnd) != 0 {
        let mut m = zeroed();
        let status = GetMessageW(&mut m, null_mut(), 0, 0);
        if status <= 0 {
            if status == 0 {
                PostQuitMessage(m.wParam as _)
            }
            break;
        }
        if m.hwnd == hwnd && matches!(m.message, WM_KEYDOWN | WM_MOUSEWHEEL | WM_LBUTTONDOWN) {
            let key = match m.message {
                WM_MOUSEWHEEL => {
                    if (m.wParam as i32) < 0 {
                        VK_RIGHT
                    } else {
                        VK_LEFT
                    }
                }
                WM_LBUTTONDOWN => {
                    GetClientRect(hwnd, &mut r);
                    if (m.lParam as i16 as i32) < r.right / 2 {
                        VK_LEFT
                    } else {
                        VK_RIGHT
                    }
                }
                _ => m.wParam as u16,
            };
            let i = match key {
                VK_ESCAPE => break,
                VK_LEFT | VK_UP | VK_PRIOR => state.index.saturating_sub(1),
                VK_RIGHT | VK_DOWN | VK_NEXT | VK_SPACE => (state.index + 1).min(state.count() - 1),
                VK_HOME => 0,
                VK_END => state.count() - 1,
                _ => continue,
            };
            if state.index != i {
                state.index = i;
                result = state.render();
                if result.is_err() {
                    break;
                }
                InvalidateRect(hwnd, null(), 0);
            }
            continue;
        }
        TranslateMessage(&m);
        DispatchMessageW(&m);
    }
    EnableWindow(app.hwnd, 1);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    DestroyWindow(hwnd);
    SetFocus(app.edit.get().0);
    result
}
