//! How the data of a PDF is packed.
use super::object::{Dict, Obj};
use crate::files::Result;
use std::{cell::Cell, io::Read};

/// The most one stream can hold.
const LIMIT: usize = 256 << 20;
const TOO_LARGE: &str = "A part of this PDF is too large.";

/// Unpacks data, up to a picture format: that is returned with its settings.
/// `whole` becomes false where a part of it is damaged.
pub fn decode(mut data: Vec<u8>, names: &[Obj], whole: &Cell<bool>, params: impl Fn(usize) -> Dict) -> Result<(Vec<u8>, Option<(String, Dict)>)> {
    for (i, name) in names.iter().take(8).enumerate() {
        let p = params(i);
        data = match name.as_name() {
            "FlateDecode" | "Fl" => predicted(inflate(&data, whole)?, &p),
            "LZWDecode" | "LZW" => predicted(lzw(&data, p.get("EarlyChange").int() != Some(0))?, &p),
            "ASCIIHexDecode" | "AHx" => {
                let digits: Vec<u32> = data.iter().take_while(|b| **b != b'>').filter_map(|b| (*b as char).to_digit(16)).collect();
                digits.chunks(2).map(|d| (d[0] * 16 + d.get(1).unwrap_or(&0)) as u8).collect()
            }
            "ASCII85Decode" | "A85" => ascii85(&data),
            "RunLengthDecode" | "RL" => run_length(&data)?,
            "Crypt" => data,
            other => return Ok((data, Some((other.to_owned(), p)))),
        };
    }
    Ok((data, None))
}
/// As far as it can be read: a damaged page is better than none.
fn inflate(data: &[u8], good: &Cell<bool>) -> Result<Vec<u8>> {
    let mut out = vec![];
    let whole = flate2::read::ZlibDecoder::new(data).take(LIMIT as u64 + 1).read_to_end(&mut out);
    if whole.is_err() {
        good.set(false);
    }
    if whole.is_err() && out.is_empty() && data.len() > 2 {
        let _ = flate2::read::DeflateDecoder::new(&data[2..]).take(LIMIT as u64 + 1).read_to_end(&mut out);
    }
    if out.len() > LIMIT { Err(TOO_LARGE.into()) } else { Ok(out) }
}
fn ascii85(data: &[u8]) -> Vec<u8> {
    let (mut out, mut group) = (vec![], vec![]);
    let flush = |g: &mut Vec<u8>, out: &mut Vec<u8>| {
        let n = g.len();
        if n > 1 {
            g.resize(5, 84);
            let v = g.iter().fold(0u32, |v, d| v.wrapping_mul(85).wrapping_add(*d as u32));
            out.extend_from_slice(&v.to_be_bytes()[..n - 1]);
        }
        g.clear();
    };
    for &b in data {
        match b {
            b'~' => break,
            b'z' if group.is_empty() => out.extend([0; 4]),
            b'!'..=b'u' => {
                group.push(b - b'!');
                if group.len() == 5 {
                    flush(&mut group, &mut out);
                }
            }
            _ => {}
        }
    }
    flush(&mut group, &mut out);
    out
}
fn run_length(data: &[u8]) -> Result<Vec<u8>> {
    let (mut out, mut at) = (vec![], 0);
    while let Some(&n) = data.get(at) {
        at += 1;
        match n {
            0..=127 => {
                let end = (at + n as usize + 1).min(data.len());
                out.extend_from_slice(&data[at..end]);
                at = end;
            }
            128 => break,
            _ => {
                out.extend(std::iter::repeat_n(*data.get(at).unwrap_or(&0), 257 - n as usize));
                at += 1;
            }
        }
        if out.len() > LIMIT {
            return Err(TOO_LARGE.into());
        }
    }
    Ok(out)
}
fn lzw(data: &[u8], early: bool) -> Result<Vec<u8>> {
    let mut out: Vec<u8> = vec![];
    // Where each entry is in what is written already, and its length.
    let mut table: Vec<(usize, usize)> = vec![];
    let (mut hold, mut bits, mut width) = (0u32, 0, 9);
    let mut last: Option<(usize, usize)> = None;
    for &b in data {
        hold = hold << 8 | b as u32;
        bits += 8;
        if bits < width {
            continue;
        }
        bits -= width;
        let code = (hold >> bits) as usize & ((1 << width) - 1);
        match code {
            256 => {
                table.clear();
                (width, last) = (9, None);
                continue;
            }
            257 => break,
            _ => {}
        }
        let at = out.len();
        if code < 256 {
            out.push(code as u8);
        } else if let Some(&(from, len)) = table.get(code - 258) {
            for i in from..from + len {
                out.push(out[i]);
            }
        } else if let Some((from, len)) = last {
            for i in from..from + len {
                out.push(out[i]);
            }
            out.push(out[from]);
        } else {
            break;
        }
        if let Some((from, len)) = last {
            if table.len() < 4096 - 258 {
                // The last one and the first letter of this one, side by side.
                table.push((from, len + 1));
            }
        }
        last = Some((at, out.len() - at));
        width = match table.len() + 258 + early as usize + 1 {
            0..=512 => 9,
            513..=1024 => 10,
            1025..=2048 => 11,
            _ => 12,
        };
        if out.len() > LIMIT {
            return Err(TOO_LARGE.into());
        }
    }
    Ok(out)
}
/// Undoes that each row was written as what differs from the one before.
fn predicted(data: Vec<u8>, p: &Dict) -> Vec<u8> {
    let of = |key: &str, usual: i64, most: i64| p.get(key).int().unwrap_or(usual).clamp(1, most) as usize;
    let kind = of("Predictor", 1, 99);
    if kind == 1 {
        return data;
    }
    let (colors, depth, columns) = (of("Colors", 1, 32), of("BitsPerComponent", 8, 16), of("Columns", 1, 1 << 24));
    let step = (colors * depth).div_ceil(8);
    let row = (colors * depth * columns).div_ceil(8);
    if kind == 2 {
        let mut data = data;
        if depth == 8 {
            for line in data.chunks_mut(row) {
                for i in step..line.len() {
                    line[i] = line[i].wrapping_add(line[i - step]);
                }
            }
        }
        return data;
    }
    let mut out = Vec::with_capacity(data.len());
    let mut above = vec![0; row];
    for line in data.chunks(row + 1) {
        let mut now = line[1..].to_vec();
        now.resize(row, 0);
        for i in 0..row {
            let left = if i >= step { now[i - step] } else { 0 };
            let up = above[i];
            let corner = if i >= step { above[i - step] } else { 0 };
            now[i] = now[i].wrapping_add(match line[0] {
                1 => left,
                2 => up,
                3 => ((left as u16 + up as u16) / 2) as u8,
                4 => {
                    let (a, b, c) = (left as i32, up as i32, corner as i32);
                    let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                    if pa <= pb && pa <= pc { left } else if pb <= pc { up } else { corner }
                }
                _ => 0,
            });
        }
        out.extend_from_slice(&now);
        above = now;
    }
    out
}
