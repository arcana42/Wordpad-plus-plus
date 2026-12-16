//! Shared offscreen drawing for embedded chart and shape previews (Cairo).
use crate::{files, linux::gdi};
use gtk::cairo;

/// Paint on a white bitmap through the GDI subset and return a PNG.
///
/// # Safety
/// The callback receives a context that is valid only during the call.
pub unsafe fn png(width: i32, height: i32, paint: impl FnOnce(gdi::HDC)) -> files::Result<Vec<u8>> {
    assert!((1..=4096).contains(&width) && (1..=4096).contains(&height));
    let surface = cairo::ImageSurface::create(cairo::Format::Rgb24, width, height)
        .map_err(|_| "Insufficient memory for this drawing.")?;
    {
        let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
        cr.set_source_rgb(1., 1., 1.);
        let _ = cr.paint();
        let mut dc = gdi::Dc::new(cr);
        paint(&mut dc);
    }
    surface.flush();
    let mut out = Vec::new();
    surface.write_to_png(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

/// A small colored picture for tests.
#[cfg(test)]
pub fn png_for_tests() -> Vec<u8> {
    unsafe {
        png(240, 160, |dc| {
            let b = gdi::CreateSolidBrush(0x00b8541a);
            gdi::SelectObject(dc, b);
            gdi::Ellipse(dc, 20, 20, 220, 140);
            gdi::DeleteObject(b);
        })
        .unwrap()
    }
}
