//! Shared offscreen drawing for the sketch tool and embedded chart previews.
use super::*;
use std::io::Write;
pub unsafe fn png(width: i32, height: i32, paint: impl FnOnce(HDC)) -> files::Result<Vec<u8>> {
    assert!((1..=4096).contains(&width) && (1..=4096).contains(&height));
    let mut info: BITMAPINFO = zeroed();
    let b = &mut info.bmiHeader;
    b.biSize = size_of::<BITMAPINFOHEADER>() as _;
    b.biWidth = width;
    b.biHeight = -height;
    b.biPlanes = 1;
    b.biBitCount = 32;
    let dc = CreateCompatibleDC(null_mut());
    let mut pixels = null_mut();
    let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
    if bitmap.is_null() || dc.is_null() {
        DeleteObject(bitmap);
        DeleteDC(dc);
        return Err("Insufficient memory for this drawing.".into());
    }
    let previous = SelectObject(dc, bitmap);
    PatBlt(dc, 0, 0, width, height, WHITENESS);
    paint(dc);
    GdiFlush();
    let mut rgb = Vec::new();
    for row in std::slice::from_raw_parts(pixels as *const u8, (width * height * 4) as usize)
        .chunks_exact(width as usize * 4)
    {
        rgb.push(0);
        for pixel in row.chunks_exact(4) {
            rgb.extend([pixel[2], pixel[1], pixel[0]])
        }
    }
    SelectObject(dc, previous);
    DeleteObject(bitmap);
    DeleteDC(dc);
    let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::fast());
    z.write_all(&rgb).map_err(|e| e.to_string())?;
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], body: &[u8]| {
        data.extend((body.len() as u32).to_be_bytes());
        let start = data.len();
        data.extend(kind);
        data.extend(body);
        data.extend(crc32fast::hash(&data[start..]).to_be_bytes());
    };
    let mut header = vec![];
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &header);
    chunk(b"IDAT", &z.finish().map_err(|e| e.to_string())?);
    chunk(b"IEND", &[]);
    Ok(data)
}

/// Whether this is Wine rather than Windows. Wine's Rich Edit shows only
/// bitmap and metafile pictures, so pictures go to it as bitmaps there.
pub fn wine() -> bool {
    static WINE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WINE.get_or_init(|| unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll"));
        !ntdll.is_null() && GetProcAddress(ntdll, b"wine_get_version\0".as_ptr()).is_some()
    })
}

/// A packed device-independent bitmap (header and 32-bit rows, bottom up)
/// of a drawing on white.
pub unsafe fn dib(width: i32, height: i32, paint: impl FnOnce(HDC)) -> files::Result<Vec<u8>> {
    assert!((1..=4096).contains(&width) && (1..=4096).contains(&height));
    let mut info: BITMAPINFO = zeroed();
    let b = &mut info.bmiHeader;
    b.biSize = size_of::<BITMAPINFOHEADER>() as _;
    b.biWidth = width;
    b.biHeight = height;
    b.biPlanes = 1;
    b.biBitCount = 32;
    let dc = CreateCompatibleDC(null_mut());
    let mut pixels = null_mut();
    let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
    if bitmap.is_null() || dc.is_null() {
        DeleteObject(bitmap);
        DeleteDC(dc);
        return Err("Insufficient memory for this picture.".into());
    }
    let previous = SelectObject(dc, bitmap);
    PatBlt(dc, 0, 0, width, height, WHITENESS);
    paint(dc);
    GdiFlush();
    let stride = (width * 4) as usize;
    let mut out = Vec::with_capacity(40 + stride * height as usize);
    let header = &info.bmiHeader;
    out.extend(header.biSize.to_le_bytes());
    out.extend(header.biWidth.to_le_bytes());
    out.extend(header.biHeight.to_le_bytes());
    out.extend(header.biPlanes.to_le_bytes());
    out.extend(header.biBitCount.to_le_bytes());
    out.extend([0u8; 24]);
    out.extend_from_slice(std::slice::from_raw_parts(pixels as *const u8, stride * height as usize));
    SelectObject(dc, previous);
    DeleteObject(bitmap);
    DeleteDC(dc);
    Ok(out)
}
