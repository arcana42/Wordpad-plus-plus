//! JPEG XL pictures. Wordpad++ shows pictures and saves most formats as PNG
//! or JPEG, so a JPEG XL picture is decoded to a PNG copy for that. The
//! original is kept alongside for ODT files and Obsidian notes, which store
//! it as it is.
use std::borrow::Cow;

use jxl_oxide::{AllocTracker, EnumColourEncoding, JxlImage, RenderingIntent};

/// A JPEG XL file: a bare codestream or the ISO BMFF container.
pub fn is_jxl(data: &[u8]) -> bool {
    data.starts_with(&[0xFF, 0x0A]) || data.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
}

/// The largest picture decoded, in pixels, and the memory the decoder may use.
const MAX_PIXELS: u64 = 64 << 20;
const MAX_MEMORY: usize = 1 << 30;

/// The picture itself: what is in a container without the boxes next to it,
/// such as the camera's details or what it takes to get a JPEG back.
fn codestream(data: &[u8]) -> Cow<'_, [u8]> {
    if data.starts_with(&[0xFF, 0x0A]) {
        return data.into();
    }
    let (mut rest, mut parts) = (data, vec![]);
    while let Some((head, _)) = rest.split_first_chunk::<8>() {
        let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64;
        let (start, end) = match size {
            // To the end of the file.
            0 => (8, rest.len()),
            1 => {
                let Some(long) = rest.get(8..16) else { break };
                (16, u64::from_be_bytes(long.try_into().unwrap_or_default()).min(rest.len() as u64) as usize)
            }
            n => (8, n.min(rest.len() as u64) as usize),
        };
        // One that is cut off counts as far as it goes.
        let Some(body) = rest.get(start..end) else { break };
        match &head[4..] {
            b"jxlc" => return body.into(),
            // In parts, each with its number first.
            b"jxlp" => parts.push(body.get(4..).unwrap_or_default()),
            _ => {}
        }
        rest = &rest[end..];
    }
    if let [part] = parts[..] { part.into() } else { parts.concat().into() }
}

/// Decode the first frame of a JPEG XL picture, in sRGB, to PNG.
pub fn to_png(data: &[u8]) -> Result<Vec<u8>, String> {
    let fail = |e: &dyn std::fmt::Display| format!("Could not read the JPEG XL picture.\n\n{e}");
    let mut image = JxlImage::builder()
        .alloc_tracker(AllocTracker::with_limit(MAX_MEMORY))
        .read(&*codestream(data))
        .map_err(|e| fail(&e))?;
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err("The JPEG XL picture is too large to insert.".into());
    }
    if image.num_loaded_frames() == 0 {
        return Err("The JPEG XL picture is incomplete.".into());
    }
    image.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    let render = image.render_frame(0).map_err(|e| fail(&e))?;
    let mut stream = render.stream();
    let (sw, sh, channels) = (stream.width(), stream.height(), stream.channels() as usize);
    if !(1..=4).contains(&channels) {
        return Err(fail(&"Unsupported channel layout."));
    }
    let mut samples = vec![0u8; sw as usize * sh as usize * channels];
    stream.write_to_buffer(&mut samples);
    // tiny-skia keeps premultiplied RGBA.
    let mut rgba = Vec::with_capacity(sw as usize * sh as usize * 4);
    for px in samples.chunks_exact(channels) {
        let (r, g, b, a) = match *px {
            [v] => (v, v, v, 255),
            [v, a] => (v, v, v, a),
            [r, g, b] => (r, g, b, 255),
            [r, g, b, a] => (r, g, b, a),
            _ => unreachable!(),
        };
        let pre = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        rgba.extend_from_slice(&[pre(r), pre(g), pre(b), a]);
    }
    let size = tiny_skia::IntSize::from_wh(sw, sh).ok_or("The JPEG XL picture is empty.")?;
    tiny_skia::Pixmap::from_vec(rgba, size)
        .ok_or("The JPEG XL picture could not be converted.")?
        .encode_png()
        .map_err(|e| fail(&e))
}
