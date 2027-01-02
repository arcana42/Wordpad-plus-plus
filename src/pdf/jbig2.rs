//! JBIG2 pictures (ITU-T T.88), which scanners make of pages in black and
//! white. A letter that is on the page many times is stored once.
use super::{fax, mq::Decoder};
use std::{collections::HashMap, rc::Rc};

/// The most dots of one picture, and of all that is made on the way.
const MOST: usize = 128 << 20;
const MOST_SYMBOLS: usize = 1 << 18;

/// A picture with a byte for each dot: 1 is black.
#[derive(Clone, Default)]
struct Map {
    w: usize,
    h: usize,
    d: Vec<u8>,
}
impl Map {
    fn new(w: usize, h: usize, fill: u8) -> Option<Self> {
        (w.checked_mul(h)? <= MOST).then(|| Self { w, h, d: vec![fill; w * h] })
    }
    fn at(&self, x: i64, y: i64) -> usize {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 { 0 } else { self.d[y as usize * self.w + x as usize] as usize }
    }
    /// Puts another on it.
    fn put(&mut self, m: &Map, x: i64, y: i64, how: u8) {
        let (from, to) = ((-x).max(0), (m.w as i64).min(self.w as i64 - x));
        if from >= to {
            return;
        }
        for row in (-y).max(0)..(m.h as i64).min(self.h as i64 - y) {
            let a = &m.d[row as usize * m.w..][from as usize..to as usize];
            let b = &mut self.d[(y + row) as usize * self.w..][(x + from) as usize..(x + to) as usize];
            for (a, b) in a.iter().zip(b) {
                *b = match how {
                    0 => *a | *b,
                    1 => *a & *b,
                    2 => *a ^ *b,
                    3 => 1 ^ *a ^ *b,
                    _ => *a,
                };
            }
        }
    }
    fn part(&self, x: i64, y: i64, w: usize, h: usize) -> Option<Self> {
        let mut out = Self::new(w, h, 0)?;
        out.put(self, -x, -y, 4);
        Some(out)
    }
    /// From 8 dots in a byte, each row in bytes of its own.
    fn unpack(data: &[u8], w: usize, h: usize, black: u8) -> Option<Self> {
        let mut out = Self::new(w, h, 0)?;
        let row = w.div_ceil(8);
        for (i, d) in out.d.iter_mut().enumerate() {
            let b = data.get(i / w * row + i % w / 8).copied().unwrap_or(if black == 1 { 0 } else { 0xff });
            *d = (b >> (7 - i % w % 8) & 1 == black) as u8;
        }
        Some(out)
    }
}

// ----- Numbers ------------------------------------------------------------------

/// The lowest number of a range, how long its code is, and how many bits come
/// after that. These two mark what goes down without end, and "nothing more".
type Row = (i32, u8, u8);
const DOWN: u8 = 33;
const NONE: u8 = 34;
/// The tables that every reader has (annex B).
const STANDARD: [&[Row]; 15] = [
    &[(0, 1, 4), (16, 2, 8), (272, 3, 16), (65808, 3, 32)],
    &[(0, 1, 0), (1, 2, 0), (2, 3, 0), (3, 4, 3), (11, 5, 6), (75, 6, 32), (0, 6, NONE)],
    &[(-256, 8, 8), (0, 1, 0), (1, 2, 0), (2, 3, 0), (3, 4, 3), (11, 5, 6), (-257, 8, DOWN), (75, 7, 32), (0, 6, NONE)],
    &[(1, 1, 0), (2, 2, 0), (3, 3, 0), (4, 4, 3), (12, 5, 6), (76, 5, 32)],
    &[(-255, 7, 8), (1, 1, 0), (2, 2, 0), (3, 3, 0), (4, 4, 3), (12, 5, 6), (-256, 7, DOWN), (76, 6, 32)],
    &[
        (-2048, 5, 10), (-1024, 4, 9), (-512, 4, 8), (-256, 4, 7), (-128, 5, 6), (-64, 5, 5), (-32, 4, 5), (0, 2, 7), (128, 3, 7), (256, 3, 8), (512, 4, 9), (1024, 4, 10),
        (-2049, 6, DOWN), (2048, 6, 32),
    ],
    &[
        (-1024, 4, 9), (-512, 3, 8), (-256, 4, 7), (-128, 5, 6), (-64, 5, 5), (-32, 4, 5), (0, 4, 5), (32, 5, 5), (64, 5, 6), (128, 4, 7), (256, 3, 8), (512, 3, 9), (1024, 3, 10),
        (-1025, 5, DOWN), (2048, 5, 32),
    ],
    &[
        (-15, 8, 3), (-7, 9, 1), (-5, 8, 1), (-3, 9, 0), (-2, 7, 0), (-1, 4, 0), (0, 2, 1), (2, 5, 0), (3, 6, 0), (4, 3, 4), (20, 6, 1), (22, 4, 4), (38, 4, 5), (70, 5, 6),
        (134, 5, 7), (262, 6, 7), (390, 7, 8), (646, 6, 10), (-16, 9, DOWN), (1670, 9, 32), (0, 2, NONE),
    ],
    &[
        (-31, 8, 4), (-15, 9, 2), (-11, 8, 2), (-7, 9, 1), (-5, 7, 1), (-3, 4, 1), (-1, 3, 1), (1, 3, 1), (3, 5, 1), (5, 6, 1), (7, 3, 5), (39, 6, 2), (43, 4, 5), (75, 4, 6),
        (139, 5, 7), (267, 5, 8), (523, 6, 8), (779, 7, 9), (1291, 6, 11), (-32, 9, DOWN), (3339, 9, 32), (0, 2, NONE),
    ],
    &[
        (-21, 7, 4), (-5, 8, 0), (-4, 7, 0), (-3, 5, 0), (-2, 2, 2), (2, 5, 0), (3, 6, 0), (4, 7, 0), (5, 8, 0), (6, 2, 6), (70, 5, 5), (102, 6, 5), (134, 6, 6), (198, 6, 7),
        (326, 6, 8), (582, 6, 9), (1094, 6, 10), (2118, 7, 11), (-22, 8, DOWN), (4166, 8, 32), (0, 2, NONE),
    ],
    &[(1, 1, 0), (2, 2, 1), (4, 4, 0), (5, 4, 1), (7, 5, 1), (9, 5, 2), (13, 6, 2), (17, 7, 2), (21, 7, 3), (29, 7, 4), (45, 7, 5), (77, 7, 6), (141, 7, 32)],
    &[(1, 1, 0), (2, 2, 0), (3, 3, 1), (5, 5, 0), (6, 5, 1), (8, 6, 1), (10, 7, 0), (11, 7, 1), (13, 7, 2), (17, 7, 3), (25, 7, 4), (41, 8, 5), (73, 8, 32)],
    &[(1, 1, 0), (2, 3, 0), (3, 4, 0), (4, 5, 0), (5, 4, 1), (7, 3, 3), (15, 6, 1), (17, 6, 2), (21, 6, 3), (29, 6, 4), (45, 6, 5), (77, 7, 6), (141, 7, 32)],
    &[(-2, 3, 0), (-1, 3, 0), (0, 1, 0), (1, 3, 0), (2, 3, 0)],
    &[
        (-24, 7, 4), (-8, 6, 2), (-4, 5, 1), (-2, 4, 0), (-1, 3, 0), (0, 1, 0), (1, 3, 0), (2, 4, 0), (3, 5, 1), (5, 6, 2), (9, 7, 4), (-25, 7, DOWN), (25, 7, 32),
    ],
];
/// Rows by the length of their code; codes of one length follow each other.
struct Codes {
    rows: Vec<Row>,
    /// For each length: the first code, and which rows have it.
    first: Vec<(u32, usize, usize)>,
}
impl Codes {
    fn new(rows: &[Row]) -> Self {
        let mut out = Self { rows: vec![], first: vec![] };
        let mut code = 0u32;
        for len in 0..=rows.iter().map(|r| r.1).max().unwrap_or(0) {
            let from = out.rows.len();
            if len > 0 {
                out.rows.extend(rows.iter().filter(|r| r.1 == len));
            }
            let count = out.rows.len() - from;
            code = code.wrapping_shl(1);
            out.first.push((code, from, count));
            code = code.wrapping_add(count as u32);
        }
        out
    }
    fn standard(n: usize) -> Rc<Self> {
        Rc::new(Self::new(STANDARD[n - 1]))
    }
}
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}
impl<'a> Bits<'a> {
    fn take(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = v << 1 | (*self.data.get(self.at / 8)? >> (7 - self.at % 8) & 1) as u32;
            self.at += 1;
        }
        Some(v)
    }
    fn align(&mut self) {
        self.at = self.at.next_multiple_of(8);
    }
    fn rest(&self) -> &'a [u8] {
        self.data.get(self.at / 8..).unwrap_or(&[])
    }
    /// A number, or None for "nothing more".
    fn number(&mut self, codes: &Codes) -> Option<Option<i32>> {
        let mut code = 0u32;
        for (first, from, count) in &codes.first[1..] {
            code = code << 1 | self.take(1)?;
            if code.wrapping_sub(*first) < *count as u32 {
                let (low, _, more) = codes.rows[from + (code - first) as usize];
                return Some(match more {
                    NONE => None,
                    DOWN => Some(low.wrapping_sub(self.take(32)? as i32)),
                    n => Some(low.wrapping_add(self.take(n as u32)? as i32)),
                });
            }
        }
        None
    }
}
// Each kind of number is learned about for itself (annex A).
const DT: usize = 0;
const FS: usize = 1;
const DS: usize = 2;
const IT: usize = 3;
const RI: usize = 4;
const RDW: usize = 5;
const RDX: usize = 7;
const RDY: usize = 8;
const DH: usize = 9;
const DW: usize = 10;
const AI: usize = 11;
const EX: usize = 12;
/// What was learned about what comes next.
struct Learned {
    dots: Vec<u8>,
    finer: Vec<u8>,
    numbers: Vec<u8>,
    names: Vec<u8>,
}
impl Learned {
    fn new() -> Self {
        Self { dots: vec![0; 1 << 16], finer: vec![0; 1 << 13], numbers: vec![0; 13 * 512], names: vec![] }
    }
}
fn number(d: &mut Decoder, numbers: &mut [u8], kind: usize) -> Option<Option<i32>> {
    if d.past > 64 {
        return None; // It was over long ago.
    }
    let mine = &mut numbers[kind * 512..][..512];
    let mut before = 1usize;
    let mut bit = |d: &mut Decoder| {
        let b = d.bit(&mut mine[before]);
        before = if before < 256 { before << 1 | b as usize } else { (before << 1 | b as usize) & 511 | 256 };
        b
    };
    let minus = bit(d);
    let (mut bits, mut low) = (32, 4436);
    for (n, from) in [(2, 0), (4, 4), (6, 20), (8, 84), (12, 340)] {
        if bit(d) == 0 {
            (bits, low) = (n, from);
            break;
        }
    }
    let v = (0..bits).fold(0u32, |v, _| v << 1 | bit(d)).wrapping_add(low) as i32;
    Some(match (minus, v) {
        (1, 0) => None,
        (1, _) => Some(v.wrapping_neg()),
        _ => Some(v),
    })
}
fn name(d: &mut Decoder, names: &mut Vec<u8>, bits: u32) -> usize {
    names.resize(names.len().max(2 << bits), 0);
    let mut v = 1;
    for _ in 0..bits {
        v = v << 1 | d.bit(&mut names[v]) as usize;
    }
    v - (1 << bits)
}
/// How many bits tell so many things apart.
fn bits_for(n: usize) -> u32 {
    n.max(1).next_power_of_two().trailing_zeros()
}

// ----- Pictures ------------------------------------------------------------------

type Spot = (i16, i16);
/// How a dot is guessed from others: those of the same line and of two above.
/// The spots that a file can move are at the numbers of the second list.
const TEMPLATES: [(&[Spot], &[usize], u16); 4] = [
    (
        &[(-1, 0), (-2, 0), (-3, 0), (-4, 0), (3, -1), (2, -1), (1, -1), (0, -1), (-1, -1), (-2, -1), (-3, -1), (2, -2), (1, -2), (0, -2), (-1, -2), (-2, -2)],
        &[4, 10, 11, 15],
        0x9b25,
    ),
    (&[(-1, 0), (-2, 0), (-3, 0), (3, -1), (2, -1), (1, -1), (0, -1), (-1, -1), (-2, -1), (2, -2), (1, -2), (0, -2), (-1, -2)], &[3], 0x0795),
    (&[(-1, 0), (-2, 0), (2, -1), (1, -1), (0, -1), (-1, -1), (-2, -1), (1, -2), (0, -2), (-1, -2)], &[2], 0x00e5),
    (&[(-1, 0), (-2, 0), (-3, 0), (-4, 0), (2, -1), (1, -1), (0, -1), (-1, -1), (-2, -1), (-3, -1)], &[4], 0x0195),
];
struct Generic<'a> {
    template: usize,
    /// Lines can be told to be like the one above.
    typical: bool,
    moved: &'a [Spot],
    skip: Option<&'a Map>,
}
fn generic(d: &mut Decoder, dots: &mut [u8], w: usize, h: usize, how: &Generic) -> Option<Map> {
    if w == 0 || h == 0 {
        return Map::new(w, h, 0);
    }
    let (spots, free, same) = TEMPLATES[how.template];
    let mut spots = spots.to_vec();
    for (i, to) in free.iter().zip(how.moved) {
        spots[*i] = *to;
    }
    // With white around it, so that every spot is inside.
    let left = spots.iter().map(|s| -s.0 as i64).max()?.max(0) as usize;
    let right = spots.iter().map(|s| s.0 as i64).max()?.max(0) as usize;
    let top = spots.iter().map(|s| -s.1 as i64).max()?.max(0) as usize;
    let wide = left + w + right;
    let mut all = Map::new(wide, top + h, 0)?;
    if spots.iter().any(|s| s.1 > 0 || s.1 == 0 && s.0 >= 0) {
        return None; // Only what was read before it can tell.
    }
    let back: Vec<usize> = spots.iter().map(|s| (-(s.1 as isize) * wide as isize - s.0 as isize) as usize).collect();
    let mut like = 0;
    for y in 0..h {
        let line = (top + y) * wide + left;
        if d.past > 1024 {
            break;
        }
        if how.typical {
            like ^= d.bit(&mut dots[same as usize]);
            if like == 1 {
                if y > 0 {
                    all.d.copy_within(line - wide..line - wide + w, line);
                }
                continue;
            }
        }
        for x in 0..w {
            if how.skip.is_some_and(|s| s.d[y * w + x] == 1) {
                continue;
            }
            let seen = &all.d[..line + x];
            let context = back.iter().enumerate().fold(0, |c, (i, b)| c | (seen[line + x - b] as usize) << i);
            all.d[line + x] = d.bit(&mut dots[context]) as u8;
        }
    }
    all.part(left as i64, top as i64, w, h)
}
/// A picture that is close to another, moved by `dx` and `dy`.
#[allow(clippy::too_many_arguments)]
fn refine(d: &mut Decoder, finer: &mut [u8], w: usize, h: usize, old: &Map, (dx, dy): (i64, i64), template: usize, typical: bool, moved: &[Spot]) -> Option<Map> {
    let mut out = Map::new(w, h, 0)?;
    let spot = |i: usize| moved.get(i).map_or((-1, -1), |s| (s.0 as i64, s.1 as i64));
    let (a, b) = (spot(0), spot(1));
    let mut like = 0;
    for y in 0..h as i64 {
        if d.past > 1024 {
            break;
        }
        if typical {
            like ^= d.bit(&mut finer[if template == 0 { 0x100 } else { 0x80 }]);
        }
        for x in 0..w as i64 {
            let (ox, oy) = (x - dx, y - dy);
            let was = |i: i64, j: i64| old.at(ox + i, oy + j);
            if like == 1 {
                let middle = was(0, 0);
                if (-1..2).all(|j| (-1..2).all(|i| was(i, j) == middle)) {
                    out.d[y as usize * w + x as usize] = middle as u8;
                    continue;
                }
            }
            let now = |i: i64, j: i64| out.at(x + i, y + j);
            let context = if template == 0 {
                let new = now(-1, 0) | now(1, -1) << 1 | now(0, -1) << 2 | now(a.0, a.1) << 3;
                let around = was(1, 1) << 4 | was(0, 1) << 5 | was(-1, 1) << 6 | was(1, 0) << 7 | was(0, 0) << 8 | was(-1, 0) << 9 | was(1, -1) << 10 | was(0, -1) << 11;
                new | around | was(b.0, b.1) << 12
            } else {
                let new = now(-1, 0) | now(1, -1) << 1 | now(0, -1) << 2 | now(-1, -1) << 3;
                new | was(1, 1) << 4 | was(0, 1) << 5 | was(1, 0) << 6 | was(0, 0) << 7 | was(-1, 0) << 8 | was(0, -1) << 9
            };
            out.d[y as usize * w + x as usize] = d.bit(&mut finer[context]) as u8;
        }
    }
    Some(out)
}
/// Fax lines, and how many bytes they took.
fn lines(data: &[u8], w: usize, h: usize) -> Option<(Map, usize)> {
    let (dots, mut at) = fax::read(data, w.max(1), -1, h, false, MOST);
    let mut b = Bits { data, at };
    if h > 0 && b.take(24) == Some(0x1001) {
        at = b.at; // The mark for the end.
    }
    Some((Map::unpack(&dots, w, h, 0)?, at.div_ceil(8)))
}

/// How the letters of a text stand.
struct Text<'a> {
    refined: bool,
    strips: u32,
    corner: u8,
    turned: bool,
    how: u8,
    fill: u8,
    gap: i32,
    template: usize,
    moved: &'a [Spot],
    count: usize,
    bits: u32,
    /// For numbers written with codes: of letters, and of FS, DS, DT, RDW,
    /// RDH, RDX, RDY and the size.
    codes: Option<(&'a Codes, &'a [Rc<Codes>])>,
}
/// Where numbers come from: one of the two ways to pack them.
enum From2<'a, 'b> {
    Learned(&'b mut Decoder<'a>),
    Coded(&'b mut Bits<'a>),
}
fn text(from: &mut From2, l: &mut Learned, w: usize, h: usize, letters: &[Rc<Map>], how: &Text, budget: &mut usize) -> Option<Map> {
    let mut out = Map::new(w, h, how.fill)?;
    let get = |from: &mut From2, l: &mut Learned, kind: usize, code: usize| match from {
        From2::Learned(d) => number(d, &mut l.numbers, kind),
        From2::Coded(b) => b.number(&how.codes?.1[code]),
    };
    let strips = 1i64 << how.strips;
    let mut t = -(get(from, l, DT, 2)?? as i64) * strips;
    let (mut first, mut n) = (0i64, 0);
    while n < how.count {
        t += get(from, l, DT, 2)?? as i64 * strips;
        first += get(from, l, FS, 0)?? as i64;
        let mut s = first;
        loop {
            let place = match from {
                _ if how.strips == 0 => 0,
                From2::Learned(d) => number(d, &mut l.numbers, IT)??,
                From2::Coded(b) => b.take(how.strips)? as i32,
            };
            let at = t + place as i64;
            let (letter, better) = match from {
                From2::Learned(d) => (name(d, &mut l.names, how.bits), how.refined && number(d, &mut l.numbers, RI)?? != 0),
                From2::Coded(b) => (b.number(how.codes?.0)?? as usize, how.refined && b.take(1)? == 1),
            };
            let mut m = letters.get(letter)?.clone();
            if better {
                let mut v = [0i64; 4];
                for (i, v) in v.iter_mut().enumerate() {
                    *v = get(from, l, RDW + i, 3 + i)?? as i64;
                }
                let size = |a: usize, b: i64| usize::try_from(a as i64 + b).ok();
                let (rw, rh) = (size(m.w, v[0])?, size(m.h, v[1])?);
                *budget = budget.checked_sub(rw.checked_add(8)?.checked_mul(rh)?)?;
                let by = ((v[0] >> 1) + v[2], (v[1] >> 1) + v[3]);
                m = Rc::new(match from {
                    From2::Learned(d) => refine(d, &mut l.finer, rw, rh, &m, by, how.template, false, how.moved)?,
                    From2::Coded(b) => {
                        let len = b.number(&how.codes?.1[7])?? as usize;
                        b.align();
                        let data = b.rest();
                        b.at = b.at.checked_add(len.checked_mul(8)?)?;
                        refine(&mut Decoder::new(data.get(..len)?), &mut l.finer, rw, rh, &m, by, how.template, false, how.moved)?
                    }
                });
            }
            *budget = budget.checked_sub(m.d.len().min(out.d.len()) + 16)?;
            // Bottom left, top left, bottom right, top right.
            let (right, bottom) = (how.corner > 1, how.corner % 2 == 0);
            let (mw, mh) = (m.w as i64, m.h as i64);
            let long = if how.turned { mh } else { mw } - 1;
            let far = if how.turned { bottom } else { right };
            if far {
                s += long;
            }
            let (x, y) = if how.turned { (at, s) } else { (s, at) };
            out.put(&m, if right { x - mw + 1 } else { x }, if bottom { y - mh + 1 } else { y }, how.how);
            if !far {
                s += long;
            }
            n += 1;
            match get(from, l, DS, 1)? {
                Some(ds) => s += ds as i64 + how.gap as i64,
                None => break,
            }
            if n >= how.count {
                break;
            }
        }
    }
    Some(out)
}

// ----- The file ------------------------------------------------------------------

/// Reads whole bytes.
struct Bytes<'a>(&'a [u8]);
impl<'a> Bytes<'a> {
    fn cut(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn uint(&mut self, n: usize) -> Option<usize> {
        Some(self.cut(n)?.iter().fold(0, |v, b| v << 8 | *b as usize))
    }
    fn spots(&mut self, n: usize) -> Option<Vec<Spot>> {
        Some(self.cut(n * 2)?.chunks(2).map(|c| (c[0] as i8 as i16, c[1] as i8 as i16)).collect())
    }
}
struct Dictionary {
    letters: Vec<Rc<Map>>,
    /// What it learned, for one that goes on from it.
    kept: Option<(Vec<u8>, Vec<u8>)>,
}
enum Made {
    Letters(Dictionary),
    Patterns(Vec<Rc<Map>>),
    Region(Map),
    Codes(Rc<Codes>),
}
#[derive(Default)]
struct Page {
    map: Map,
    fill: u8,
    /// It grows as its parts come.
    open: bool,
}
struct Reader {
    made: HashMap<u32, Made>,
    page: Option<Page>,
    budget: usize,
}
struct Header {
    number: u32,
    kind: u8,
    uses: Vec<u32>,
    len: usize,
}
fn header(b: &mut Bytes) -> Option<Header> {
    let number = b.uint(4)? as u32;
    let flags = b.uint(1)?;
    let mut count = b.uint(1)?;
    if count >> 5 == 7 {
        count = (count & 31) << 24 | b.uint(3)?;
        b.cut(count / 8 + 1)?;
    } else {
        count >>= 5;
    }
    let size = if number <= 256 { 1 } else if number <= 65536 { 2 } else { 4 };
    let uses = Bytes(b.cut(count.checked_mul(size)?)?).0.chunks(size).map(|c| c.iter().fold(0, |v, b| v << 8 | *b as u32)).collect();
    b.uint(if flags & 0x40 != 0 { 4 } else { 1 })?;
    Some(Header { number, kind: flags as u8 & 63, uses, len: b.uint(4)? })
}
/// The dots of a picture as it is in a PDF, one byte each: 1 is black.
/// `shared` is what it has in common with others.
pub fn decode(data: &[u8], shared: &[u8], w: usize, h: usize) -> Option<(usize, usize, Vec<u8>)> {
    let mut r = Reader { made: HashMap::new(), page: None, budget: w.saturating_mul(h).saturating_mul(8).saturating_add(48 << 20).min(MOST * 2) };
    r.segments(shared);
    r.segments(data);
    let mut page = r.page?;
    if page.open && page.map.h < h && page.map.w == w {
        page.map = page.map.part(0, 0, w, h)?;
    }
    Some((page.map.w, page.map.h, page.map.d))
}
impl Reader {
    /// Reads as far as it makes sense. A part that doesn't is left out.
    fn segments(&mut self, data: &[u8]) {
        let mut b = Bytes(data);
        while let Some(head) = header(&mut b) {
            let len = if head.len == 0xffff_ffff { endless(b.0).unwrap_or(b.0.len()) } else { head.len.min(b.0.len()) };
            let Some(body) = b.cut(len) else { return };
            if head.kind == 51 {
                return;
            }
            let _ = self.segment(&head, body, head.len == 0xffff_ffff);
        }
    }
    fn segment(&mut self, head: &Header, data: &[u8], endless: bool) -> Option<()> {
        let mut b = Bytes(data);
        match head.kind {
            0 => {
                let made = self.dictionary(&mut b, head)?;
                self.made.insert(head.number, Made::Letters(made));
            }
            16 => {
                let made = self.patterns(&mut b)?;
                self.made.insert(head.number, Made::Patterns(made));
            }
            53 => {
                let made = codes(&mut b)?;
                self.made.insert(head.number, Made::Codes(Rc::new(made)));
            }
            48 => {
                let (w, h) = (b.uint(4)?, b.uint(4)?);
                b.cut(8)?;
                let fill = b.uint(1)? as u8 >> 2 & 1;
                let open = h == 0xffff_ffff;
                self.page = Some(Page { map: Map::new(w, if open { 0 } else { h }, fill)?, fill, open });
            }
            // The end of a stripe: how far down the page is.
            50 => {
                let to = b.uint(4)?.checked_add(1)?;
                let page = self.page.as_mut().filter(|p| p.open)?;
                page.grow(to);
            }
            4 | 6 | 7 | 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 => {
                let (w, mut h, x, y) = (b.uint(4)?, b.uint(4)?, b.uint(4)? as i32 as i64, b.uint(4)? as i32 as i64);
                let how = b.uint(1)? as u8 & 7;
                if endless {
                    // How many lines there are comes at the end.
                    let (rest, count) = b.0.split_last_chunk::<4>()?;
                    h = h.min(u32::from_be_bytes(*count) as usize);
                    b = Bytes(rest);
                }
                self.budget = self.budget.checked_sub(w.checked_add(8)?.checked_mul(h)?)?;
                let map = match head.kind {
                    4..=7 => self.text(&mut b, head, w, h)?,
                    20..=23 => self.halftone(&mut b, head, w, h)?,
                    36..=39 => plain(&mut b, w, h)?,
                    _ => {
                        let flags = b.uint(1)?;
                        let template = flags & 1;
                        let moved = b.spots(if template == 0 { 2 } else { 0 })?;
                        let old = head.uses.iter().find_map(|n| if let Some(Made::Region(m)) = self.made.get(n) { Some(m.clone()) } else { None });
                        let old = match old {
                            Some(m) => m,
                            None => self.page.as_ref()?.map.part(x, y, w, h)?,
                        };
                        refine(&mut Decoder::new(b.0), &mut Learned::new().finer, w, h, &old, (0, 0), template, flags & 2 != 0, &moved)?
                    }
                };
                if matches!(head.kind, 4 | 20 | 36 | 40) {
                    self.made.insert(head.number, Made::Region(map));
                } else {
                    let page = self.page.as_mut()?;
                    if page.open {
                        page.grow((y + h as i64).max(0) as usize);
                    }
                    page.map.put(&map, x, y, how);
                }
            }
            _ => {}
        }
        Some(())
    }
    fn letters(&self, head: &Header) -> Vec<Rc<Map>> {
        head.uses.iter().filter_map(|n| if let Some(Made::Letters(d)) = self.made.get(n) { Some(d.letters.iter().cloned()) } else { None }).flatten().collect()
    }
    /// The code tables that a number of choices stand for. The last of each
    /// kind is one of the file's own, taken in order.
    fn tables(&self, head: &Header, choices: &[(usize, &[usize])]) -> Option<Vec<Rc<Codes>>> {
        let mut own = head.uses.iter().filter_map(|n| if let Some(Made::Codes(c)) = self.made.get(n) { Some(c.clone()) } else { None });
        choices.iter().map(|(n, list)| list.get(*n).map(|t| Codes::standard(*t)).or_else(|| own.next())).collect()
    }
    fn dictionary(&mut self, b: &mut Bytes, head: &Header) -> Option<Dictionary> {
        let flags = b.uint(2)?;
        let (coded, joined) = (flags & 1 != 0, flags & 2 != 0);
        let (template, finer) = (flags >> 10 & 3, flags >> 12 & 1);
        let moved = b.spots(if coded { 0 } else { TEMPLATES[template].1.len() })?;
        let nearer = b.spots(if joined && finer == 0 { 2 } else { 0 })?;
        let (out, new) = (b.uint(4)?, b.uint(4)?);
        let mut letters = self.letters(head);
        let old = letters.len();
        if new > MOST_SYMBOLS || old > MOST_SYMBOLS || out > old + new {
            return None;
        }
        let tables = if coded { self.tables(head, &[(flags >> 2 & 3, &[4, 5]), (flags >> 4 & 3, &[2, 3]), (flags >> 6 & 1, &[1]), (flags >> 7 & 1, &[1])])? } else { vec![] };
        let mut l = Learned::new();
        if flags & 0x100 != 0 {
            let before = head.uses.iter().rev().find_map(|n| if let Some(Made::Letters(d)) = self.made.get(n) { d.kept.clone() } else { None });
            if let Some(k) = before {
                (l.dots, l.finer) = k;
            }
        }
        let mut bits = Bits { data: b.0, at: 0 };
        let mut d = Decoder::new(if coded { &[] } else { b.0 });
        let len = bits_for(old + new).max(coded as u32);
        // Letters made of others are packed like a text of its own.
        let fixed = [6, 8, 11, 15, 15, 15, 15, 1].map(|n| if coded && joined { Codes::standard(n) } else { Rc::new(Codes::new(&[])) });
        let ids = Codes::new(&if coded && joined { (0..old + new).map(|i| (i as i32, len as u8, 0)).collect::<Vec<_>>() } else { vec![] });
        let (mut high, mut made) = (0i64, 0);
        while made < new {
            // One can be without any letters, but not all of them.
            self.budget = self.budget.checked_sub(50)?;
            high += if coded { bits.number(&tables[0]) } else { number(&mut d, &mut l.numbers, DH) }?? as i64;
            let h = usize::try_from(high).ok()?;
            let (mut wide, mut all) = (0i64, 0usize);
            let mut widths = vec![];
            while let Some(dw) = if coded { bits.number(&tables[1]) } else { number(&mut d, &mut l.numbers, DW) }? {
                if made + widths.len() >= new {
                    return None;
                }
                wide += dw as i64;
                let w = usize::try_from(wide).ok()?;
                all = all.checked_add(w)?;
                // With what is around it on the way.
                self.budget = self.budget.checked_sub(w.checked_add(16)?.checked_mul(h.checked_add(4)?)?)?;
                if coded && !joined {
                    widths.push(w);
                    continue;
                }
                let map = if !joined {
                    generic(&mut d, &mut l.dots, w, h, &Generic { template, typical: false, moved: &moved, skip: None })?
                } else {
                    let count = if coded { bits.number(&tables[3]) } else { number(&mut d, &mut l.numbers, AI) }??;
                    if count == 1 {
                        let (id, x, y) = if coded {
                            (bits.take(len)? as usize, bits.number(&fixed[5])??, bits.number(&fixed[6])??)
                        } else {
                            (name(&mut d, &mut l.names, len), number(&mut d, &mut l.numbers, RDX)??, number(&mut d, &mut l.numbers, RDY)??)
                        };
                        let from = letters.get(id)?.clone();
                        let by = (x as i64, y as i64);
                        if coded {
                            let size = bits.number(&fixed[7])?? as usize;
                            bits.align();
                            let data = bits.rest().get(..size)?;
                            bits.at += size * 8;
                            refine(&mut Decoder::new(data), &mut l.finer, w, h, &from, by, finer, false, &nearer)?
                        } else {
                            refine(&mut d, &mut l.finer, w, h, &from, by, finer, false, &nearer)?
                        }
                    } else {
                        let how = Text {
                            refined: true,
                            strips: 0,
                            corner: 1,
                            turned: false,
                            how: 0,
                            fill: 0,
                            gap: 0,
                            template: finer,
                            moved: &nearer,
                            count: usize::try_from(count).ok()?,
                            bits: len,
                            codes: coded.then_some((&ids, &fixed)),
                        };
                        let mut from = if coded { From2::Coded(&mut bits) } else { From2::Learned(&mut d) };
                        text(&mut from, &mut l, w, h, &letters, &how, &mut self.budget)?
                    }
                };
                letters.push(Rc::new(map));
                made += 1;
            }
            if coded && !joined {
                // All letters of one height are one picture.
                let size = bits.number(&tables[2])?? as usize;
                bits.align();
                let row = if size == 0 {
                    let len = all.div_ceil(8).checked_mul(h)?;
                    let data = bits.rest().get(..len)?;
                    bits.at += len * 8;
                    Map::unpack(data, all, h, 1)?
                } else {
                    let data = bits.rest().get(..size)?;
                    bits.at += size * 8;
                    lines(data, all, h)?.0
                };
                let mut x = 0;
                for w in &widths {
                    letters.push(Rc::new(row.part(x, 0, *w, h)?));
                    x += *w as i64;
                }
                made += widths.len();
            }
        }
        // Which of them others can use: runs of no and yes, by turns.
        let (mut kept, mut at, mut yes, mut empty) = (vec![], 0usize, false, 0);
        let one = Codes::standard(1);
        while at < letters.len() {
            let run = usize::try_from(if coded { bits.number(&one) } else { number(&mut d, &mut l.numbers, EX) }??).ok()?;
            empty = if run == 0 { empty + 1 } else { 0 };
            if empty > 4 {
                return None;
            }
            let part = letters.get(at..at.checked_add(run)?)?;
            if yes {
                kept.extend_from_slice(part);
            }
            at += run;
            yes = !yes;
        }
        Some(Dictionary { letters: kept, kept: (flags & 0x200 != 0).then_some((l.dots, l.finer)) })
    }
    fn text(&mut self, b: &mut Bytes, head: &Header, w: usize, h: usize) -> Option<Map> {
        let flags = b.uint(2)?;
        let coded = flags & 1 != 0;
        let refined = flags & 2 != 0;
        let choice = if coded { b.uint(2)? } else { 0 };
        let template = flags >> 15 & 1;
        let moved = b.spots(if refined && template == 0 { 2 } else { 0 })?;
        let count = b.uint(4)?;
        let letters = self.letters(head);
        let mut l = Learned::new();
        let mut bits = Bits { data: b.0, at: 0 };
        let mut d = Decoder::new(if coded { &[] } else { b.0 });
        let two = |n: usize| choice >> n & 3;
        let tables = if coded {
            self.tables(head, &[
                (two(0), &[6, 7]), (two(2), &[8, 9, 10]), (two(4), &[11, 12, 13]), (two(6), &[14, 15]), (two(8), &[14, 15]), (two(10), &[14, 15]), (two(12), &[14, 15]),
                (choice >> 14 & 1, &[1]),
            ])?
        } else {
            vec![]
        };
        let ids = if coded { names(&mut bits, letters.len())? } else { Codes::new(&[]) };
        let gap = flags as i32 >> 10 & 31;
        let how = Text {
            refined,
            strips: flags as u32 >> 2 & 3,
            corner: flags as u8 >> 4 & 3,
            turned: flags & 0x40 != 0,
            how: (flags >> 7) as u8 & 3,
            fill: (flags >> 9) as u8 & 1,
            gap: if gap > 15 { gap - 32 } else { gap },
            template,
            moved: &moved,
            count,
            bits: bits_for(letters.len()),
            codes: coded.then_some((&ids, &tables)),
        };
        let mut from = if coded { From2::Coded(&mut bits) } else { From2::Learned(&mut d) };
        text(&mut from, &mut l, w, h, &letters, &how, &mut self.budget)
    }
    fn patterns(&mut self, b: &mut Bytes) -> Option<Vec<Rc<Map>>> {
        let flags = b.uint(1)?;
        let (w, h, last) = (b.uint(1)?, b.uint(1)?, b.uint(4)?);
        let wide = last.checked_add(1)?.checked_mul(w)?;
        self.budget = self.budget.checked_sub(wide.checked_add(8)?.checked_mul(h)?.max(last))?;
        let all = if flags & 1 != 0 {
            lines(b.0, wide, h)?.0
        } else {
            let moved = [(-(w as i16), 0), (-3, -1), (2, -2), (-2, -2)];
            generic(&mut Decoder::new(b.0), &mut Learned::new().dots, wide, h, &Generic { template: flags >> 1 & 3, typical: false, moved: &moved, skip: None })?
        };
        (0..=last).map(|i| all.part((i * w) as i64, 0, w, h).map(Rc::new)).collect()
    }
    fn halftone(&mut self, b: &mut Bytes, head: &Header, w: usize, h: usize) -> Option<Map> {
        let flags = b.uint(1)?;
        let (gw, gh) = (b.uint(4)?, b.uint(4)?);
        let (gx, gy) = (b.uint(4)? as i32 as i64, b.uint(4)? as i32 as i64);
        let (rx, ry) = (b.uint(2)? as i64, b.uint(2)? as i64);
        let patterns = head.uses.iter().find_map(|n| if let Some(Made::Patterns(p)) = self.made.get(n) { Some(p) } else { None })?;
        let first = patterns.first()?;
        let planes = bits_for(patterns.len());
        let cells = gw.checked_mul(gh)?;
        self.budget = self.budget.checked_sub(cells.checked_mul(planes as usize + first.d.len())?.checked_add(gh)?)?;
        let mut out = Map::new(w, h, flags as u8 >> 7)?;
        let place = |n: usize, m: usize| {
            let (n, m) = (n as i64, m as i64);
            ((gx + m * ry + n * rx) >> 8, (gy + m * rx - n * ry) >> 8)
        };
        let mut skip = Map::new(gw, gh, 0)?;
        if flags & 8 != 0 {
            for (i, s) in skip.d.iter_mut().enumerate() {
                let (x, y) = place(i % gw, i / gw);
                *s = (x + first.w as i64 <= 0 || x >= w as i64 || y + first.h as i64 <= 0 || y >= h as i64) as u8;
            }
        }
        let template = flags >> 1 & 3;
        let moved = [(if template < 2 { 3 } else { 2 }, -1), (-3, -1), (2, -2), (-2, -2)];
        let (mut d, mut dots, mut data) = (Decoder::new(b.0), Learned::new().dots, b.0);
        let mut gray = vec![0usize; cells];
        let mut before = Map::new(gw, gh, 0)?;
        for _ in 0..planes {
            let mut plane = if flags & 1 != 0 {
                let (m, len) = lines(data, gw, gh)?;
                data = data.get(len..).unwrap_or(&[]);
                m
            } else {
                generic(&mut d, &mut dots, gw, gh, &Generic { template, typical: false, moved: &moved[..TEMPLATES[template].1.len()], skip: (flags & 8 != 0).then_some(&skip) })?
            };
            plane.put(&before, 0, 0, 2);
            gray.iter_mut().zip(&plane.d).for_each(|(g, b)| *g = *g << 1 | *b as usize);
            before = plane;
        }
        for (i, g) in gray.iter().enumerate() {
            let (x, y) = place(i % gw, i / gw);
            out.put(patterns.get(*g).or(patterns.last())?, x, y, flags as u8 >> 4 & 7);
        }
        Some(out)
    }
}
impl Page {
    fn grow(&mut self, to: usize) {
        if to > self.map.h && to.saturating_mul(self.map.w) <= MOST {
            self.map.h = to;
            self.map.d.resize(to * self.map.w, self.fill);
        }
    }
}
/// A region of dots without any letters.
fn plain(b: &mut Bytes, w: usize, h: usize) -> Option<Map> {
    let flags = b.uint(1)?;
    if flags & 1 != 0 {
        return Some(lines(b.0, w, h)?.0);
    }
    let template = flags >> 1 & 3;
    let moved = b.spots(TEMPLATES[template].1.len())?;
    generic(&mut Decoder::new(b.0), &mut Learned::new().dots, w, h, &Generic { template, typical: flags & 8 != 0, moved: &moved, skip: None })
}
/// How long a region is that doesn't say so: up to a mark and four bytes.
fn endless(data: &[u8]) -> Option<usize> {
    let mark: &[u8] = if data.get(17)? & 1 != 0 { &[0, 0] } else { &[0xff, 0xac] };
    data.get(18..)?.windows(2).position(|w| w == mark).map(|i| i + 24)
}
/// A code table of the file itself.
fn codes(b: &mut Bytes) -> Option<Codes> {
    let flags = b.uint(1)?;
    let (low, high) = (b.uint(4)? as i32, b.uint(4)? as i32);
    let (short, long) = (flags as u32 >> 1 & 7, flags as u32 >> 4 & 7);
    let mut bits = Bits { data: b.0, at: 0 };
    let (mut rows, mut at) = (vec![], low as i64);
    while at < high as i64 {
        let (len, more) = (bits.take(short + 1)? as u8, bits.take(long + 1)? as u8);
        if more > 32 {
            return None;
        }
        rows.push((at as i32, len, more));
        at += 1 << more;
    }
    rows.push((low.wrapping_sub(1), bits.take(short + 1)? as u8, DOWN));
    rows.push((at as i32, bits.take(short + 1)? as u8, 32));
    if flags & 1 != 0 {
        rows.push((0, bits.take(short + 1)? as u8, NONE));
    }
    Some(Codes::new(&rows))
}
/// The codes for letters, whose lengths are packed themselves.
fn names(bits: &mut Bits, count: usize) -> Option<Codes> {
    let rows: Vec<Row> = (0..35).map(|i| Some((i, bits.take(4)? as u8, 0))).collect::<Option<_>>()?;
    let runs = Codes::new(&rows);
    let mut out: Vec<Row> = vec![];
    while out.len() < count {
        let (len, times) = match bits.number(&runs)?? {
            32 => (out.last()?.1, bits.take(2)? + 3),
            33 => (0, bits.take(3)? + 3),
            34 => (0, bits.take(7)? + 11),
            n => (n as u8, 1),
        };
        for _ in 0..times {
            out.push((out.len() as i32, len, 0));
        }
    }
    bits.align();
    out.truncate(count);
    Some(Codes::new(&out))
}
