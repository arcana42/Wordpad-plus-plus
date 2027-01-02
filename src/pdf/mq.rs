//! The arithmetic decoder that JBIG2 and JPEG 2000 share (ITU-T T.88 annex E,
//! T.800 annex C).

/// How likely the less likely bit is, and where to go on after either: the
/// next state for the more and for the less likely one, and whether they
/// change places.
const STATES: [(u16, u8, u8, u8); 47] = [
    (0x5601, 1, 1, 1), (0x3401, 2, 6, 0), (0x1801, 3, 9, 0), (0x0ac1, 4, 12, 0), (0x0521, 5, 29, 0), (0x0221, 38, 33, 0),
    (0x5601, 7, 6, 1), (0x5401, 8, 14, 0), (0x4801, 9, 14, 0), (0x3801, 10, 14, 0), (0x3001, 11, 17, 0), (0x2401, 12, 18, 0), (0x1c01, 13, 20, 0), (0x1601, 29, 21, 0),
    (0x5601, 15, 14, 1), (0x5401, 16, 14, 0), (0x5101, 17, 15, 0), (0x4801, 18, 16, 0), (0x3801, 19, 17, 0), (0x3401, 20, 18, 0), (0x3001, 21, 19, 0), (0x2801, 22, 19, 0),
    (0x2401, 23, 20, 0), (0x2201, 24, 21, 0), (0x1c01, 25, 22, 0), (0x1801, 26, 23, 0), (0x1601, 27, 24, 0), (0x1401, 28, 25, 0), (0x1201, 29, 26, 0), (0x1101, 30, 27, 0),
    (0x0ac1, 31, 28, 0), (0x09c1, 32, 29, 0), (0x08a1, 33, 30, 0), (0x0521, 34, 31, 0), (0x0441, 35, 32, 0), (0x02a1, 36, 33, 0), (0x0221, 37, 34, 0), (0x0141, 38, 35, 0),
    (0x0111, 39, 36, 0), (0x0085, 40, 37, 0), (0x0049, 41, 38, 0), (0x0025, 42, 39, 0), (0x0015, 43, 40, 0), (0x0009, 44, 41, 0), (0x0005, 45, 42, 0), (0x0001, 45, 43, 0),
    (0x5601, 46, 46, 0),
];

pub struct Decoder<'a> {
    data: &'a [u8],
    at: usize,
    c: u32,
    a: u32,
    left: u32,
    /// How often there was nothing left to read.
    pub past: u32,
}
impl<'a> Decoder<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut d = Self { data, at: 0, c: 0, a: 0x8000, left: 0, past: 0 };
        d.c = (d.byte(0) as u32) << 16;
        d.more();
        d.c <<= 7;
        d.left -= 7;
        d
    }
    fn byte(&self, i: usize) -> u8 {
        self.data.get(self.at + i).copied().unwrap_or(0xff)
    }
    fn more(&mut self) {
        if self.at >= self.data.len() {
            self.past = self.past.saturating_add(1);
        }
        if self.byte(0) == 0xff {
            // A mark ends it: ones from here on.
            if self.byte(1) > 0x8f {
                self.c += 0xff00;
                self.left = 8;
            } else {
                self.at += 1;
                self.c += (self.byte(0) as u32) << 9;
                self.left = 7;
            }
        } else {
            self.at += 1;
            self.c += (self.byte(0) as u32) << 8;
            self.left = 8;
        }
    }
    /// The next bit. `state` holds what was learned about bits like it: a line
    /// of `STATES` times two, and the more likely bit.
    #[inline]
    pub fn bit(&mut self, state: &mut u8) -> u32 {
        let (q, more, less, swap) = STATES[(*state >> 1) as usize];
        let (q, likely) = (q as u32, *state & 1);
        self.a -= q;
        let bit;
        if self.c >> 16 < q {
            // The lower part, unless the parts are the other way around.
            bit = likely ^ (self.a >= q) as u8;
            self.a = q;
        } else {
            self.c -= q << 16;
            if self.a & 0x8000 != 0 {
                return likely as u32;
            }
            bit = likely ^ (self.a < q) as u8;
        }
        *state = if bit == likely { more << 1 | likely } else { less << 1 | (likely ^ swap) };
        while self.a & 0x8000 == 0 {
            if self.left == 0 {
                self.more();
            }
            self.a <<= 1;
            self.c <<= 1;
            self.left -= 1;
        }
        bit as u32
    }
}
