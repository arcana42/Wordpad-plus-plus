//! Pictures as fax machines send them (CCITT groups 3 and 4), which many
//! scanned pages are.
use super::object::Dict;

// The codes for how long a run is: 0 to 63, then 64 to 1728 in steps of 64.
// Each has a 1 before it, which tells how long it is.
const WHITE: [u16; 91] = [
    309, 71, 23, 24, 27, 28, 30, 31, 51, 52, 39, 40, 72, 67, 116, 117, 106, 107, 167, 140, 136, 151, 131, 132, 168, 171, 147, 164, 152, 258, 259, 282, 283, 274, 275, 276, 277, 278, 279, 296, 297, 298, 299, 300, 301, 260, 261, 266, 267, 338, 339, 340, 341, 292, 293, 344, 345, 346, 347, 330, 331, 306, 307, 308, 59, 50, 87, 183, 310, 311, 356, 357, 360, 359, 716, 717, 722, 723, 724, 725, 726, 727, 728, 729, 730, 731, 664, 665, 666, 88, 667,
];
const BLACK: [u16; 91] = [
    1079, 10, 7, 6, 11, 19, 18, 35, 69, 68, 132, 133, 135, 260, 263, 536, 1047, 1048, 1032, 2151, 2152, 2156, 2103, 2088, 2071, 2072, 4298, 4299, 4300, 4301, 4200, 4201, 4202, 4203, 4306, 4307, 4308, 4309, 4310, 4311, 4204, 4205, 4314, 4315, 4180, 4181, 4182, 4183, 4196, 4197, 4178, 4179, 4132, 4151, 4152, 4135, 4136, 4184, 4185, 4139, 4140, 4186, 4198, 4199, 1039, 4296, 4297, 4187, 4147, 4148, 4149, 8300, 8301, 8266, 8267, 8268, 8269, 8306, 8307, 8308, 8309, 8310, 8311, 8274, 8275, 8276, 8277, 8282, 8283, 8292, 8293,
];
const LONG: [u16; 13] = [
    2056, 2060, 2061, 4114, 4115, 4116, 4117, 4118, 4119, 4124, 4125, 4126, 4127,
];

struct Bits<'a>(&'a [u8], usize);
impl Bits<'_> {
    /// The next 13 bits, with zeros after the end.
    fn peek(&self) -> usize {
        let byte = |i: usize| self.0.get(self.1 / 8 + i).copied().unwrap_or(0) as usize;
        (byte(0) << 16 | byte(1) << 8 | byte(2)) >> (11 - self.1 % 8) & 0x1fff
    }
    fn over(&self) -> bool {
        self.1 >= self.0.len() * 8
    }
}
/// The run for each 13 bits that can follow, and how long its code is.
fn table(codes: &[u16]) -> Vec<(u16, u8)> {
    let mut out = vec![(0, 0); 0x2000];
    let runs = (0..64).chain((1..=27).map(|i| i * 64));
    for (code, run) in codes.iter().copied().zip(runs).chain(LONG.into_iter().zip((28..).map(|i| i * 64))) {
        let len = code.ilog2();
        let from = ((code as usize) << (13 - len)) & 0x1fff;
        out[from..from + (1 << (13 - len))].fill((run, len as u8));
    }
    out
}
fn run(bits: &mut Bits, table: &[(u16, u8)]) -> Option<usize> {
    let mut all = 0;
    loop {
        let (run, len) = table[bits.peek()];
        if len == 0 {
            return None;
        }
        bits.1 += len as usize;
        all += run as usize;
        if run < 64 {
            return Some(all);
        }
    }
}
/// The dots, 8 in a byte. White is 1. Where it is damaged, it ends.
pub fn decode(data: &[u8], how: &Dict, most: usize) -> Vec<u8> {
    let int = |key: &str, or: i64, most: i64| how.get(key).int().unwrap_or(or).clamp(0, most);
    let wide = int("Columns", 1728, 1 << 16).max(1) as usize;
    let (k, rows) = (how.get("K").int().unwrap_or(0), int("Rows", 0, 1 << 16) as usize);
    let aligned = *how.get("EncodedByteAlign") == super::object::Obj::Bool(true);
    read(data, wide, k, rows, aligned, most).0
}
/// The same with everything said, and with how many bits it took. `k` tells
/// the kind: below 0 is group 4.
pub fn read(data: &[u8], wide: usize, k: i64, rows: usize, aligned: bool, most: usize) -> (Vec<u8>, usize) {
    let tables = [table(&WHITE), table(&BLACK)];
    let mut bits = Bits(data, 0);
    let row = wide.div_ceil(8);
    let mut out: Vec<u8> = vec![];
    // Where the color changes in the line before.
    let mut above: Vec<usize> = vec![];
    while !bits.over() && out.len() + row <= most && (rows == 0 || out.len() / row < rows) {
        if aligned {
            bits.1 = bits.1.next_multiple_of(8);
        }
        let mut flat = k == 0;
        if k >= 0 {
            // The mark for the end of a line: zeros and a one.
            let mut at = Bits(data, bits.1);
            while at.peek() >> 1 == 0 && !at.over() {
                at.1 += 1;
            }
            if at.peek() >> 1 == 1 {
                bits.1 = at.1 + 12;
                if k > 0 {
                    flat = bits.peek() >> 12 == 1;
                    bits.1 += 1;
                }
                if bits.peek() >> 1 == 1 {
                    break; // Several of them end the picture.
                }
            }
        } else if bits.peek() >> 1 == 1 {
            break;
        }
        let mut line: Vec<usize> = vec![];
        let (mut x, mut whole) = (0, true);
        // An imaginary dot before the line is white.
        let mut started = false;
        let mut seen = 0;
        while x < wide {
            let color = line.len() % 2;
            if flat {
                let Some(n) = run(&mut bits, &tables[color]) else {
                    whole = false;
                    break;
                };
                x = (x + n).min(wide);
                line.push(x);
                continue;
            }
            // The first change to the other color after this, above.
            while seen < above.len() && above[seen] <= x && (started || above[seen] != 0) {
                seen += 1;
            }
            let next = seen + (seen % 2 != color) as usize;
            let first = above.get(next).copied().unwrap_or(wide);
            let p = bits.peek();
            let (len, to) = match () {
                _ if p >> 12 == 1 => (1, first as isize),
                _ if p >> 10 == 0b011 => (3, first as isize + 1),
                _ if p >> 10 == 0b010 => (3, first as isize - 1),
                _ if p >> 7 == 0b000011 => (6, first as isize + 2),
                _ if p >> 7 == 0b000010 => (6, first as isize - 2),
                _ if p >> 6 == 0b0000011 => (7, first as isize + 3),
                _ if p >> 6 == 0b0000010 => (7, first as isize - 3),
                _ if p >> 9 == 0b0001 => {
                    bits.1 += 4;
                    x = above.get(next + 1).copied().unwrap_or(wide);
                    started = true;
                    continue;
                }
                _ if p >> 10 == 0b001 => {
                    bits.1 += 3;
                    let two = run(&mut bits, &tables[color]).zip(run(&mut bits, &tables[1 - color]));
                    let Some((a, b)) = two else {
                        whole = false;
                        break;
                    };
                    line.push((x + a).min(wide));
                    line.push((x + a + b).min(wide));
                    x = (x + a + b).min(wide);
                    started = true;
                    continue;
                }
                _ => {
                    whole = false;
                    break;
                }
            };
            bits.1 += len;
            if to < x as isize || to == x as isize && started && len > 1 && line.last() == Some(&x) {
                whole = false;
                break;
            }
            x = (to as usize).min(wide);
            line.push(x);
            started = true;
        }
        if !whole && k < 0 {
            break;
        }
        let from = out.len();
        out.resize(from + row, 0xff);
        for black in line.chunks(2) {
            for x in black[0]..black.get(1).copied().unwrap_or(wide).min(wide) {
                out[from + x / 8] &= !(0x80 >> (x % 8));
            }
        }
        if !whole {
            // On to the next line that begins with a mark.
            while !bits.over() && bits.peek() >> 1 != 1 {
                bits.1 += 1;
            }
        }
        above = line;
    }
    (out, bits.1)
}
