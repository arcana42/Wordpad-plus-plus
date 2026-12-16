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
