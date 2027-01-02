//! The pictures of a PDF.
use super::{color::{Rgb, Space}, object::{Doc, Obj, Stream}};
use std::sync::Arc;
use tiny_skia::{IntSize, Pixmap};

const MOST: u64 = 64 << 20;

/// The dots of a picture: one byte for each of its colors.
struct Dots {
    w: usize,
    h: usize,
    parts: usize,
    depth: u32,
    data: Vec<u8>,
    /// Red, green and blue already, whatever the file says.
    ready: bool,
    /// How much of each is seen, where the picture has that itself.
    seen: Option<Vec<u8>>,
}
/// `parts` is 0 where the picture has to tell. `list` is for numbers that
/// stand for colors of a list.
fn dots(doc: &Doc, s: &Stream, parts: usize, list: bool) -> Option<Dots> {
    let d = &s.dict;
    let of = |long: &str, short: &str| doc.of(d, if d.has(long) { long } else { short });
    let (w, h) = (of("Width", "W").int()?, of("Height", "H").int()?);
    if w < 1 || h < 1 || w as u64 * h as u64 > MOST {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let mask = of("ImageMask", "IM") == Obj::Bool(true);
    let mut depth = if mask { 1 } else { of("BitsPerComponent", "BPC").int().unwrap_or(8) as u32 };
    let (mut data, format) = doc.unpacked(s).ok()?;
    let asked = parts;
    let mut parts = parts.max(1);
    let mut ready = false;
    match format {
        None => {}
        Some((name, p)) if matches!(name.as_str(), "CCITTFaxDecode" | "CCF") => {
            data = super::fax::decode(&data, &p, MOST as usize);
            if *p.get("BlackIs1") == Obj::Bool(true) {
                data.iter_mut().for_each(|b| *b = !*b);
            }
            depth = 1;
        }
        Some((name, _)) if matches!(name.as_str(), "DCTDecode" | "DCT") => {
            if parts == 4 {
                if let Some((w, h, data)) = super::jpeg::ink(&data, MOST) {
                    return Some(Dots { w, h, parts, depth: 8, data, ready: false, seen: None });
                }
            }
            // The system reads all others.
            let png = crate::pages::raster_image(&plain_jpeg(&data)?, [0.; 4], 0.).ok()?;
            let map = Pixmap::decode_png(&png).ok()?;
            parts = if parts == 1 { 1 } else { 3 };
            data = map.data().chunks_exact(4).flat_map(|c| c[..parts].to_vec()).collect();
            ready = parts == 3;
            return Some(Dots { w: map.width() as usize, h: map.height() as usize, parts, depth: 8, data, ready, seen: None });
        }
        Some((name, p)) if name == "JBIG2Decode" => {
            let shared = if let Obj::Stream(g) = p.get("JBIG2Globals") { doc.data(g).unwrap_or_default() } else { vec![] };
            let (w, h, mut data) = super::jbig2::decode(&data, &shared, w, h)?;
            data.iter_mut().for_each(|b| *b ^= 1); // Black is 1 there.
            return Some(Dots { w, h, parts: 1, depth: 1, data, ready, seen: None });
        }
        Some((name, _)) if name == "JPXDecode" => {
            let mut p = super::jp2::decode(&data, !list, MOST)?;
            let own = p.parts - p.alpha as usize;
            let used = if (1..=own).contains(&asked) { asked } else if own == 2 { 1 } else { own.min(4) };
            let seen = (p.alpha && of("SMaskInData", "").int().is_some_and(|n| n > 0)).then(|| p.data.iter().skip(own).step_by(p.parts).copied().collect());
            if used != p.parts {
                p.data = p.data.chunks_exact(p.parts).flat_map(|c| c[..used].iter().copied()).collect();
            }
            depth = 8;
            if list && p.bits < 8 {
                // Back to the numbers as they were.
                depth = p.bits.next_power_of_two();
                let most = (1u32 << p.bits) - 1;
                p.data.iter_mut().for_each(|b| *b = ((*b as u32 * most + 127) / 255) as u8);
            }
            return Some(Dots { w: p.w, h: p.h, parts: used, depth, data: p.data, ready, seen });
        }
        Some(_) => return None,
    }
    if !matches!(depth, 1 | 2 | 4 | 8 | 16) {
        return None;
    }
    let row = (w * parts * depth as usize).div_ceil(8);
    data.resize(row * h, if mask { 0xff } else { 0 });
    let out = if depth == 8 {
        data
    } else {
        let mut out = Vec::with_capacity(w * h * parts);
        for line in data.chunks_exact(row) {
            match depth {
                16 => out.extend(line.chunks_exact(2).map(|c| c[0])),
                _ => out.extend((0..w * parts).map(|i| {
                    let bit = i * depth as usize;
                    line[bit / 8] >> (8 - depth as usize - bit % 8) & ((1 << depth) - 1) as u8
                })),
            }
        }
        out
    };
    Some(Dots { w, h, parts, depth: depth.min(8), data: out, ready, seen: None })
}
/// A JPEG without what would turn it: a PDF says itself how pictures stand.
fn plain_jpeg(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = data.get(..2)?.to_vec();
    let mut at = 2;
    while let Some(&[0xff, mark, a, b]) = data.get(at..at + 4) {
        if mark == 0xda {
            break;
        }
        let end = at + 2 + u16::from_be_bytes([a, b]) as usize;
        if mark != 0xe1 {
            out.extend_from_slice(data.get(at..end)?);
        }
        at = end;
    }
    out.extend_from_slice(data.get(at..)?);
    Some(out)
}

/// A picture as it is drawn. One that is a stencil gets the color `ink`.
pub fn read(doc: &Doc, s: &Stream, named: &dyn Fn(&str) -> Obj, ink: Rgb) -> Option<Pixmap> {
    let d = &s.dict;
    let of = |long: &str, short: &str| doc.of(d, if d.has(long) { long } else { short });
    let mut decode: Vec<f32> = of("Decode", "D").array().iter().filter_map(|n| doc.get(n).num()).collect();
    let byte = |v: f32| (v * 255. + 0.5) as u8;
    if of("ImageMask", "IM") == Obj::Bool(true) {
        let p = dots(doc, s, 1, false)?;
        let on = if decode.first() == Some(&1.) { 1 } else { 0 };
        let ink = ink.map(byte);
        let data = p.data.iter().flat_map(|b| if *b == on { [ink[0], ink[1], ink[2], 255] } else { [0; 4] }).collect();
        return Pixmap::from_vec(data, IntSize::from_wh(p.w as u32, p.h as u32)?);
    }
    let space = match of("ColorSpace", "CS") {
        Obj::Null => None,
        o => Some(Space::read(doc, &o, named, 0)),
    };
    let list = matches!(space.as_deref(), Some(Space::Indexed(..)));
    let mut p = dots(doc, s, space.as_ref().map_or(0, |s| s.parts().max(1)), list)?;
    let space = space.filter(|s| p.ready || s.parts() == p.parts).unwrap_or_else(|| Arc::new(match p.parts {
        1 => Space::Gray,
        4 => Space::Cmyk,
        _ => Space::Rgb,
    }));
    // Colors that the system has made of others already.
    if p.parts == 3 && space.parts() == 4 {
        decode.clear();
    }
    let space = if p.ready && !matches!(*space, Space::Rgb | Space::Lab { .. }) { Arc::new(Space::Rgb) } else { space };
    let most = ((1u32 << p.depth) - 1) as f32;
    let ranges: Vec<(f32, f32)> = (0..p.parts).map(|i| match decode.get(i * 2..i * 2 + 2) {
        Some(d) => (d[0], d[1]),
        None => space.range(i, p.depth),
    }).collect();
    let value = |i: usize, b: u8| ranges[i].0 + b as f32 / most * (ranges[i].1 - ranges[i].0);
    let mut rgba = Vec::with_capacity(p.w * p.h * 4);
    if p.parts == 1 {
        let table: Vec<[u8; 3]> = (0..=255u8).map(|b| space.rgb(&[value(0, b)]).map(byte)).collect();
        rgba.extend(p.data.iter().flat_map(|b| {
            let c = table[*b as usize];
            [c[0], c[1], c[2], 255]
        }));
    } else if matches!(*space, Space::Rgb) && decode.is_empty() && p.depth == 8 {
        rgba.extend(p.data.chunks_exact(3).flat_map(|c| [c[0], c[1], c[2], 255]));
    } else {
        let mut last: (Vec<u8>, [u8; 3]) = (vec![], [0; 3]);
        for c in p.data.chunks_exact(p.parts) {
            if last.0 != c {
                let v: Vec<f32> = c.iter().enumerate().map(|(i, b)| value(i, *b)).collect();
                last = (c.to_vec(), space.rgb(&v).map(byte));
            }
            rgba.extend([last.1[0], last.1[1], last.1[2], 255]);
        }
    }
    // Which dots are seen, from another picture or from their color.
    let mut alpha: Option<Dots> = None;
    let mut turned = false;
    if let Some(data) = p.seen.take() {
        alpha = Some(Dots { w: p.w, h: p.h, parts: 1, depth: 8, data, ready: false, seen: None });
    } else if let Obj::Stream(m) = doc.of(d, "SMask") {
        alpha = dots(doc, &m, 1, false);
        turned = doc.of(&m.dict, "Decode").array().first().and_then(Obj::num) == Some(1.);
    } else {
        match doc.of(d, "Mask") {
            Obj::Stream(m) => {
                alpha = dots(doc, &m, 1, false);
                turned = doc.of(&m.dict, "Decode").array().first().and_then(Obj::num) != Some(1.);
            }
            Obj::Array(a) => {
                let r: Vec<u8> = a.iter().filter_map(Obj::num).map(|n| n.clamp(0., 255.) as u8).collect();
                if r.len() == p.parts * 2 {
                    for (c, out) in p.data.chunks_exact(p.parts).zip(rgba.chunks_exact_mut(4)) {
                        if c.iter().enumerate().all(|(i, b)| (r[i * 2]..=r[i * 2 + 1]).contains(b)) {
                            out.fill(0);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let (mut w, mut h) = (p.w, p.h);
    if let Some(a) = alpha {
        let top = ((1u32 << a.depth) - 1) as f32;
        if a.w * a.h > w * h {
            // As fine as the finer of the two.
            let big = (0..a.h).flat_map(|y| (0..a.w).map(move |x| (x, y))).flat_map(|(x, y)| {
                let i = (y * h / a.h * w + x * w / a.w) * 4;
                [rgba[i], rgba[i + 1], rgba[i + 2], 255]
            }).collect();
            (rgba, w, h) = (big, a.w, a.h);
        }
        for y in 0..h {
            for x in 0..w {
                let m = a.data[(y * a.h / h * a.w + x * a.w / w) * a.parts] as f32 / top;
                let m = if turned { 1. - m } else { m };
                for v in &mut rgba[(y * w + x) * 4..][..4] {
                    *v = (*v as f32 * m + 0.5) as u8;
                }
            }
        }
    }
    Pixmap::from_vec(rgba, IntSize::from_wh(w as u32, h as u32)?)
}
/// The picture with every `n` by `n` dots made one: drawn much smaller than it
/// is, it would lose lines.
pub fn smaller(p: Pixmap, n: usize) -> Pixmap {
    let (w, h) = (p.width() as usize, p.height() as usize);
    let (sw, sh) = (w.div_ceil(n), h.div_ceil(n));
    let mut out = Vec::with_capacity(sw * sh * 4);
    for y in 0..sh {
        for x in 0..sw {
            let mut sum = [0u32; 4];
            let mut count = 0;
            for yy in y * n..((y + 1) * n).min(h) {
                for c in p.data()[(yy * w + x * n) * 4..(yy * w + ((x + 1) * n).min(w)) * 4].chunks_exact(4) {
                    sum.iter_mut().zip(c).for_each(|(s, v)| *s += *v as u32);
                    count += 1;
                }
            }
            out.extend(sum.map(|s| ((s + count / 2) / count.max(1)) as u8));
        }
    }
    IntSize::from_wh(sw as u32, sh as u32).and_then(|s| Pixmap::from_vec(out, s)).unwrap_or(p)
}
