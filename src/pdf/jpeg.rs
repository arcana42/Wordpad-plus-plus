//! JPEG pictures with four colors, as print shops use them. The system's
//! reader makes them red, green and blue, and can only guess which way
//! around the ink is, which a PDF says itself. So this gives the ink.
//! It reads the usual kind (baseline, 8 bits); pictures of any other kind
//! are left to the system.

struct Part {
    across: usize,
    down: usize,
    quant: usize,
    codes: (usize, usize),
    before: i32,
    wide: usize,
    dots: Vec<u8>,
}
/// For each code of up to 16 bits: how long it is, and what it stands for.
type Codes = Vec<(u8, u8)>;
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u32,
    count: u32,
}
impl Bits<'_> {
    fn need(&mut self, n: u32) {
        while self.count < n {
            let b = match (self.data.get(self.at), self.data.get(self.at + 1)) {
                (Some(0xff), Some(0)) => {
                    self.at += 2;
                    0xff
                }
                // A mark, or the end: zeros from here on.
                (Some(0xff) | None, _) => 0,
                (Some(b), _) => {
                    self.at += 1;
                    *b
                }
            };
            self.held = self.held << 8 | b as u32;
            self.count += 8;
        }
    }
    fn take(&mut self, n: u32) -> i32 {
        if n == 0 {
            return 0;
        }
        self.need(n);
        self.count -= n;
        (self.held >> self.count & ((1 << n) - 1)) as i32
    }
    /// A number of `n` bits, where the lower half is negative.
    fn number(&mut self, n: u32) -> i32 {
        let v = self.take(n);
        if n > 0 && v < 1 << (n - 1) { v - (1 << n) + 1 } else { v }
    }
    fn code(&mut self, codes: &Codes) -> Option<u8> {
        self.need(16);
        let (len, value) = *codes.get((self.held >> (self.count - 16) & 0xffff) as usize)?;
        self.count -= len as u32;
        (len > 0).then_some(value)
    }
}
const ORDER: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52,
    45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];
/// Its width, its height, and four bytes for each dot.
pub fn ink(data: &[u8], most: u64) -> Option<(usize, usize, Vec<u8>)> {
    let word = |at: usize| Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]) as usize);
    let mut quant = vec![[0f32; 64]; 4];
    let mut codes: Vec<Codes> = vec![vec![]; 8];
    let (mut parts, mut size, mut ids): (Vec<Part>, _, Vec<u8>) = (vec![], (0, 0), vec![]);
    let (mut every, mut turned) = (0, false);
    let cosine: [[f32; 8]; 8] = std::array::from_fn(|x| std::array::from_fn(|u| {
        let c = if u == 0 { 0.125f32.sqrt() } else { 0.5 };
        c * ((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.).cos()
    }));
    let mut at = 2;
    loop {
        while *data.get(at)? != 0xff || matches!(*data.get(at + 1)?, 0 | 0xff) {
            at += 1;
        }
        let mark = data[at + 1];
        let end = at + 2 + word(at + 2)?;
        let body = data.get(at + 4..end)?;
        match mark {
            0xdb => {
                let mut b = body;
                while let Some((&how, rest)) = b.split_first() {
                    let len = if how >> 4 > 0 { 128 } else { 64 };
                    let table = rest.get(..len)?;
                    for i in 0..64 {
                        quant[how as usize & 3][ORDER[i] as usize] = if len == 64 { table[i] as f32 } else { (table[i * 2] as u32 * 256 + table[i * 2 + 1] as u32) as f32 };
                    }
                    b = &rest[len..];
                }
            }
            0xc4 => {
                let mut b = body;
                while b.len() > 16 {
                    let table = &mut codes[(b[0] as usize >> 4 & 1) * 4 + (b[0] as usize & 3)];
                    *table = vec![(0, 0); 0x10000];
                    let (mut code, mut next) = (0usize, 17);
                    for len in 1..=16 {
                        for _ in 0..b[len] {
                            let step = 1 << (16 - len);
                            table.get_mut(code..code + step)?.fill((len as u8, *b.get(next)?));
                            (code, next) = (code + step, next + 1);
                        }
                    }
                    b = b.get(next..)?;
                }
            }
            0xc0 | 0xc1 => {
                size = (word(at + 7)?, word(at + 5)?);
                if body.first() != Some(&8) || body.get(5) != Some(&4) || size.0 == 0 || size.1 == 0 || (size.0 * size.1) as u64 > most {
                    return None;
                }
                for c in body.get(6..18)?.chunks(3) {
                    ids.push(c[0]);
                    let (across, down) = (c[1] as usize >> 4, c[1] as usize & 15);
                    if !matches!((across, down), (1..=4, 1..=4)) {
                        return None;
                    }
                    parts.push(Part { across, down, quant: c[2] as usize & 3, codes: (0, 4), before: 0, wide: 0, dots: vec![] });
                }
            }
            // Any other way to pack it.
            0xc2..=0xcf if mark != 0xc8 && mark != 0xcc => return None,
            0xdd => every = word(at + 4)?,
            // Written by Adobe: 2 has the colors turned into brightness and hue.
            0xee => turned = body.starts_with(b"Adobe") && body.get(11) == Some(&2),
            0xda => {
                if parts.len() != 4 || body.first() != Some(&4) {
                    return None;
                }
                for c in body.get(1..9)?.chunks(2) {
                    let i = ids.iter().position(|id| *id == c[0])?;
                    parts[i].codes = (c[1] as usize >> 4 & 3, 4 + (c[1] as usize & 3));
                }
                at = end;
                break;
            }
            0xd9 => return None,
            _ => {}
        }
        at = end;
    }
    let most_across = parts.iter().map(|p| p.across).max()?;
    let most_down = parts.iter().map(|p| p.down).max()?;
    let (columns, rows) = (size.0.div_ceil(most_across * 8), size.1.div_ceil(most_down * 8));
    for p in &mut parts {
        p.wide = columns * p.across * 8;
        p.dots = vec![128; p.wide * rows * p.down * 8];
    }
    let mut bits = Bits { data, at, held: 0, count: 0 };
    'all: for n in 0..columns * rows {
        if every > 0 && n > 0 && n % every == 0 {
            // A mark to go on from.
            while !matches!((data.get(bits.at), data.get(bits.at + 1)), (Some(0xff), Some(0xd0..=0xd7))) {
                if bits.at >= data.len() {
                    break 'all;
                }
                bits.at += 1;
            }
            bits = Bits { data, at: bits.at + 2, held: 0, count: 0 };
            parts.iter_mut().for_each(|p| p.before = 0);
        }
        for p in &mut parts {
            for block in 0..p.across * p.down {
                let mut v = [0f32; 64];
                let Some(len) = bits.code(&codes[p.codes.0]) else { break 'all };
                p.before += bits.number(len.min(15) as u32);
                v[0] = p.before as f32 * quant[p.quant][0];
                let (mut k, mut flat) = (1, true);
                while k < 64 {
                    let Some(c) = bits.code(&codes[p.codes.1]) else { break 'all };
                    let (skip, len) = (c as usize >> 4, c as u32 & 15);
                    if len == 0 && skip < 15 {
                        break;
                    }
                    k += skip;
                    if k > 63 {
                        break;
                    }
                    let to = ORDER[k] as usize;
                    v[to] = bits.number(len) as f32 * quant[p.quant][to];
                    flat = false;
                    k += 1;
                }
                let x0 = (n % columns * p.across + block % p.across) * 8;
                let y0 = (n / columns * p.down + block / p.across) * 8;
                let mut half = [0f32; 64];
                if !flat {
                    for y in 0..8 {
                        for x in 0..8 {
                            half[y * 8 + x] = (0..8).map(|u| cosine[x][u] * v[y * 8 + u]).sum();
                        }
                    }
                }
                for y in 0..8 {
                    for x in 0..8 {
                        let dot = if flat { v[0] / 8. } else { (0..8).map(|u| cosine[y][u] * half[u * 8 + x]).sum() };
                        p.dots[(y0 + y) * p.wide + x0 + x] = (dot + 128.5).clamp(0., 255.) as u8;
                    }
                }
            }
        }
    }
    let mut out = Vec::with_capacity(size.0 * size.1 * 4);
    for y in 0..size.1 {
        for x in 0..size.0 {
            let c: [u8; 4] = std::array::from_fn(|i| {
                let p = &parts[i];
                p.dots[y * p.down / most_down * p.wide + x * p.across / most_across]
            });
            out.extend(if turned {
                let (l, b, r) = (c[0] as f32, c[1] as f32 - 128., c[2] as f32 - 128.);
                let ink = |v: f32| (255.5 - v).clamp(0., 255.) as u8;
                [ink(l + 1.402 * r), ink(l - 0.344136 * b - 0.714136 * r), ink(l + 1.772 * b), c[3]]
            } else {
                c
            });
        }
    }
    Some((size.0, size.1, out))
}
