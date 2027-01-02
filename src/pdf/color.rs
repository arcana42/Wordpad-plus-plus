//! Colors of a PDF, and the functions that make them.
use super::object::{Doc, Obj};
use std::sync::Arc;

pub type Rgb = [f32; 3];

#[derive(Debug)]
pub enum Space {
    Gray,
    Rgb,
    Cmyk,
    Lab { white: Rgb, range: [f32; 4] },
    Indexed(Arc<Space>, Vec<u8>),
    /// Inks that are shown by colors of another space.
    Tint(usize, Arc<Space>, Vec<Function>),
    Pattern(Option<Arc<Space>>),
}
impl Space {
    /// `named` looks a name up in what the page brings along.
    pub fn read(doc: &Doc, o: &Obj, named: &dyn Fn(&str) -> Obj, depth: usize) -> Arc<Self> {
        let o = doc.get(o);
        let inner = |o: &Obj| Self::read(doc, o, named, depth + 1);
        if depth > 8 {
            return Self::Gray.into();
        }
        if let Obj::Name(n) = &o {
            return match &**n {
                "DeviceGray" | "G" | "CalGray" => Self::Gray.into(),
                "DeviceRGB" | "RGB" | "CalRGB" => Self::Rgb.into(),
                "DeviceCMYK" | "CMYK" => Self::Cmyk.into(),
                "Pattern" => Self::Pattern(None).into(),
                n => match named(n) {
                    Obj::Null => Self::Gray.into(),
                    o => inner(&o),
                },
            };
        }
        let list = o.array();
        let at = |i: usize| list.get(i).map(|o| doc.get(o)).unwrap_or_default();
        match at(0).as_name() {
            "DeviceRGB" | "RGB" | "CalRGB" => Self::Rgb.into(),
            "DeviceCMYK" | "CMYK" => Self::Cmyk.into(),
            "Lab" => {
                let d = at(1).dict();
                let nums = |key: &str| doc.of(&d, key).array().iter().filter_map(|n| doc.get(n).num()).collect::<Vec<_>>();
                Self::Lab { white: nums("WhitePoint").try_into().unwrap_or([0.95, 1., 1.09]), range: nums("Range").try_into().unwrap_or([-100., 100., -100., 100.]) }.into()
            }
            "ICCBased" => {
                let d = at(1).dict();
                match doc.of(&d, "N").int() {
                    Some(3) => match doc.of(&d, "Alternate") {
                        a @ Obj::Array(_) if doc.get(&a.array().first().cloned().unwrap_or_default()).as_name() == "Lab" => inner(&a),
                        _ => Self::Rgb.into(),
                    },
                    Some(4) => Self::Cmyk.into(),
                    _ => Self::Gray.into(),
                }
            }
            "Indexed" | "I" => {
                let table = match at(3) {
                    Obj::Stream(s) => doc.data(&s).unwrap_or_default(),
                    o => o.bytes().to_vec(),
                };
                Self::Indexed(inner(&at(1)), table).into()
            }
            "Separation" => Self::Tint(1, inner(&at(2)), Function::read(doc, &at(3))).into(),
            "DeviceN" => Self::Tint(at(1).array().len().clamp(1, 32), inner(&at(2)), Function::read(doc, &at(3))).into(),
            "Pattern" => Self::Pattern(list.get(1).map(inner)).into(),
            _ => Self::Gray.into(),
        }
    }
    /// How many numbers make a color.
    pub fn parts(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed(..) => 1,
            Self::Rgb | Self::Lab { .. } => 3,
            Self::Cmyk => 4,
            Self::Tint(n, ..) => *n,
            Self::Pattern(p) => p.as_ref().map_or(0, |p| p.parts()),
        }
    }
    pub fn initial(&self) -> Rgb {
        match self {
            Self::Cmyk => self.rgb(&[0., 0., 0., 1.]),
            Self::Tint(n, ..) => self.rgb(&vec![1.; *n]),
            _ => self.rgb(&vec![0.; self.parts()]),
        }
    }
    /// What the numbers of a picture go from and to.
    pub fn range(&self, i: usize, depth: u32) -> (f32, f32) {
        match self {
            Self::Indexed(..) => (0., ((1u32 << depth) - 1) as f32),
            Self::Lab { range, .. } => [(0., 100.), (range[0], range[1]), (range[2], range[3])][i.min(2)],
            _ => (0., 1.),
        }
    }
    pub fn rgb(&self, c: &[f32]) -> Rgb {
        let at = |i: usize| c.get(i).copied().unwrap_or(0.);
        let one = |i: usize| at(i).clamp(0., 1.);
        match self {
            Self::Gray => [one(0); 3],
            Self::Rgb => [one(0), one(1), one(2)],
            Self::Cmyk => {
                // Between the colors that inks have on paper, all or nothing of each.
                const CORNERS: [Rgb; 16] = [
                    [1., 1., 1.], [0.1373, 0.1216, 0.1255], [1., 0.949, 0.], [0.1098, 0.102, 0.],
                    [0.9255, 0., 0.549], [0.1412, 0., 0.], [0.9294, 0.1098, 0.1412], [0.1333, 0., 0.],
                    [0., 0.6784, 0.9373], [0., 0.0588, 0.1412], [0., 0.651, 0.3137], [0., 0.0745, 0.],
                    [0.1804, 0.1922, 0.5725], [0., 0., 0.0078], [0.2118, 0.2119, 0.2235], [0., 0., 0.],
                ];
                let mut out = [0.; 3];
                for (n, corner) in CORNERS.iter().enumerate() {
                    let share: f32 = (0..4).map(|i| if n >> (3 - i) & 1 == 1 { one(i) } else { 1. - one(i) }).product();
                    out.iter_mut().zip(corner).for_each(|(o, c)| *o += share * c);
                }
                out.map(|v| v.clamp(0., 1.))
            }
            Self::Lab { white, range } => {
                let l = (at(0).clamp(0., 100.) + 16.) / 116.;
                let (a, b) = (at(1).clamp(range[0], range[1]) / 500., at(2).clamp(range[2], range[3]) / 200.);
                let g = |v: f32| if v >= 6. / 29. { v * v * v } else { 108. / 841. * (v - 4. / 29.) };
                let (x, y, z) = (white[0] * g(l + a), white[1] * g(l), white[2] * g(l - b));
                let linear = [3.1339 * x - 1.6169 * y - 0.4906 * z, -0.9788 * x + 1.9161 * y + 0.0335 * z, 0.0719 * x - 0.229 * y + 1.4052 * z];
                linear.map(|v| if v <= 0.0031308 { 12.92 * v.max(0.) } else { (1.055 * v.powf(1. / 2.4) - 0.055).min(1.) })
            }
            Self::Indexed(base, table) => {
                let n = base.parts();
                let from = at(0).max(0.) as usize * n;
                let c: Vec<f32> = (0..n).map(|i| {
                    let (lo, hi) = base.range(i, 8);
                    lo + *table.get(from + i).unwrap_or(&0) as f32 / 255. * (hi - lo)
                }).collect();
                base.rgb(&c)
            }
            Self::Tint(_, base, f) => base.rgb(&Function::all(f, c)),
            Self::Pattern(p) => p.as_ref().map_or([0.; 3], |p| p.rgb(c)),
        }
    }
}

#[derive(Debug)]
pub struct Function {
    domain: Vec<f32>,
    range: Vec<f32>,
    kind: Kind,
}
#[derive(Debug)]
enum Kind {
    Sampled { size: Vec<usize>, encode: Vec<f32>, decode: Vec<f32>, values: Vec<f32>, out: usize },
    Power { from: Vec<f32>, to: Vec<f32>, n: f32 },
    Parts { all: Vec<Function>, bounds: Vec<f32>, encode: Vec<f32> },
    Program(Vec<Step>),
}
#[derive(Debug)]
enum Step {
    Num(f32),
    Do(String),
    If(Vec<Step>, Vec<Step>),
}
fn between(x: f32, a: f32, b: f32, c: f32, d: f32) -> f32 {
    if a == b { c } else { c + (x - a) * (d - c) / (b - a) }
}
impl Function {
    /// One function, or a list with one for each number that comes out.
    pub fn read(doc: &Doc, o: &Obj) -> Vec<Self> {
        match doc.get(o) {
            Obj::Array(a) => a.iter().take(32).filter_map(|f| Self::one(doc, f, 0)).collect(),
            o => Self::one(doc, &o, 0).into_iter().collect(),
        }
    }
    fn one(doc: &Doc, o: &Obj, depth: usize) -> Option<Self> {
        let o = doc.get(o);
        let d = o.dict();
        let nums = |key: &str| doc.of(&d, key).array().iter().filter_map(|n| doc.get(n).num()).collect::<Vec<_>>();
        let (domain, range) = (nums("Domain"), nums("Range"));
        let kind = match doc.of(&d, "FunctionType").int()? {
            0 => {
                let Obj::Stream(s) = &o else { return None };
                let size: Vec<usize> = nums("Size").iter().map(|n| n.max(1.) as usize).collect();
                let depth = doc.of(&d, "BitsPerSample").int()?.clamp(1, 32) as usize;
                let out = range.len() / 2;
                let data = doc.data(s).ok()?;
                let count = size.iter().try_fold(out, |n, s| n.checked_mul(*s)).filter(|n| *n <= 1 << 22 && !size.is_empty())?;
                let most = ((1u64 << depth) - 1) as f32;
                let values = (0..count).map(|i| (i * depth..(i + 1) * depth).fold(0u64, |v, b| v << 1 | (data.get(b / 8).copied().unwrap_or(0) >> (7 - b % 8) & 1) as u64) as f32 / most).collect();
                let encode = Some(nums("Encode")).filter(|e| e.len() == size.len() * 2).unwrap_or_else(|| size.iter().flat_map(|s| [0., (*s - 1) as f32]).collect());
                let decode = Some(nums("Decode")).filter(|e| e.len() == range.len()).unwrap_or_else(|| range.clone());
                Kind::Sampled { size, encode, decode, values, out }
            }
            2 => {
                let some = |key: &str, usual: f32| Some(nums(key)).filter(|v| !v.is_empty()).unwrap_or(vec![usual]);
                Kind::Power { from: some("C0", 0.), to: some("C1", 1.), n: doc.of(&d, "N").num().unwrap_or(1.) }
            }
            3 if depth < 4 => {
                let all: Vec<_> = doc.of(&d, "Functions").array().iter().take(1000).filter_map(|f| Self::one(doc, f, depth + 1)).collect();
                let (bounds, encode) = (nums("Bounds"), nums("Encode"));
                if all.is_empty() || bounds.len() + 1 < all.len() || encode.len() < all.len() * 2 {
                    return None;
                }
                Kind::Parts { all, bounds, encode }
            }
            4 => {
                let Obj::Stream(s) = &o else { return None };
                let text: String = doc.data(s).ok()?.iter().map(|b| *b as char).collect();
                let spaced = text.replace('{', " { ").replace('}', " } ");
                let mut words = spaced.split_whitespace();
                words.find(|w| *w == "{")?;
                Kind::Program(program(&mut words, 0))
            }
            _ => return None,
        };
        Some(Self { domain, range, kind })
    }
    pub fn all(list: &[Self], x: &[f32]) -> Vec<f32> {
        list.iter().flat_map(|f| f.at(x)).collect()
    }
    fn at(&self, x: &[f32]) -> Vec<f32> {
        let x: Vec<f32> = x.iter().enumerate().map(|(i, x)| match self.domain.get(i * 2..i * 2 + 2) {
            Some(d) => x.max(d[0]).min(d[1]),
            None => *x,
        }).collect();
        let first = x.first().copied().unwrap_or(0.);
        let mut out = match &self.kind {
            Kind::Power { from, to, n } => {
                let p = if *n == 1. { first } else { first.powf(*n) };
                from.iter().zip(to).map(|(a, b)| a + p * (b - a)).collect()
            }
            Kind::Parts { all, bounds, encode } => {
                let i = bounds.iter().take(all.len() - 1).position(|b| first < *b).unwrap_or(all.len() - 1);
                let lo = if i == 0 { self.domain.first().copied().unwrap_or(0.) } else { bounds[i - 1] };
                let hi = if i + 1 == all.len() { self.domain.get(1).copied().unwrap_or(1.) } else { bounds[i] };
                all[i].at(&[between(first, lo, hi, encode[i * 2], encode[i * 2 + 1])])
            }
            Kind::Sampled { size, encode, decode, values, out } => {
                let at: Vec<f32> = size.iter().enumerate().map(|(i, s)| {
                    let d = self.domain.get(i * 2..i * 2 + 2).unwrap_or(&[0., 1.]);
                    between(x.get(i).copied().unwrap_or(0.), d[0], d[1], encode[i * 2], encode[i * 2 + 1]).clamp(0., (*s - 1) as f32)
                }).collect();
                // Between the samples around it, in each direction.
                let n = size.len().min(6);
                let mut sum = vec![0.; *out];
                for corner in 0..1usize << n {
                    let (mut share, mut index, mut step) = (1., 0, 1);
                    for i in 0..size.len() {
                        let (low, part) = (at[i].floor(), at[i].fract());
                        let up = i < n && corner >> i & 1 == 1;
                        share *= if up { part } else if i < n { 1. - part } else { 1. };
                        index += (low as usize + up as usize).min(size[i] - 1) * step;
                        step *= size[i];
                    }
                    if share > 0. {
                        sum.iter_mut().enumerate().for_each(|(k, s)| *s += share * values.get(index * out + k).copied().unwrap_or(0.));
                    }
                }
                sum.iter().enumerate().map(|(k, v)| between(*v, 0., 1., decode[k * 2], decode[k * 2 + 1])).collect()
            }
            Kind::Program(steps) => {
                let mut stack = x.clone();
                let mut left = 10_000;
                run(steps, &mut stack, &mut left);
                let n = self.range.len() / 2;
                stack.split_off(stack.len().saturating_sub(n))
            }
        };
        for (i, v) in out.iter_mut().enumerate() {
            if let Some(r) = self.range.get(i * 2..i * 2 + 2) {
                *v = v.max(r[0]).min(r[1]);
            }
        }
        out
    }
}
fn program<'a>(words: &mut impl Iterator<Item = &'a str>, depth: usize) -> Vec<Step> {
    let mut out = vec![];
    let mut blocks = vec![];
    while let Some(w) = words.next() {
        match w {
            "{" if depth < 20 => blocks.push(program(words, depth + 1)),
            "}" => break,
            "if" => out.push(Step::If(blocks.pop().unwrap_or_default(), vec![])),
            "ifelse" => {
                let no = blocks.pop().unwrap_or_default();
                out.push(Step::If(blocks.pop().unwrap_or_default(), no));
            }
            w => out.push(w.parse().map_or_else(|_| Step::Do(w.into()), Step::Num)),
        }
    }
    out
}
fn run(steps: &[Step], s: &mut Vec<f32>, left: &mut usize) {
    for step in steps {
        if *left == 0 || s.len() > 200 {
            return;
        }
        *left -= 1;
        let op = match step {
            Step::Num(n) => {
                s.push(*n);
                continue;
            }
            Step::If(yes, no) => {
                let on = s.pop().unwrap_or(0.) != 0.;
                run(if on { yes } else { no }, s, left);
                continue;
            }
            Step::Do(op) => op.as_str(),
        };
        let truth = |b: bool| b as i32 as f32;
        match op {
            "true" => s.push(1.),
            "false" => s.push(0.),
            "pop" => drop(s.pop()),
            "dup" => s.extend(s.last().copied()),
            "exch" => {
                let n = s.len();
                if n > 1 {
                    s.swap(n - 1, n - 2);
                }
            }
            "copy" => {
                let n = s.pop().unwrap_or(0.).max(0.) as usize;
                s.extend_from_within(s.len().saturating_sub(n)..);
            }
            "index" => {
                let n = s.pop().unwrap_or(0.).max(0.) as usize;
                s.push(s.len().checked_sub(n + 1).map_or(0., |i| s[i]));
            }
            "roll" => {
                let (by, n) = (s.pop().unwrap_or(0.) as i64, s.pop().unwrap_or(0.).max(0.) as usize);
                let from = s.len().saturating_sub(n);
                let part = &mut s[from..];
                if !part.is_empty() {
                    part.rotate_right(by.rem_euclid(part.len() as i64) as usize);
                }
            }
            "abs" | "neg" | "ceiling" | "floor" | "round" | "truncate" | "sqrt" | "sin" | "cos" | "ln" | "log" | "cvi" | "cvr" | "not" => {
                let a = s.pop().unwrap_or(0.);
                s.push(match op {
                    "abs" => a.abs(),
                    "neg" => -a,
                    "ceiling" => a.ceil(),
                    "floor" => a.floor(),
                    "round" => a.round(),
                    "truncate" | "cvi" => a.trunc(),
                    "sqrt" => a.max(0.).sqrt(),
                    "sin" => a.to_radians().sin(),
                    "cos" => a.to_radians().cos(),
                    "ln" => a.max(f32::MIN_POSITIVE).ln(),
                    "log" => a.max(f32::MIN_POSITIVE).log10(),
                    "not" => truth(a == 0.),
                    _ => a,
                });
            }
            _ => {
                let (b, a) = (s.pop().unwrap_or(0.), s.pop().unwrap_or(0.));
                let (i, j) = (a as i32, b as i32);
                s.push(match op {
                    "add" => a + b,
                    "sub" => a - b,
                    "mul" => a * b,
                    "div" => if b == 0. { 0. } else { a / b },
                    "idiv" => i.checked_div(j).unwrap_or(0) as f32,
                    "mod" => i.checked_rem(j).unwrap_or(0) as f32,
                    "exp" => a.powf(b),
                    "atan" => a.atan2(b).to_degrees().rem_euclid(360.),
                    "eq" => truth(a == b),
                    "ne" => truth(a != b),
                    "gt" => truth(a > b),
                    "ge" => truth(a >= b),
                    "lt" => truth(a < b),
                    "le" => truth(a <= b),
                    "and" => (i & j) as f32,
                    "or" => (i | j) as f32,
                    "xor" => (i ^ j) as f32,
                    "bitshift" => if j >= 0 { i.checked_shl(j as u32) } else { i.checked_shr(-j as u32) }.unwrap_or(0) as f32,
                    _ => 0.,
                });
            }
        }
    }
}
