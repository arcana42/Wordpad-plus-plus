//! Page rendering for preview, printing and PDF export on Linux. The layout
//! engine in pages.rs measures text here and draws the resulting operations.
//! Distances are 1/216 inch, as on Windows.
use crate::{
    files::Result,
    layout::{self, Picture},
    linux::gdi,
    odt::Font,
    pages::{Kind, Page, Sheet, H, W},
};
use gtk::{cairo, gdk::prelude::GdkCairoContextExt, gdk_pixbuf::Pixbuf, pango, prelude::*};
use std::collections::HashMap;

fn px(t: i32) -> i32 {
    (t.clamp(-31000, 31000) * 3) / 20
}

/// Map Windows font names that Linux systems rarely have to families that
/// fontconfig resolves well. Metric-compatible fonts are used when installed
/// (Carlito for Calibri, Caladea for Cambria, Liberation for Arial and friends).
pub fn family(face: &str) -> String {
    match face {
        // Helvetica Neue, Times and Menlo are the macOS equivalents.
        "Segoe UI" | "Tahoma" | "Verdana" => {
            format!("{face}, Noto Sans, DejaVu Sans, Helvetica Neue, Sans")
        }
        "Calibri" => "Calibri, Carlito, Noto Sans, Helvetica Neue, Sans".into(),
        "Cambria" => "Cambria, Caladea, Noto Serif, Times, Serif".into(),
        "Arial" => "Arial, Liberation Sans, Arimo, Helvetica, Sans".into(),
        "Times New Roman" => "Times New Roman, Liberation Serif, Tinos, Times, Serif".into(),
        "Courier New" => "Courier New, Liberation Mono, Cousine, Courier, Monospace".into(),
        "Consolas" | "Cascadia Mono" => format!("{face}, DejaVu Sans Mono, Menlo, Monospace"),
        _ => format!("{face}, Sans"),
    }
}

pub fn description(f: &Font) -> pango::FontDescription {
    let mut d = pango::FontDescription::new();
    d.set_family(&family(&f.face));
    d.set_absolute_size(px(f.size).clamp(6, 480) as f64 * pango::SCALE as f64);
    if f.effects & 1 != 0 {
        d.set_weight(pango::Weight::Bold);
    }
    if f.effects & 2 != 0 {
        d.set_style(pango::Style::Italic);
    }
    d
}

/// Decode a PNG, JPEG or other format GdkPixbuf supports. Pictures over
/// 50 megapixels are refused, as on Windows.
pub fn decode(data: &[u8]) -> Result<Pixbuf> {
    let loader = gtk::gdk_pixbuf::PixbufLoader::new();
    let size = std::rc::Rc::new(std::cell::Cell::new(false));
    let too_big = size.clone();
    loader.connect_size_prepared(move |_, w, h| {
        if w <= 0 || h <= 0 || w as u64 * h as u64 > 50_000_000 {
            too_big.set(true);
        }
    });
    let ok = loader.write(data).is_ok();
    let closed = loader.close().is_ok();
    if size.get() {
        return Err("Invalid picture or picture exceeds 50 megapixels.".into());
    }
    if !ok || !closed {
        return Err("Cannot decode the embedded picture.".into());
    }
    let pixbuf = loader
        .pixbuf()
        .ok_or("Cannot decode the embedded picture.")?;
    // Apply the EXIF orientation of camera pictures.
    Ok(pixbuf.apply_embedded_orientation().unwrap_or(pixbuf))
}

fn paint_pixbuf(cr: &cairo::Context, p: &Pixbuf, x: f64, y: f64, w: f64, h: f64) {
    let (pw, ph) = (p.width().max(1) as f64, p.height().max(1) as f64);
    let _ = cr.save();
    cr.translate(x, y);
    cr.scale(w / pw, h / ph);
    cr.set_source_pixbuf(p, 0., 0.);
    cr.source().set_filter(cairo::Filter::Good);
    cr.rectangle(0., 0., pw, ph);
    let _ = cr.fill();
    let _ = cr.restore();
}

fn png(surface: &cairo::ImageSurface) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    surface.write_to_png(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Apply a source rectangle before rotation, so the editor and the page
/// compositor see the same pixels. The untouched data is kept for saving.
pub fn raster_image(data: &[u8], crop: [f32; 4], degrees: f32) -> Result<Vec<u8>> {
    let img = decode(data)?;
    let (w, h) = (img.width() as f32, img.height() as f32);
    let [left, top, ..] = crop;
    let layout::Turn { source: (sw, _), drawn: (dw, dh), size: (width, height) } =
        layout::turn(w, h, crop, degrees)?;
    let surface = cairo::ImageSurface::create(cairo::Format::Rgb24, width, height)
        .map_err(|_| "Insufficient memory for this picture.")?;
    {
        let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
        cr.set_source_rgb(1., 1., 1.);
        let _ = cr.paint();
        cr.translate(width as f64 / 2., height as f64 / 2.);
        cr.rotate((degrees as f64).to_radians());
        // Show only the source rectangle, scaled to the destination size.
        cr.rectangle(-dw as f64 / 2., -dh as f64 / 2., dw as f64, dh as f64);
        cr.clip();
        let k = (dw / sw) as f64;
        cr.translate(
            -dw as f64 / 2. - (w * left) as f64 * k,
            -dh as f64 / 2. - (h * top) as f64 * k,
        );
        cr.scale(k, k);
        cr.set_source_pixbuf(&img, 0., 0.);
        let _ = cr.paint();
    }
    surface.flush();
    png(&surface)
}

/// Draw a picture into a GDI-style device context (used by SmartArt previews).
///
/// # Safety
/// `dc` must be a live context created by the Linux raster module.
pub unsafe fn draw_embedded(
    dc: gdi::HDC,
    data: &[u8],
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> Result<()> {
    let img = decode(data)?;
    paint_pixbuf(&(*dc).cr, &img, x as f64, y as f64, w as f64, h as f64);
    Ok(())
}

pub fn picture(data: Vec<u8>, right: bool) -> Result<Picture> {
    layout::new_picture(data, right, |d| decode(d).map(|i| (i.width() as u32, i.height() as u32)))
}

/// A font, and the texts that were measured in it: width, height and how far
/// down the baseline is. Words come up again and again, and Pango takes long
/// for each.
struct Measured {
    description: pango::FontDescription,
    sizes: HashMap<String, (i32, i32, i32)>,
}
pub struct Canvas {
    size: (i32, i32),
    surface: cairo::ImageSurface,
    cr: cairo::Context,
    context: pango::Context,
    fonts: HashMap<Font, Measured>,
    images: HashMap<(usize, usize), Option<Pixbuf>>,
    bgr: Vec<u8>,
}
impl Canvas {
    pub fn new() -> Result<Self> {
        Self::for_page(W, H)
    }
    fn for_page(w: i32, h: i32) -> Result<Self> {
        let surface = cairo::ImageSurface::create(cairo::Format::Rgb24, w, h)
            .map_err(|_| "Insufficient memory for page rendering.")?;
        let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
        let context = pangocairo::functions::create_context(&cr);
        // Unhinted metrics keep measurements proportional to the font size,
        // so the layout does not depend on the screen configuration.
        let mut options = cairo::FontOptions::new().map_err(|e| e.to_string())?;
        options.set_hint_metrics(cairo::HintMetrics::Off);
        options.set_hint_style(cairo::HintStyle::None);
        options.set_antialias(cairo::Antialias::Gray);
        pangocairo::functions::context_set_font_options(&context, Some(&options));
        Ok(Self {
            size: (w, h),
            surface,
            cr,
            context,
            fonts: HashMap::new(),
            images: HashMap::new(),
            bgr: vec![],
        })
    }
    fn font(&mut self, f: &Font) -> &mut Measured {
        if !self.fonts.contains_key(f) {
            if self.fonts.len() >= 512 {
                self.fonts.clear();
            }
            self.fonts.insert(f.clone(), Measured { description: description(f), sizes: HashMap::new() });
        }
        self.fonts.get_mut(f).expect("it was put in")
    }
    fn layout(&mut self, f: &Font, text: &str) -> pango::Layout {
        let layout = pango::Layout::new(&self.context);
        layout.set_font_description(Some(&self.font(f).description));
        layout.set_text(text);
        let attrs = pango::AttrList::new();
        if f.effects & 4 != 0 {
            attrs.insert(pango::AttrInt::new_underline(pango::Underline::Single));
        }
        if f.effects & 8 != 0 {
            attrs.insert(pango::AttrInt::new_strikethrough(true));
        }
        layout.set_attributes(Some(&attrs));
        layout
    }
    pub(crate) fn measure(&mut self, font: &Font, text: &str) -> (i32, i32) {
        let (w, h, _) = self.sizes(font, text);
        (
            w,
            if font.face == "Noto Sans" {
                h.max(px(font.size) * 136 / 100)
            } else {
                h.max(6)
            },
        )
    }
    /// How far below its top the baseline of a text is.
    pub(crate) fn baseline(&mut self, font: &Font, text: &str) -> i32 {
        self.sizes(font, text).2
    }
    fn sizes(&mut self, font: &Font, text: &str) -> (i32, i32, i32) {
        if let Some(size) = self.font(font).sizes.get(text) {
            return *size;
        }
        let layout = self.layout(font, text);
        let (w, h) = layout.pixel_size();
        let size = (w, h, layout.baseline() / pango::SCALE);
        let sizes = &mut self.font(font).sizes;
        if sizes.len() >= 20_000 {
            sizes.clear();
        }
        sizes.insert(text.to_owned(), size);
        size
    }
    pub fn render(&mut self, page: &Sheet) -> Result<()> {
        if self.size != page.size {
            let (images, fonts) = (std::mem::take(&mut self.images), std::mem::take(&mut self.fonts));
            *self = Self::for_page(page.size.0, page.size.1)?;
            (self.images, self.fonts) = (images, fonts);
        }
        self.render_ops(page)
    }
    fn color(&self, rgb: u32) {
        self.cr.set_source_rgb(
            (rgb >> 16 & 255) as f64 / 255.,
            (rgb >> 8 & 255) as f64 / 255.,
            (rgb & 255) as f64 / 255.,
        );
    }
    fn rect(&self, x: i32, y: i32, w: i32, h: i32) {
        self.cr.rectangle(x as f64, y as f64, w as f64, h as f64);
    }
    pub fn render_ops(&mut self, page: &Page) -> Result<()> {
        let cr = self.cr.clone();
        cr.set_source_rgb(1., 1., 1.);
        let _ = cr.paint();
        for op in page {
            match &op.kind {
                Kind::Text(f, s) => {
                    let layout = self.layout(f, s);
                    if let Some(c) = f.back {
                        let (w, h) = layout.pixel_size();
                        self.color(c);
                        self.rect(op.x, op.y, w, h);
                        let _ = cr.fill();
                    }
                    self.color(f.color.unwrap_or(0x172335));
                    cr.move_to(op.x as f64, op.y as f64);
                    pangocairo::functions::show_layout(&cr, &layout);
                }
                Kind::Shape(s) => {
                    let (x, y, w, h) = (op.x as f64, op.y as f64, op.w as f64, op.h as f64);
                    if s.connector {
                        cr.move_to(x, y);
                        cr.line_to(x + w, y + h);
                    } else if s.ellipse {
                        let _ = cr.save();
                        cr.translate(x + w / 2., y + h / 2.);
                        cr.scale((w / 2.).max(0.5), (h / 2.).max(0.5));
                        cr.arc(0., 0., 1., 0., std::f64::consts::TAU);
                        let _ = cr.restore();
                    } else if s.rounded {
                        let r = 8f64.min(w / 2.).min(h / 2.).max(0.);
                        use std::f64::consts::FRAC_PI_2 as Q;
                        cr.new_sub_path();
                        cr.arc(x + w - r, y + r, r, -Q, 0.);
                        cr.arc(x + w - r, y + h - r, r, 0., Q);
                        cr.arc(x + r, y + h - r, r, Q, 2. * Q);
                        cr.arc(x + r, y + r, r, 2. * Q, 3. * Q);
                        cr.close_path();
                    } else {
                        cr.rectangle(x, y, w, h);
                    }
                    if let Some(fill) = s.fill.filter(|_| !s.connector) {
                        self.color(fill);
                        let _ = cr.fill_preserve();
                    }
                    if let Some(line) = s.outline.or_else(|| s.connector.then_some(0)) {
                        self.color(line);
                        cr.set_line_width(3.);
                        let _ = cr.stroke();
                    } else {
                        cr.new_path();
                    }
                }
                Kind::Rule => {
                    cr.set_source_rgb(0., 0., 0.);
                    self.rect(op.x, op.y, op.w, op.h);
                    let _ = cr.fill();
                }
                Kind::Fill(color) => {
                    self.color(*color);
                    self.rect(op.x, op.y, op.w, op.h);
                    let _ = cr.fill();
                }
                Kind::Border(value) => {
                    self.color(*value);
                    let width = if op.h > 3 { 2. } else { 1. };
                    cr.set_line_width(width);
                    cr.rectangle(
                        op.x as f64 + width / 2.,
                        op.y as f64 + width / 2.,
                        (op.w as f64 - width).max(0.),
                        (op.h as f64 - width).max(0.),
                    );
                    let _ = cr.stroke();
                }
                Kind::Image(p) => {
                    let key = (p.data.as_ptr() as usize, p.data.len());
                    if self.images.len() > 64 && !self.images.contains_key(&key) {
                        self.images.clear();
                    }
                    let img = self
                        .images
                        .entry(key)
                        .or_insert_with(|| decode(&p.data).ok())
                        .clone()
                        .ok_or("Could not draw embedded picture.")?;
                    paint_pixbuf(
                        &cr,
                        &img,
                        op.x as f64,
                        op.y as f64,
                        op.w as f64,
                        op.h as f64,
                    );
                }
            }
        }
        self.surface.flush();
        self.capture_pixels()?;
        Ok(())
    }
    fn capture_pixels(&mut self) -> Result<()> {
        let (w, h) = self.size;
        let stride = self.surface.stride() as usize;
        let mut out = Vec::with_capacity((w * h * 3) as usize);
        // Cairo RGB24 is 0x00RRGGBB in native (little-endian) order: B, G, R, X.
        self.surface
            .with_data(|data| {
                for row in data.chunks_exact(stride).take(h as usize) {
                    for px in row[..w as usize * 4].chunks_exact(4) {
                        out.extend_from_slice(&px[..3]);
                    }
                }
            })
            .map_err(|_| "Page pixels are unavailable.")?;
        self.bgr = out;
        Ok(())
    }
    /// Rendered pixels as 24-bit BGR rows without padding, top to bottom.
    pub fn pixels(&self) -> &[u8] {
        &self.bgr
    }
    pub fn size(&self) -> (i32, i32) {
        self.size
    }
    /// Paint the most recent page onto a Cairo context, for screen and print.
    pub fn surface(&self) -> &cairo::ImageSurface {
        &self.surface
    }
}
