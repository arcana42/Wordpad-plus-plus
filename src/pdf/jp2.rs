//! JPEG 2000 pictures (ITU-T T.800), as they are or in a JP2 file.
use super::mq::Decoder;

pub struct Picture {
    pub w: usize,
    pub h: usize,
    /// How many bytes there are for each dot.
    pub parts: usize,
    pub data: Vec<u8>,
    /// What the colors are, if the file says so: 12 for CMYK, 16 for sRGB, 17
    /// for gray, 18 for brightness and hue.
    pub space: Option<u32>,
    /// Whether the last part tells how much of a dot is seen.
    pub alpha: bool,
    /// How many bits the numbers had.
    pub bits: u32,
}
/// How many tiles and packets a file can have.
const MOST_TILES: usize = 65_535;
const MOST_PLACES: usize = 1 << 21;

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
}

/// How one part of the picture is packed (COD and COC, QCD and QCC, RGN).
#[derive(Clone, Default)]
struct How {
    levels: usize,
    /// The size of blocks, as powers of two.
    block: (u32, u32),
    style: u8,
    exact: bool,
    precincts: Vec<(u32, u32)>,
    /// How numbers were rounded: which kind, how many bits to spare, and what
    /// each band has.
    round: u8,
    spare: u32,
    steps: Vec<(u32, u32)>,
    raised: u32,
    /// Set for this part alone, which counts for more than what is for all.
    own: (bool, bool),
}
#[derive(Clone, Default)]
struct Coding {
    order: u8,
    layers: usize,
    mixed: bool,
    marks: (bool, bool),
    parts: Vec<How>,
    /// Changes of the order: from which resolution and part, up to which
    /// layer, resolution and part, and the order.
    changes: Vec<[usize; 6]>,
}
#[derive(Clone, Copy)]
struct Part {
    bits: u32,
    signed: bool,
    dx: usize,
    dy: usize,
}
struct Size {
    x0: usize,
    y0: usize,
    parts: Vec<Part>,
}
#[derive(Clone, Default)]
struct Tile {
    coding: Option<Coding>,
    data: Vec<u8>,
    /// Where the headers of packets are, if not between them.
    heads: Option<Vec<u8>>,
}
impl Coding {
    /// Reads what a marker says. False if there is nothing in it for this.
    fn read(&mut self, mark: u8, body: &[u8], here: bool) -> Option<()> {
        let mut b = Bytes(body);
        let count = self.parts.len();
        let wide = if count < 257 { 1 } else { 2 };
        // In a tile, what is for all of it counts for more than what the
        // whole file has for one part.
        if here && matches!(mark, 0x52 | 0x5c) {
            self.parts.iter_mut().for_each(|p| if mark == 0x52 { p.own.0 = false } else { p.own.1 = false });
        }
        match mark {
            0x52 | 0x53 => {
                let part = if mark == 0x53 { Some(b.uint(wide)?) } else { None };
                let style = b.uint(1)?;
                if mark == 0x52 {
                    self.marks = (style & 2 != 0, style & 4 != 0);
                    self.order = b.uint(1)? as u8;
                    self.layers = b.uint(2)?;
                    self.mixed = b.uint(1)? == 1;
                }
                let levels = b.uint(1)?;
                let block = (b.uint(1)? as u32 + 2, b.uint(1)? as u32 + 2);
                let (how, exact) = (b.uint(1)? as u8, b.uint(1)? == 1);
                if levels > 32 || block.0 > 10 || block.1 > 10 || block.0 + block.1 > 12 {
                    return None;
                }
                let precincts = (0..=levels).map(|_| if style & 1 != 0 { b.uint(1).map(|v| (v as u32 & 15, v as u32 >> 4)) } else { Some((15, 15)) }).collect::<Option<Vec<_>>>()?;
                for (i, p) in self.parts.iter_mut().enumerate() {
                    if part.is_some_and(|n| n == i) || part.is_none() && !p.own.0 {
                        (p.levels, p.block, p.style, p.exact, p.precincts) = (levels, block, how, exact, precincts.clone());
                        p.own.0 = part.is_some();
                    }
                }
            }
            0x5c | 0x5d => {
                let part = if mark == 0x5d { Some(b.uint(wide)?) } else { None };
                let style = b.uint(1)?;
                let mut steps = vec![];
                while !b.0.is_empty() {
                    steps.push(if style & 31 == 0 {
                        (b.uint(1)? as u32 >> 3, 0)
                    } else {
                        let v = b.uint(2)? as u32;
                        (v >> 11, v & 0x7ff)
                    });
                }
                for (i, p) in self.parts.iter_mut().enumerate() {
                    if part.is_some_and(|n| n == i) || part.is_none() && !p.own.1 {
                        (p.round, p.spare, p.steps) = (style as u8 & 31, style as u32 >> 5, steps.clone());
                        p.own.1 = part.is_some();
                    }
                }
            }
            0x5e => {
                let part = b.uint(wide)?;
                b.uint(1)?;
                self.parts.get_mut(part)?.raised = Some(b.uint(1)? as u32).filter(|r| *r < 32)?;
            }
            0x5f => {
                while b.0.len() >= 5 + wide * 2 {
                    let (r0, c0, l, r1, c1, order) = (b.uint(1)?, b.uint(wide)?, b.uint(2)?, b.uint(1)?, b.uint(wide)?, b.uint(1)?);
                    let c1 = if c1 == 0 { count } else { c1 };
                    self.changes.push([r0, c0, l, r1, c1, order]);
                }
            }
            _ => {}
        }
        Some(())
    }
}

/// Reads a picture. `whole` asks for colors in place of the numbers of a
/// palette.
pub fn decode(data: &[u8], whole: bool, most: u64) -> Option<Picture> {
    let (mut space, mut palette, mut map, mut order) = (None, None, vec![], vec![]);
    let mut stream = data;
    if data.get(4..8) == Some(b"jP  ") {
        let mut boxes = vec![Bytes(data)];
        stream = &[];
        while let Some(b) = boxes.last_mut() {
            let Some((len, kind)) = b.uint(4).zip(b.cut(4)) else {
                boxes.pop();
                continue;
            };
            let len = match len {
                0 => b.0.len(),
                1 => b.uint(8)?.saturating_sub(16),
                n => n.saturating_sub(8),
            };
            let len = len.min(b.0.len());
            let body = b.cut(len)?;
            let mut inner = Bytes(body);
            match kind {
                b"jp2h" => boxes.push(inner),
                b"jp2c" if stream.is_empty() => stream = body,
                b"colr" if space.is_none() && body.first() == Some(&1) => {
                    inner.cut(3)?;
                    space = Some(inner.uint(4)? as u32);
                }
                b"pclr" => {
                    let (rows, columns) = (inner.uint(2)?, inner.uint(1)?);
                    let bits: Vec<usize> = inner.cut(columns)?.iter().map(|b| (b & 127) as usize + 1).collect();
                    if bits.iter().any(|b| *b > 38) {
                        return None;
                    }
                    let table: Vec<u8> = (0..rows * columns).map_while(|i| {
                        let bits = bits[i % columns];
                        let v = inner.uint(bits.div_ceil(8))?;
                        Some(if bits > 8 { v >> (bits - 8) } else { v * 255 / ((1 << bits) - 1) } as u8)
                    }).collect();
                    palette = Some((columns, table));
                }
                b"cmap" => map = body.chunks_exact(4).map(|c| (c[1] as usize, c[2] == 1, c[3] as usize)).collect(),
                b"cdef" => {
                    // Which color each part is, and which is how much is seen.
                    order = body.get(2..)?.chunks_exact(6).map(|c| (if c[3] == 0 { c[5] as usize } else { usize::MAX }, c[1] as usize)).collect();
                    order.sort_unstable();
                }
                _ => {}
            }
        }
    }
    let mut p = codestream(stream, most)?;
    if let Some((columns, table)) = palette.filter(|_| whole) {
        if map.is_empty() {
            map = (0..columns).map(|c| (0, true, c)).collect();
        }
        if map.iter().any(|m| m.0 >= p.parts || m.2 >= columns) || table.len() < columns {
            return None;
        }
        let last = table.len() / columns - 1;
        let most = (1u32 << p.bits.min(8)) - 1;
        p.data = p.data.chunks_exact(p.parts).flat_map(|dot| map.iter().map(move |m| (dot[m.0], m.1, m.2))).map(|(v, pick, c)| if pick { table[((v as u32 * most + 127) / 255).min(last as u32) as usize * columns + c] } else { v }).collect();
        p.parts = map.len();
        p.bits = 8;
    }
    if whole && order.len() == p.parts && order.iter().all(|o| o.1 < p.parts) {
        p.alpha = order.last().is_some_and(|o| o.0 == usize::MAX);
        if order.iter().enumerate().any(|(i, o)| i != o.1) {
            p.data = p.data.chunks_exact(p.parts).flat_map(|dot| order.iter().map(|o| dot[o.1])).collect();
        }
    }
    p.space = space.or(p.space);
    if whole && matches!(p.space, Some(13 | 18)) && p.parts >= 3 {
        // Brightness and hue.
        let ink = p.space == Some(13);
        for c in p.data.chunks_exact_mut(p.parts) {
            let (y, b, r) = (c[0] as f32, c[1] as f32 - 128., c[2] as f32 - 128.);
            let rgb = [y + 1.402 * r, y - 0.344_136 * b - 0.714_136 * r, y + 1.772 * b];
            c.iter_mut().zip(rgb).for_each(|(c, v)| *c = if ink { 255. - v + 0.5 } else { v + 0.5 } as u8);
        }
        p.space = Some(if ink { 12 } else { 16 });
    }
    Some(p)
}

fn codestream(data: &[u8], most: u64) -> Option<Picture> {
    let mut b = Bytes(data);
    if b.uint(2)? != 0xff4f || b.uint(2)? != 0xff51 {
        return None;
    }
    let len = b.uint(2)?.checked_sub(2)?;
    let mut s = Bytes(b.cut(len)?);
    s.cut(2)?;
    let mut n = [0; 8];
    for v in &mut n {
        *v = s.uint(4)?;
    }
    let count = s.uint(2)?;
    let parts = (0..count).map(|_| {
        let bits = s.uint(1)? as u32;
        Some(Part { bits: (bits & 127) + 1, signed: bits > 127, dx: s.uint(1)?, dy: s.uint(1)? })
    }).collect::<Option<Vec<_>>>()?;
    let [x1, y1, x0, y0, tw, th, tx, ty] = n;
    let size = Size { x0, y0, parts };
    let (w, h) = (x1.checked_sub(x0)?, y1.checked_sub(y0)?);
    if w == 0 || h == 0 || (w * h) as u64 > most || count == 0 || count > 64 || (w * h * count) as u64 > most * 4 || tw == 0 || th == 0 || tx > x0 || ty > y0 {
        return None;
    }
    if tx + tw <= x0 || ty + th <= y0 || size.parts.iter().any(|p| p.dx == 0 || p.dy == 0 || p.bits > 31) {
        return None;
    }
    let (across, down) = ((x1 - tx).div_ceil(tw), (y1 - ty).div_ceil(th));
    if across.checked_mul(down)? > MOST_TILES {
        return None;
    }
    let mut main = Coding { parts: vec![How::default(); count], ..Default::default() };
    let mut tiles = vec![Tile::default(); across * down];
    // Headers of packets that are all at the front, by tile part.
    let mut heads: Vec<(usize, &[u8])> = vec![];
    let mut order: Vec<usize> = vec![];
    // Where it is damaged, what was read so far is shown.
    while let Some(mark) = b.uint(2) {
        if mark == 0xff90 {
            let Some(((t, long), _)) = b.cut(2).and_then(|_| b.uint(2)).zip(b.uint(4)).zip(b.uint(2)) else { break };
            let len = if long == 0 { b.0.len() } else { long.saturating_sub(12).min(b.0.len()) };
            let mut p = Bytes(b.cut(len)?);
            let mut own = Coding::clone(tiles.get(t).and_then(|t| t.coding.as_ref()).unwrap_or(&main));
            let fresh = tiles.get(t).is_some_and(|t| t.coding.is_none());
            let mut packed: Vec<(usize, &[u8])> = vec![];
            let mut good = false;
            while let Some(m) = p.uint(2) {
                if m == 0xff93 {
                    good = true;
                    break;
                }
                let Some(body) = p.uint(2).and_then(|n| p.cut(n.checked_sub(2)?)) else { break };
                if m == 0xff61 {
                    packed.push((*body.first()? as usize, &body[1..]));
                } else if m == 0xff5f && fresh && packed.is_empty() && own.changes == main.changes {
                    own.changes.clear();
                    own.read(0x5f, body, true)?;
                } else {
                    own.read(m as u8, body, true)?;
                }
            }
            let mut body = p.0;
            if !good {
                continue;
            }
            if long == 0 {
                body = body.strip_suffix(&[0xff, 0xd9]).unwrap_or(body);
            }
            order.push(t);
            let Some(tile) = tiles.get_mut(t) else { continue };
            tile.coding = Some(own);
            tile.data.extend_from_slice(body);
            if !packed.is_empty() {
                packed.sort_by_key(|p| p.0);
                let all = tile.heads.get_or_insert_with(Vec::new);
                packed.iter().for_each(|p| all.extend_from_slice(p.1));
            }
            continue;
        }
        if mark == 0xffd9 {
            break;
        }
        if mark < 0xff00 || (0xff30..0xff40).contains(&mark) {
            continue;
        }
        let Some(body) = b.uint(2).and_then(|n| b.cut(n.checked_sub(2)?)) else { break };
        if mark == 0xff60 {
            heads.push((*body.first()? as usize, &body[1..]));
        } else {
            main.read(mark as u8, body, false)?;
        }
    }
    if !heads.is_empty() {
        heads.sort_by_key(|h| h.0);
        let all: Vec<u8> = heads.iter().flat_map(|h| h.1.iter().copied()).collect();
        let mut all = Bytes(&all);
        for t in order {
            let Some(part) = all.uint(4).and_then(|n| all.cut(n)) else { break };
            if let Some(tile) = tiles.get_mut(t) {
                tile.heads.get_or_insert_with(Vec::new).extend_from_slice(part);
            }
        }
    }
    let mut data = vec![0u8; w * h * count];
    let mut any = false;
    for (i, t) in tiles.iter().enumerate() {
        let Some(coding) = &t.coding else { continue };
        let (tx, ty) = (tx + i % across * tw, ty + i / across * th);
        let area = [tx.max(x0), ty.max(y0), (tx + tw).min(x1), (ty + th).min(y1)];
        any |= tile(&size, area, coding, t, &mut data, w).is_some();
    }
    // Hue is often coarser, and then nothing says that it is that.
    let fine = |i: usize| (size.parts[i].dx, size.parts[i].dy);
    let hue = count == 3 && fine(1) == fine(2) && fine(0) != fine(1) && fine(1).0 >= fine(0).0 && fine(1).1 >= fine(0).1;
    any.then_some(Picture { w, h, parts: count, data, space: hue.then_some(18), alpha: false, bits: size.parts[0].bits })
}

// ----- What a tile is made of ------------------------------------------------------------------

/// A square of a band: numbers that are packed by themselves.
#[derive(Default)]
struct Block {
    area: [usize; 4],
    /// Bits that all of its numbers have as zeros, once that is known.
    zeros: u32,
    known: bool,
    length: u32,
    passes: usize,
    /// Its data, with how many passes each piece has.
    pieces: Vec<(usize, Vec<u8>)>,
    /// How many passes the last piece can still take.
    room: usize,
}
/// Numbers that are told a bit at a time, for groups of groups of blocks.
struct Tree {
    /// For each level: how wide it is, and what is known of each node: the
    /// value so far, and whether that is the end of it.
    levels: Vec<(usize, Vec<(u32, bool)>)>,
}
impl Tree {
    fn new(mut w: usize, mut h: usize) -> Self {
        let mut levels = vec![(w, vec![(0, false); w * h])];
        while w * h > 1 {
            (w, h) = (w.div_ceil(2), h.div_ceil(2));
            levels.push((w, vec![(0, false); w * h]));
        }
        Self { levels }
    }
    /// Reads until the value is known or known to be `below` or more.
    fn read(&mut self, b: &mut Head, x: usize, y: usize, below: u32) -> Option<(u32, bool)> {
        let (mut low, mut found) = (0, false);
        for (n, (wide, nodes)) in self.levels.iter_mut().enumerate().rev() {
            let node = nodes.get_mut((y >> n) * *wide + (x >> n))?;
            node.0 = node.0.max(low);
            while !node.1 && node.0 < below {
                if b.bit()? == 1 { node.1 = true } else { node.0 += 1 }
            }
            (low, found) = *node;
        }
        Some((low, found))
    }
}
struct Precinct {
    across: usize,
    blocks: Vec<Block>,
    first: Tree,
    zeros: Tree,
}
struct Band {
    /// Whether it is of what changes across and down.
    high: (bool, bool),
    precincts: Vec<Precinct>,
    /// All bits of its numbers, and what they are times.
    bits: u32,
    step: f32,
}
struct Level {
    area: [usize; 4],
    bands: Vec<Band>,
    /// For each precinct: where it is in the picture, and how many layers of
    /// it were read.
    places: Vec<((usize, usize), usize)>,
}
/// Reads the headers of packets: after a byte of ones, the next has 7 bits.
struct Head<'a> {
    data: &'a [u8],
    at: usize,
    left: u32,
}
impl Head<'_> {
    fn bit(&mut self) -> Option<u32> {
        if self.left == 0 {
            let full = self.at > 0 && self.data[self.at - 1] == 0xff;
            self.data.get(self.at)?;
            self.at += 1;
            self.left = if full { 7 } else { 8 };
        }
        self.left -= 1;
        Some((self.data[self.at - 1] >> self.left & 1) as u32)
    }
    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| Some(v << 1 | self.bit()?))
    }
}
fn scaled(a: [usize; 4], dx: usize, dy: usize) -> [usize; 4] {
    [a[0].div_ceil(dx), a[1].div_ceil(dy), a[2].div_ceil(dx), a[3].div_ceil(dy)]
}
fn level(how: &How, part: &Part, tile: [usize; 4], r: usize, budget: &mut usize) -> Option<Level> {
    let own = scaled(tile, part.dx, part.dy);
    let down = how.levels - r;
    let one = 1usize.checked_shl(down as u32)?;
    let area = scaled(own, one, one);
    let (px, py) = *how.precincts.get(r)?;
    let (pw, ph) = (1usize << px, 1usize << py);
    let empty = area[0] >= area[2] || area[1] >= area[3];
    let (across, tall) = if empty { (0, 0) } else { (area[2].div_ceil(pw) - area[0] / pw, area[3].div_ceil(ph) - area[1] / ph) };
    *budget = budget.checked_sub(across.checked_mul(tall)?)?;
    let mut places = vec![];
    for y in 0..tall {
        for x in 0..across {
            let place = |i: usize, from: usize, size: usize, step: usize, start: usize| ((from / size + i) * size * one * step).max(start);
            places.push(((place(x, area[0], pw, part.dx, tile[0]), place(y, area[1], ph, part.dy, tile[1])), 0));
        }
    }
    let kinds: &[(bool, bool)] = if r == 0 { &[(false, false)] } else { &[(true, false), (false, true), (true, true)] };
    let mut bands = vec![];
    for (i, high) in kinds.iter().enumerate() {
        // A band has half the size of its level, but for the first.
        let half = (r > 0) as usize;
        let of = |v: usize, high: bool| if half == 0 { v } else if high { v / 2 } else { v.div_ceil(2) };
        let band = [of(area[0], high.0), of(area[1], high.1), of(area[2], high.0), of(area[3], high.1)];
        let n = if r == 0 { 0 } else { r * 3 - 2 + i };
        let gain = high.0 as u32 + high.1 as u32;
        let (exponent, more) = if how.round == 1 {
            let (e, m) = *how.steps.first()?;
            ((e + (if r == 0 { how.levels } else { how.levels + 1 - r }) as u32).saturating_sub(how.levels as u32), m)
        } else {
            *how.steps.get(n)?
        };
        let step = if how.exact { 1. } else { 2f32.powi((part.bits + gain) as i32 - exponent as i32) * (1. + more as f32 / 2048.) };
        // Blocks are never larger than a precinct.
        let (bw, bh) = (how.block.0.min(px - (half as u32).min(px)), how.block.1.min(py - (half as u32).min(py)));
        let mut precincts = vec![];
        for y in 0..tall {
            for x in 0..across {
                let part = |i: usize, from: usize, size: usize, low: usize, high: usize| {
                    let at = (from / size + i) * size >> half;
                    (at.clamp(low, high), (at + (size >> half)).clamp(low, high))
                };
                let (x0, x1) = part(x, area[0], pw, band[0], band[2].max(band[0]));
                let (y0, y1) = part(y, area[1], ph, band[1], band[3].max(band[1]));
                let (mut across, mut blocks) = (0, vec![]);
                if x0 < x1 && y0 < y1 {
                    let (bx, by) = (x0 >> bw, y0 >> bh);
                    across = ((x1 - 1) >> bw) + 1 - bx;
                    let tall = ((y1 - 1) >> bh) + 1 - by;
                    *budget = budget.checked_sub(across.checked_mul(tall)?)?;
                    for j in by..by + tall {
                        for i in bx..bx + across {
                            let area = [(i << bw).max(x0), (j << bh).max(y0), ((i + 1) << bw).min(x1), ((j + 1) << bh).min(y1)];
                            blocks.push(Block { area, length: 3, ..Default::default() });
                        }
                    }
                }
                let tall = if across > 0 { blocks.len() / across } else { 0 };
                precincts.push(Precinct { across, blocks, first: Tree::new(across, tall), zeros: Tree::new(across, tall) });
            }
        }
        bands.push(Band { high: *high, precincts, bits: (how.spare + exponent).saturating_sub(1), step });
    }
    Some(Level { area, bands, places })
}

/// How many passes the next piece of a block has, after `done` of them.
fn passes(style: u8, done: usize) -> usize {
    if style & 4 != 0 {
        1
    } else if style & 1 == 0 {
        usize::MAX
    } else if done < 10 {
        10 - done
    } else if (done - 10) % 3 == 0 {
        2
    } else {
        // In the middle of two without arithmetic, or the one after them.
        1
    }
}
/// One packet: what a layer adds to a precinct.
fn packet<'a>(level: &mut Level, n: usize, layer: usize, style: u8, marks: (bool, bool), body: &mut Bytes<'a>, heads: &mut Option<Bytes<'a>>) -> Option<()> {
    if marks.0 && body.0.starts_with(&[0xff, 0x91]) {
        body.cut(6)?;
    }
    let from = heads.as_ref().map_or(body.0, |h| h.0);
    let mut b = Head { data: from, at: 0, left: 0 };
    let mut found: Vec<(usize, usize, usize)> = vec![];
    if b.bit()? == 1 {
        for (i, band) in level.bands.iter_mut().enumerate() {
            let p = &mut band.precincts[n];
            for (j, block) in p.blocks.iter_mut().enumerate() {
                let (x, y) = (j % p.across, j / p.across);
                let has = if block.known { b.bit()? == 1 } else { p.first.read(&mut b, x, y, layer as u32 + 1)?.1 };
                if !has {
                    continue;
                }
                if !block.known {
                    block.known = true;
                    let mut below = 1;
                    block.zeros = loop {
                        let (v, end) = p.zeros.read(&mut b, x, y, below)?;
                        if end {
                            break v;
                        }
                        below += 1;
                        if below > 80 {
                            return None;
                        }
                    };
                }
                let mut count = if b.bit()? == 0 {
                    1
                } else if b.bit()? == 0 {
                    2
                } else {
                    match b.bits(2)? {
                        3 => match b.bits(5)? {
                            31 => 37 + b.bits(7)? as usize,
                            n => 6 + n as usize,
                        },
                        n => 3 + n as usize,
                    }
                };
                while b.bit()? == 1 {
                    block.length += 1;
                }
                while count > 0 {
                    if block.room == 0 {
                        block.room = passes(style, block.passes);
                        block.pieces.push((0, vec![]));
                    }
                    let now = count.min(block.room);
                    let bits = block.length + now.ilog2();
                    let len = if bits > 31 { return None } else { b.bits(bits)? as usize };
                    block.pieces.last_mut()?.0 += now;
                    block.passes += now;
                    block.room -= now;
                    count -= now;
                    found.push((i, j, len));
                    // Data goes to the piece it was told for.
                    let piece = block.pieces.len() - 1;
                    found.push((piece, 0, 0));
                }
            }
        }
    }
    // A last byte of ones is followed by one that is empty.
    if b.at > 0 && from[b.at - 1] == 0xff {
        b.at += 1;
    }
    let used = b.at;
    let rest = heads.as_mut().unwrap_or(body);
    rest.cut(used.min(rest.0.len()))?;
    if marks.1 && rest.0.starts_with(&[0xff, 0x92]) {
        rest.cut(2)?;
    }
    for f in found.chunks_exact(2) {
        let (band, block, len) = f[0];
        let piece = &mut level.bands[band].precincts[n].blocks[block].pieces[f[1].0].1;
        let cut = len.min(body.0.len());
        piece.extend_from_slice(body.cut(cut)?);
        if cut < len {
            return None;
        }
    }
    Some(())
}

/// Reads a tile and puts its dots into the picture, which is `wide`.
fn tile(size: &Size, area: [usize; 4], coding: &Coding, t: &Tile, out: &mut [u8], wide: usize) -> Option<()> {
    let mut budget = MOST_PLACES;
    let mut parts = vec![];
    for (how, part) in coding.parts.iter().zip(&size.parts) {
        parts.push((0..=how.levels).map(|r| level(how, part, area, r, &mut budget)).collect::<Option<Vec<_>>>()?);
    }
    // Every precinct, in the order in which the file has them.
    let all: Vec<(usize, usize, usize, (usize, usize))> =
        parts.iter().enumerate().flat_map(|(c, levels)| levels.iter().enumerate().flat_map(move |(r, l)| l.places.iter().enumerate().map(move |(k, p)| (c, r, k, p.0)))).collect();
    let most = parts.iter().map(Vec::len).max()?;
    let mut changes = coding.changes.clone();
    if changes.is_empty() {
        changes.push([0, 0, coding.layers, most, parts.len(), coding.order as usize]);
    }
    let mut body = Bytes(&t.data);
    let mut heads = t.heads.as_deref().map(Bytes);
    'all: for [r0, c0, layers, r1, c1, order] in changes {
        let layers = layers.min(coding.layers);
        let mut list: Vec<_> = all.iter().filter(|(c, r, ..)| (c0..c1).contains(c) && (r0..r1).contains(r)).copied().collect();
        // Layers come first in the first order, second in the next, or last.
        match order {
            0 | 1 => list.sort_by_key(|&(c, r, k, _)| (r, c, k)),
            2 => list.sort_by_key(|&(c, r, k, (x, y))| (r, y, x, c, k)),
            3 => list.sort_by_key(|&(c, r, k, (x, y))| (y, x, c, r, k)),
            _ => list.sort_by_key(|&(c, r, k, (x, y))| (c, y, x, r, k)),
        }
        let mut one = |(c, r, k, _): (usize, usize, usize, (usize, usize)), layer: usize| {
            let level = &mut parts[c][r];
            if level.places[k].1 != layer {
                return Some(());
            }
            level.places[k].1 += 1;
            if body.0.is_empty() && heads.is_none() {
                return None;
            }
            packet(level, k, layer, coding.parts[c].style, coding.marks, &mut body, &mut heads)
        };
        match order {
            0 => {
                for l in 0..layers {
                    for p in &list {
                        if one(*p, l).is_none() {
                            break 'all;
                        }
                    }
                }
            }
            1 => {
                for r in 0..most {
                    for l in 0..layers {
                        for p in list.iter().filter(|p| p.1 == r) {
                            if one(*p, l).is_none() {
                                break 'all;
                            }
                        }
                    }
                }
            }
            _ => {
                for p in &list {
                    for l in 0..layers {
                        if one(*p, l).is_none() {
                            break 'all;
                        }
                    }
                }
            }
        }
    }
    let mut planes: Vec<Vec<f32>> = vec![];
    for (levels, how) in parts.iter().zip(&coding.parts) {
        planes.push(waves(levels, how));
    }
    // The first three were made of red, green and blue.
    if coding.mixed && planes.len() >= 3 && planes[0].len() == planes[1].len() && planes[0].len() == planes[2].len() {
        let exact = coding.parts[0].exact;
        let (a, rest) = planes.split_at_mut(1);
        let (b, c) = rest.split_at_mut(1);
        for ((a, b), c) in a[0].iter_mut().zip(&mut b[0]).zip(&mut c[0]) {
            let (y, u, v) = (*a, *b, *c);
            (*a, *b, *c) = if exact {
                let g = y - ((u as i32 + v as i32) >> 2) as f32;
                (v + g, g, u + g)
            } else {
                (y + 1.402 * v, y - 0.344_136 * u - 0.714_136 * v, y + 1.772 * u)
            };
        }
    }
    let count = parts.len();
    for (c, (plane, part)) in planes.iter().zip(&size.parts).enumerate() {
        let own = scaled(area, part.dx, part.dy);
        let w = own[2] - own[0];
        let middle = if part.signed { 0. } else { (1u32 << (part.bits - 1)) as f32 };
        let low = if part.signed { (1u32 << (part.bits - 1)) as f32 } else { 0. };
        let times = 255. / ((1u64 << part.bits) - 1) as f32;
        for y in area[1]..area[3] {
            let row = (y / part.dy).clamp(own[1], own[3].checked_sub(1)?.max(own[1])) - own[1];
            let line = plane.get(row * w..(row + 1) * w)?;
            let target = ((y - size.y0) * wide + area[0] - size.x0) * count + c;
            for (i, x) in (area[0]..area[2]).enumerate() {
                let v = *line.get((x / part.dx).max(own[0]) - own[0]).or(line.last())?;
                out[target + i * count] = ((v + middle + low) * times + 0.5) as u8;
            }
        }
    }
    Some(())
}

// ----- Blocks ------------------------------------------------------------------

// What is known of a number and those around it. The first eight are whether
// each neighbor is there, the next four whether it is below zero.
const NE: u16 = 1;
const SE: u16 = 2;
const SW: u16 = 4;
const NW: u16 = 8;
const N: u16 = 16;
const E: u16 = 32;
const S: u16 = 64;
const W: u16 = 128;
const THERE: u16 = 1 << 12;
const AGAIN: u16 = 1 << 13;
const DONE: u16 = 1 << 14;

/// Which of the first nine states goes with neighbors, by the kind of band.
fn around(high: (bool, bool)) -> [u8; 256] {
    std::array::from_fn(|f| {
        let f = f as u16;
        let count = |m: u16| (f & m).count_ones();
        let (mut h, mut v, d) = (count(E | W), count(N | S), count(NE | SE | SW | NW));
        if high == (true, true) {
            let s = h + v;
            return match (d, s) {
                (3.., _) => 8,
                (2, 1..) => 7,
                (2, _) => 6,
                (1, 2..) => 5,
                (1, 1) => 4,
                (1, _) => 3,
                (_, 2..) => 2,
                (_, n) => n as u8,
            };
        }
        if high.0 {
            (h, v) = (v, h);
        }
        match (h, v, d) {
            (2, ..) => 8,
            (1, 1.., _) => 7,
            (1, _, 1..) => 6,
            (1, ..) => 5,
            (_, 2, _) => 4,
            (_, 1, _) => 3,
            (_, _, 2..) => 2,
            (_, _, n) => n as u8,
        }
    })
}
enum Source<'a> {
    Mq(Decoder<'a>),
    Raw(Head<'a>),
}
impl Source<'_> {
    fn bit(&mut self, state: &mut u8) -> u32 {
        match self {
            Self::Mq(d) => d.bit(state),
            Self::Raw(b) => b.bit().unwrap_or(0),
        }
    }
}
struct Numbers {
    w: usize,
    h: usize,
    /// How large each is.
    size: Vec<u32>,
    /// What is known, with one more on every side.
    flags: Vec<u16>,
    states: [u8; 19],
}
impl Numbers {
    fn sign(&mut self, i: usize, f: u16, from: &mut Source, raw: bool) {
        let one = |there: u16, below: u16| if f & there == 0 { 0 } else if f & below != 0 { -1 } else { 1 };
        let h = (one(E, 1 << 9) + one(W, 1 << 11)).clamp(-1, 1);
        let v = (one(N, 1 << 8) + one(S, 1 << 10)).clamp(-1, 1);
        let below = if raw {
            from.bit(&mut 0)
        } else {
            let turn = h < 0 || h == 0 && v < 0;
            let (h, v) = if turn { (-h, -v) } else { (h, v) };
            from.bit(&mut self.states[(9 + h * 3 + v) as usize]) ^ turn as u32
        };
        // Tell those around it.
        let row = self.w + 2;
        let s = below as u16;
        self.flags[i] |= THERE;
        if below == 1 {
            self.flags[i] |= 1 << 15;
        }
        self.flags[i - 1] |= E | s << 9;
        self.flags[i + 1] |= W | s << 11;
        self.flags[i - row] |= S | s << 10;
        self.flags[i + row] |= N | s << 8;
        self.flags[i - row - 1] |= SE;
        self.flags[i - row + 1] |= SW;
        self.flags[i + row - 1] |= NE;
        self.flags[i + row + 1] |= NW;
    }
}
/// The numbers of a block, times two: each has half a step more than what is
/// known of it, which is the middle of what it can be.
fn numbers(b: &Block, band: &Band, how: &How) -> Option<Numbers> {
    let (w, h) = (b.area[2] - b.area[0], b.area[3] - b.area[1]);
    let row = w + 2;
    let mut n = Numbers { w, h, size: vec![0; w * h], flags: vec![0; row * (h + 2)], states: [0; 19] };
    let start = {
        let mut s = [0u8; 19];
        (s[0], s[17], s[18]) = (4 << 1, 3 << 1, 46 << 1);
        s
    };
    n.states = start;
    let table = around(band.high);
    let bits = (band.bits + how.raised).checked_sub(b.zeros)?;
    if bits == 0 || bits > 30 {
        return None;
    }
    let mut plane = bits - 1;
    let mut kind = 2;
    let mut done = 0;
    let still = how.style & 8 != 0;
    'all: for (count, data) in &b.pieces {
        let raw = how.style & 1 != 0 && done >= 10 && kind != 2;
        let mut from = if raw { Source::Raw(Head { data, at: 0, left: 0 }) } else { Source::Mq(Decoder::new(data)) };
        for _ in 0..*count {
            let one = 1u32 << plane;
            for top in (0..h).step_by(4) {
                let end = (top + 4).min(h);
                for x in 0..w {
                    let mut y = top;
                    if kind == 2 && end - top == 4 {
                        // Four with nothing around them are told at once.
                        let i = (top + 1) * row + x + 1;
                        let last = n.flags[i + row * 3] & if still { !(S | SE | SW) } else { !0 };
                        let any = n.flags[i] | n.flags[i + row] | n.flags[i + row * 2] | last;
                        if any & (0xff | THERE | DONE) == 0 {
                            if from.bit(&mut n.states[17]) == 0 {
                                continue;
                            }
                            let k = from.bit(&mut n.states[18]) << 1 | from.bit(&mut n.states[18]);
                            y = top + k as usize;
                            let i = (y + 1) * row + x + 1;
                            n.size[y * w + x] = one * 3;
                            let f = n.flags[i] & if still && k == 3 { !(S | SE | SW) } else { !0 };
                            n.sign(i, f, &mut from, false);
                            y += 1;
                        }
                    }
                    while y < end {
                        let i = (y + 1) * row + x + 1;
                        let at = y * w + x;
                        y += 1;
                        let f = n.flags[i] & if still && y - top == 4 { !(S | SE | SW) } else { !0 };
                        match kind {
                            0 if f & THERE == 0 && f & 0xff != 0 => {
                                if from.bit(&mut n.states[table[f as usize & 0xff] as usize]) == 1 {
                                    n.size[at] = one * 3;
                                    n.sign(i, f, &mut from, raw);
                                }
                                n.flags[i] |= DONE;
                            }
                            1 if f & (THERE | DONE) == THERE => {
                                let state = if f & AGAIN != 0 { 16 } else if f & 0xff != 0 { 15 } else { 14 };
                                n.size[at] = if from.bit(&mut n.states[state]) == 1 { n.size[at] + one } else { n.size[at] - one };
                                n.flags[i] |= AGAIN;
                            }
                            2 if f & (THERE | DONE) == 0 => {
                                if from.bit(&mut n.states[table[f as usize & 0xff] as usize]) == 1 {
                                    n.size[at] = one * 3;
                                    n.sign(i, f, &mut from, false);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            done += 1;
            if how.style & 2 != 0 {
                n.states = start;
            }
            if kind == 2 {
                if how.style & 32 != 0 {
                    // Four bits that are always the same.
                    for _ in 0..4 {
                        from.bit(&mut n.states[18]);
                    }
                }
                n.flags.iter_mut().for_each(|f| *f &= !DONE);
                if plane == 0 {
                    break 'all;
                }
                plane -= 1;
                kind = 0;
            } else {
                kind += 1;
            }
        }
    }
    if how.raised > 0 {
        // What matters more was moved up, above all else.
        n.size.iter_mut().filter(|v| **v >> 1 >= 1 << how.raised).for_each(|v| *v >>= how.raised);
    }
    Some(n)
}

// ----- Waves ------------------------------------------------------------------

/// Puts the bands of all levels together.
fn waves(levels: &[Level], how: &How) -> Vec<f32> {
    let mut now: Vec<f32> = vec![];
    for (r, l) in levels.iter().enumerate() {
        let (w, h) = (l.area[2].saturating_sub(l.area[0]), l.area[3].saturating_sub(l.area[1]));
        let mut out = vec![0f32; w * h];
        if r > 0 {
            // What was made so far goes to the even lines.
            let low = &levels[r - 1].area;
            let wide = low[2].saturating_sub(low[0]);
            for (i, v) in now.iter().enumerate() {
                let (x, y) = ((low[0] + i % wide) * 2 - l.area[0], (low[1] + i / wide) * 2 - l.area[1]);
                out[y * w + x] = *v;
            }
        }
        for b in &l.bands {
            for block in b.precincts.iter().flat_map(|p| &p.blocks) {
                let Some(n) = numbers(block, b, how) else { continue };
                for y in 0..n.h {
                    for x in 0..n.w {
                        let v = n.size[y * n.w + x];
                        if v == 0 {
                            continue;
                        }
                        let below = n.flags[(y + 1) * (n.w + 2) + x + 1] >> 15 == 1;
                        let v = if how.exact { (v >> 1) as f32 } else { v as f32 * 0.5 * b.step };
                        let (mut px, mut py) = (block.area[0] + x, block.area[1] + y);
                        if r > 0 {
                            (px, py) = (px * 2 + b.high.0 as usize, py * 2 + b.high.1 as usize);
                        }
                        out[(py - l.area[1]) * w + px - l.area[0]] = if below { -v } else { v };
                    }
                }
            }
        }
        if r > 0 && w > 0 && h > 0 {
            let mut line = vec![0f32; w];
            for row in out.chunks_exact_mut(w) {
                line.copy_from_slice(row);
                wave(&mut line, 1, l.area[0] % 2, how.exact);
                row.copy_from_slice(&line);
            }
            // Columns 16 at a time, which is kinder to memory.
            const SIDE: usize = 16;
            let mut lines = vec![0f32; h * SIDE];
            for x in (0..w).step_by(SIDE) {
                let n = SIDE.min(w - x);
                for y in 0..h {
                    lines[y * SIDE..y * SIDE + n].copy_from_slice(&out[y * w + x..y * w + x + n]);
                }
                wave(&mut lines, SIDE, l.area[1] % 2, how.exact);
                for y in 0..h {
                    out[y * w + x..y * w + x + n].copy_from_slice(&lines[y * SIDE..y * SIDE + n]);
                }
            }
        }
        now = out;
    }
    now
}
/// Undoes one step of the wavelets for `side` lines next to each other. `odd`
/// is whether the first is an odd one.
fn wave(v: &mut [f32], side: usize, odd: usize, exact: bool) {
    let n = v.len() / side;
    if n == 1 {
        if odd == 1 && exact {
            v.iter_mut().for_each(|v| *v = (*v as i32 >> 1) as f32);
        } else if odd == 1 {
            v.iter_mut().for_each(|v| *v *= 0.5);
        }
        return;
    }
    // Adds to every other line what `f` makes of those beside it.
    let mut lift = |from: usize, f: &dyn Fn(f32, f32) -> f32| {
        for i in (from..n).step_by(2) {
            let a = if i > 0 { i - 1 } else { 1 };
            let b = if i + 1 < n { i + 1 } else { i - 1 };
            for s in 0..side {
                v[i * side + s] += f(v[a * side + s], v[b * side + s]);
            }
        }
    };
    let (even, other) = (odd, 1 - odd);
    if exact {
        lift(even, &|a, b| -((a as i32 + b as i32 + 2) >> 2) as f32);
        lift(other, &|a, b| ((a as i32 + b as i32) >> 1) as f32);
        return;
    }
    const K: f32 = 1.230_174_1;
    for (i, l) in v.chunks_exact_mut(side).enumerate() {
        let times = if i % 2 == even { K } else { 1. / K };
        l.iter_mut().for_each(|v| *v *= times);
    }
    let mut lift = |from: usize, by: f32| {
        for i in (from..n).step_by(2) {
            let a = if i > 0 { i - 1 } else { 1 };
            let b = if i + 1 < n { i + 1 } else { i - 1 };
            for s in 0..side {
                v[i * side + s] -= by * (v[a * side + s] + v[b * side + s]);
            }
        }
    };
    lift(even, 0.443_506_85);
    lift(other, 0.882_911_1);
    lift(even, -0.052_980_12);
    lift(other, -1.586_134_3);
}
