//! The objects a PDF file is made of: reads them from any PDF, also a damaged
//! one, and writes changed ones. What was read stays as it is; a save adds
//! the changes at the end of the file.
use super::{filter, past::{Past, FORMS, OUTSIDE, SAID, SUMMARY}, spare::Spare};
use crate::{crypt::{Password, PdfKey}, files::Result};
use std::{cell::Cell, collections::{BTreeMap, HashMap, HashSet}, sync::{Arc, Mutex}};

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Obj {
    #[default]
    Null,
    Bool(bool),
    Num(f64),
    Str(Arc<[u8]>),
    /// Each character stands for a byte.
    Name(Arc<str>),
    Array(Arc<Vec<Obj>>),
    Dict(Dict),
    Stream(Arc<Stream>),
    Ref(u32, u16),
}
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Dict(Arc<Vec<(Arc<str>, Obj)>>);
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub dict: Dict,
    pub data: Data,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    /// In the file, encrypted for this object if the file is.
    File { at: usize, len: usize, id: (u32, u16) },
    New(Vec<u8>),
}
static NULL: Obj = Obj::Null;

impl Obj {
    pub fn name(s: &str) -> Self {
        Self::Name(s.into())
    }
    pub fn text(s: &str) -> Self {
        // UTF-16 unless every reader has the characters.
        if s.is_ascii() {
            return Self::Str(s.as_bytes().into());
        }
        Self::Str([0xfe, 0xff].into_iter().chain(s.encode_utf16().flat_map(u16::to_be_bytes)).collect())
    }
    pub fn list(items: impl IntoIterator<Item = Obj>) -> Self {
        Self::Array(Arc::new(items.into_iter().collect()))
    }
    pub fn nums(items: impl IntoIterator<Item = f32>) -> Self {
        Self::list(items.into_iter().map(Obj::from))
    }
    pub fn stream(dict: Dict, data: &[u8]) -> Result<Self> {
        let data = super::deflate(data)?;
        Ok(Self::Stream(Arc::new(Stream { dict: dict.with("Filter", Obj::name("FlateDecode")), data: Data::New(data) })))
    }
    pub fn num(&self) -> Option<f32> {
        if let Obj::Num(n) = self { Some(*n as f32) } else { None }
    }
    pub fn int(&self) -> Option<i64> {
        if let Obj::Num(n) = self { Some(*n as i64) } else { None }
    }
    pub fn as_name(&self) -> &str {
        if let Obj::Name(n) = self { n } else { "" }
    }
    pub fn bytes(&self) -> &[u8] {
        if let Obj::Str(s) = self { s } else { &[] }
    }
    pub fn array(&self) -> &[Obj] {
        if let Obj::Array(a) = self { a } else { &[] }
    }
    /// A dictionary, also that of a stream; empty for anything else.
    pub fn dict(&self) -> Dict {
        match self {
            Obj::Dict(d) => d.clone(),
            Obj::Stream(s) => s.dict.clone(),
            _ => Dict::default(),
        }
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Obj::Null)
    }
    /// A string that people read.
    pub fn string(&self) -> String {
        let b = self.bytes();
        match b {
            [0xfe, 0xff, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()),
            [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
            _ => b.iter().map(|b| super::font::win_ansi(*b)).collect(),
        }
    }
}
impl From<f32> for Obj {
    fn from(n: f32) -> Self {
        // As short as it can be told apart on a page.
        Obj::Num((n as f64 * 1000.).round() / 1000.)
    }
}
impl From<i32> for Obj {
    fn from(n: i32) -> Self {
        Obj::Num(n as f64)
    }
}
impl From<Dict> for Obj {
    fn from(d: Dict) -> Self {
        Obj::Dict(d)
    }
}
impl Dict {
    pub fn new(items: impl IntoIterator<Item = (&'static str, Obj)>) -> Self {
        Self(Arc::new(items.into_iter().map(|(k, v)| (k.into(), v)).collect()))
    }
    pub fn get(&self, key: &str) -> &Obj {
        self.0.iter().find(|(k, _)| &**k == key).map_or(&NULL, |(_, v)| v)
    }
    pub fn has(&self, key: &str) -> bool {
        !self.get(key).is_null()
    }
    pub fn set(&mut self, key: &str, value: Obj) {
        let list = Arc::make_mut(&mut self.0);
        list.retain(|(k, _)| &**k != key);
        if !value.is_null() {
            list.push((key.into(), value));
        }
    }
    pub fn with(mut self, key: &str, value: Obj) -> Self {
        self.set(key, value);
        self
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Obj)> {
        self.0.iter().map(|(k, v)| (&**k, v))
    }
    /// What of it `keep` says.
    pub fn only(&self, keep: impl Fn(&str, &Obj) -> bool) -> Self {
        Self(Arc::new(self.0.iter().filter(|(k, v)| keep(k, v)).cloned().collect()))
    }
}

// ----- Reading ------------------------------------------------------------------

pub enum Token {
    Obj(Obj),
    /// A word that isn't an object, such as what to draw.
    Word(String),
}
/// Reads objects one after another.
pub struct Lexer<'a> {
    pub data: &'a [u8],
    pub at: usize,
    /// "1 0 R" is one object. Not where a page is drawn.
    refs: bool,
    /// For the strings of an encrypted file.
    key: Option<(&'a PdfKey, (u32, u16))>,
}
const DEEP: usize = 100;
fn space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}
fn ends(b: u8) -> bool {
    space(b) || b"()<>[]{}/%".contains(&b)
}
impl<'a> Lexer<'a> {
    pub fn content(data: &'a [u8]) -> Self {
        Self { data, at: 0, refs: false, key: None }
    }
    /// Reads an object as files have it.
    pub fn object(data: &'a [u8]) -> Self {
        Self::file(data, 0)
    }
    fn file(data: &'a [u8], at: usize) -> Self {
        Self { data, at, refs: true, key: None }
    }
    fn peek(&self, ahead: usize) -> u8 {
        self.data.get(self.at + ahead).copied().unwrap_or(0)
    }
    fn skip(&mut self) {
        while let Some(&b) = self.data.get(self.at) {
            if b == b'%' {
                while self.data.get(self.at).is_some_and(|b| !matches!(b, 10 | 13)) {
                    self.at += 1;
                }
            } else if space(b) {
                self.at += 1;
            } else {
                break;
            }
        }
    }
    fn word(&mut self) -> &'a [u8] {
        let from = self.at;
        while self.data.get(self.at).is_some_and(|b| !ends(*b)) {
            self.at += 1;
        }
        &self.data[from..self.at]
    }
    pub fn next(&mut self) -> Option<Token> {
        self.token(0)
    }
    fn obj(&mut self) -> Obj {
        match self.token(0) {
            Some(Token::Obj(o)) => o,
            _ => Obj::Null,
        }
    }
    fn token(&mut self, depth: usize) -> Option<Token> {
        self.skip();
        let b = *self.data.get(self.at)?;
        Some(Token::Obj(match b {
            b'/' => {
                self.at += 1;
                let word = self.word();
                let mut name = String::new();
                let mut i = 0;
                while i < word.len() {
                    let hex = |i: usize| word.get(i).and_then(|b| (*b as char).to_digit(16));
                    match (word[i], hex(i + 1), hex(i + 2)) {
                        (b'#', Some(a), Some(b)) => {
                            name.push((a * 16 + b) as u8 as char);
                            i += 2;
                        }
                        (b, ..) => name.push(b as char),
                    }
                    i += 1;
                }
                Obj::Name(name.into())
            }
            b'(' => self.decrypted(Self::string),
            b'<' if self.peek(1) == b'<' => {
                self.at += 2;
                let mut list: Vec<(Arc<str>, Obj)> = vec![];
                loop {
                    if depth >= DEEP {
                        break;
                    }
                    self.skip();
                    if self.at >= self.data.len() {
                        break;
                    }
                    if self.peek(0) == b'>' {
                        self.at += 1 + (self.peek(1) == b'>') as usize;
                        break;
                    }
                    match self.token(depth + 1)? {
                        Token::Obj(Obj::Name(key)) => match self.token(depth + 1)? {
                            Token::Obj(value) => {
                                if !value.is_null() && !list.iter().any(|l| l.0 == key) {
                                    list.push((key, value));
                                }
                            }
                            Token::Word(w) if w == "endobj" || w == "stream" => break,
                            Token::Word(_) => {}
                        },
                        Token::Word(w) if w == "endobj" || w == "stream" => break,
                        _ => {}
                    }
                }
                Obj::Dict(Dict(Arc::new(list)))
            }
            b'<' => self.decrypted(Self::hex),
            b'[' => {
                self.at += 1;
                let mut list = vec![];
                loop {
                    if depth >= DEEP {
                        break;
                    }
                    self.skip();
                    if self.at >= self.data.len() {
                        break;
                    }
                    if self.peek(0) == b']' {
                        self.at += 1;
                        break;
                    }
                    match self.token(depth + 1)? {
                        Token::Obj(o) => list.push(o),
                        Token::Word(w) if w == "endobj" => break,
                        Token::Word(_) => {}
                    }
                }
                Obj::Array(Arc::new(list))
            }
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                let word = self.word();
                let n = number(word);
                if self.refs && word.iter().all(u8::is_ascii_digit) {
                    // "12 0 R"
                    let back = self.at;
                    self.skip();
                    let gen = self.word();
                    if !gen.is_empty() && gen.len() < 6 && gen.iter().all(u8::is_ascii_digit) {
                        self.skip();
                        if self.word() == b"R" {
                            return Some(Token::Obj(if n as u64 > HIGHEST as u64 { Obj::Null } else { Obj::Ref(n as u32, number(gen) as u16) }));
                        }
                    }
                    self.at = back;
                }
                Obj::Num(n)
            }
            b')' | b'>' | b']' | b'{' | b'}' => {
                self.at += 1;
                return Some(Token::Word((b as char).to_string()));
            }
            _ => match self.word() {
                b"true" => Obj::Bool(true),
                b"false" => Obj::Bool(false),
                b"null" => Obj::Null,
                w => return Some(Token::Word(w.iter().map(|b| *b as char).collect())),
            },
        }))
    }
    fn decrypted(&mut self, read: fn(&mut Self) -> Vec<u8>) -> Obj {
        let data = read(self);
        Obj::Str(match self.key {
            Some((key, id)) => key.decrypt(id, &data, true),
            None => data,
        }.into())
    }
    fn string(&mut self) -> Vec<u8> {
        self.at += 1;
        let (mut out, mut open) = (vec![], 1);
        while let Some(&b) = self.data.get(self.at) {
            self.at += 1;
            match b {
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        break;
                    }
                }
                b'\\' => {
                    let c = self.peek(0);
                    self.at += 1;
                    out.push(match c {
                        b'n' => 10,
                        b'r' => 13,
                        b't' => 9,
                        b'b' => 8,
                        b'f' => 12,
                        b'0'..=b'7' => {
                            let mut v = (c - b'0') as u32;
                            for _ in 0..2 {
                                if let d @ b'0'..=b'7' = self.peek(0) {
                                    v = v * 8 + (d - b'0') as u32;
                                    self.at += 1;
                                }
                            }
                            v as u8
                        }
                        13 => {
                            self.at += (self.peek(0) == 10) as usize;
                            continue;
                        }
                        10 => continue,
                        c => c,
                    });
                    continue;
                }
                _ => {}
            }
            out.push(b);
        }
        out
    }
    fn hex(&mut self) -> Vec<u8> {
        self.at += 1;
        let mut digits = vec![];
        while let Some(&b) = self.data.get(self.at) {
            self.at += 1;
            if b == b'>' {
                break;
            }
            digits.extend((b as char).to_digit(16));
        }
        digits.chunks(2).map(|d| (d[0] * 16 + d.get(1).unwrap_or(&0)) as u8).collect()
    }
}
fn number(word: &[u8]) -> f64 {
    let text = std::str::from_utf8(word).unwrap_or("0");
    text.parse().ok().filter(|n: &f64| n.is_finite()).unwrap_or_else(|| {
        // "--5" and "1.2-3" are in files, and other programs read them so.
        let sign = if text.starts_with('-') { -1. } else { 1. };
        let rest = text.trim_start_matches(['-', '+']);
        let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
        sign * rest[..end].parse().unwrap_or(0.)
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// Where it is in the file.
    At(usize),
    /// In a stream of objects, by the number of that.
    In(u32),
    /// Deleted: an older place in the file no longer counts.
    Gone,
}
struct File {
    data: Arc<Vec<u8>>,
    places: HashMap<u32, Place>,
    trailer: Dict,
    key: Option<PdfKey>,
    /// Where the last list of places is; None if it had to be made anew.
    start: Option<usize>,
    /// That list is a stream.
    packed: bool,
    seen: Mutex<HashMap<u32, Obj>>,
    /// By where they are, so that versions of the file can share them.
    packs: Arc<Mutex<HashMap<usize, Arc<Pack>>>>,
    /// This is the file as it was: where objects are is there, and not in `places`.
    past: Option<(Arc<History>, i32)>,
}
/// One list of where objects are, which a version of the file ends with.
struct Section {
    at: usize,
    places: Vec<(u32, Place)>,
    trailer: Dict,
    /// It is a stream.
    packed: bool,
}
/// The versions of a file: where each object is from one of them on.
pub struct History {
    versions: HashMap<u32, Vec<(i32, Place)>>,
    trailers: Vec<Dict>,
    pub first: i32,
    pub last: i32,
    /// There were others that can't be found.
    pub cut: bool,
}
impl History {
    fn place(&self, n: u32, version: i32) -> Option<(i32, Place)> {
        let all = self.versions.get(&n)?;
        all[..all.partition_point(|v| v.0 <= version)].last().copied()
    }
    /// Since when an object is as it was in this version.
    pub fn since(&self, n: u32, version: i32) -> i32 {
        match self.place(n, version) {
            Some((from, Place::In(pack))) => from.max(self.place(pack, version).map_or(0, |p| p.0)),
            Some((from, _)) => from,
            None => 0,
        }
    }
    pub fn objects(&self) -> impl Iterator<Item = u32> + '_ {
        self.versions.keys().copied()
    }
    /// From when to when an object was the same.
    pub fn ranges(&self, n: u32) -> impl Iterator<Item = (i32, i32)> + '_ {
        let all = self.versions.get(&n).map_or(&[][..], Vec::as_slice);
        all.iter().enumerate().map(|(i, v)| (v.0, all.get(i + 1).map_or(self.last, |n| n.0 - 1)))
    }
}
impl File {
    fn new(data: Arc<Vec<u8>>) -> Self {
        Self { data, places: HashMap::new(), trailer: Dict::default(), key: None, start: None, packed: false, seen: Mutex::default(), packs: Arc::default(), past: None }
    }
    fn place(&self, n: u32) -> Option<Place> {
        match &self.past {
            Some((h, version)) => h.place(n, *version).map(|p| p.1),
            None => self.places.get(&n).copied(),
        }
    }
}
/// A stream of objects, with where each of them is.
struct Pack(Vec<u8>, Vec<(u32, usize)>);

/// A PDF and what was changed in it. Copies share the file.
#[derive(Clone)]
pub struct Doc {
    file: Arc<File>,
    changes: BTreeMap<u32, Obj>,
    lock: Lock,
    /// The owner's password was given since it was opened.
    owned: bool,
}
/// How a PDF will be encrypted when it is saved.
#[derive(Clone, Default)]
enum Lock {
    /// As its file is, or not at all if that isn't.
    #[default]
    AsFile,
    Off,
    /// With another password: what says how, and the key.
    On(Arc<(Dict, PdfKey)>),
}
const DAMAGED: &str = "This PDF is damaged, so Wordpad++ can't open it.";
/// The highest number an object can have (ISO 32000-1, annex C).
const HIGHEST: u32 = 8_388_607;
/// The largest file that is opened.
pub const LIMIT: usize = 256 << 20;

fn find(data: &[u8], what: &[u8], from: usize) -> Option<usize> {
    data.get(from..)?.windows(what.len()).position(|w| w == what).map(|i| i + from)
}
fn uint(data: &[u8]) -> usize {
    data.iter().fold(0, |n: usize, b| n.wrapping_shl(8) | *b as usize)
}

impl Doc {
    fn of_file(file: Arc<File>) -> Self {
        Self { file, changes: BTreeMap::new(), lock: Lock::AsFile, owned: false }
    }
    pub fn open(data: Vec<u8>, password: Option<&Password>) -> Result<Self> {
        Self::open_with(data, |doc| doc.unlock(password))
    }
    fn open_with(data: Vec<u8>, unlock: impl Fn(&mut Self) -> Result<()>) -> Result<Self> {
        if find(&data[..data.len().min(1024)], b"%PDF", 0).is_none() {
            return Err(DAMAGED.into());
        }
        let mut file = File::new(Arc::new(data));
        let tail = file.data.len().saturating_sub(2048);
        let start = file.data[tail..].windows(9).rposition(|w| w == b"startxref").map(|i| Lexer::file(&file.data, tail + i + 9).obj().int().unwrap_or(0) as usize);
        let read = start.is_some_and(|at| file.lists(at).is_some());
        file.start = start.filter(|_| read);
        file.places.retain(|n, _| *n <= HIGHEST);
        let mut doc = Self::of_file(Arc::new(file));
        unlock(&mut doc)?;
        if !read || doc.pages().is_empty() {
            // What says where things are is wrong: look for them.
            let mut file = Arc::try_unwrap(doc.file).map_err(|_| DAMAGED)?;
            file.search();
            file.places.retain(|n, _| *n <= HIGHEST);
            file.key = None;
            doc = Self::of_file(Arc::new(file));
            unlock(&mut doc)?;
            if doc.pages().is_empty() {
                return Err(DAMAGED.into());
            }
        }
        Ok(doc)
    }
    /// What says how the file is encrypted, and the part of its number that
    /// counts for that.
    fn lock_of(&self) -> (Dict, Vec<u8>) {
        let t = &self.file.trailer;
        (self.of(t, "Encrypt").dict(), self.of(t, "ID").array().first().map(|i| self.get(i).bytes().to_vec()).unwrap_or_default())
    }
    fn unlock(&mut self, password: Option<&Password>) -> Result<()> {
        let how = self.get(self.file.trailer.get("Encrypt"));
        if how.is_null() {
            return Ok(());
        }
        let (dict, id) = self.lock_of();
        let key = PdfKey::open(&dict, &id, password)?;
        let file = Arc::get_mut(&mut self.file).ok_or(DAMAGED)?;
        // How it is encrypted isn't encrypted itself, so that stays as it is.
        let known = if let Obj::Ref(n, _) = *file.trailer.get("Encrypt") { Some((n, how)) } else { None };
        file.key = Some(key);
        file.seen = Mutex::new(known.into_iter().collect());
        file.packs = Arc::default();
        Ok(())
    }
    /// The object itself, where `o` can be a reference.
    pub fn get(&self, o: &Obj) -> Obj {
        let mut o = o.clone();
        for _ in 0..32 {
            let Obj::Ref(n, _) = o else { return o };
            o = self.object(n);
        }
        Obj::Null
    }
    /// The same for what a dictionary has under a name.
    pub fn of(&self, d: &Dict, key: &str) -> Obj {
        self.get(d.get(key))
    }
    pub fn object(&self, n: u32) -> Obj {
        if let Some(o) = self.changes.get(&n) {
            return o.clone();
        }
        if let Some(o) = self.file.seen.lock().unwrap_or_else(|e| e.into_inner()).get(&n) {
            return o.clone();
        }
        let o = self.read(n).unwrap_or_default();
        self.file.seen.lock().unwrap_or_else(|e| e.into_inner()).insert(n, o.clone());
        o
    }
    fn read(&self, n: u32) -> Option<Obj> {
        match self.file.place(n)? {
            Place::At(at) => self.file.object_at(at, Some(n), &|o| self.length(o)).map(|o| o.1),
            Place::In(pack) => {
                // Only one in the file itself, or this has no end.
                let Some(Place::At(at)) = self.file.place(pack) else { return None };
                let known = self.file.packs.lock().unwrap_or_else(|e| e.into_inner()).get(&at).cloned();
                let pack = match known {
                    Some(p) => p,
                    None => {
                        let Obj::Stream(s) = self.file.object_at(at, Some(pack), &|o| self.length(o)).map(|o| o.1)? else { return None };
                        let p = Arc::new(self.pack(&s)?);
                        self.file.packs.lock().unwrap_or_else(|e| e.into_inner()).insert(at, p.clone());
                        p
                    }
                };
                let at = pack.1.iter().find(|p| p.0 == n)?.1;
                Some(Lexer::file(&pack.0, at).obj())
            }
            Place::Gone => None,
        }
    }
    /// How much there is of the packed objects that an object is in.
    #[cfg(test)]
    pub fn packed_size(&self, n: u32) -> Option<usize> {
        self.object(n);
        let Some(Place::In(pack)) = self.file.place(n) else { return None };
        let Some(Place::At(at)) = self.file.place(pack) else { return None };
        self.file.packs.lock().ok()?.get(&at).map(|p| p.0.len())
    }
    /// A stream's length, which can be an object of its own. Nothing further
    /// is looked up for it, as that could lead back here.
    fn length(&self, o: &Obj) -> Obj {
        match o {
            Obj::Ref(n, _) => match (self.changes.get(n), self.file.place(*n)) {
                (Some(o), _) => o.clone(),
                (_, Some(Place::At(at))) => self.file.object_at(at, Some(*n), &|o| o.clone()).map(|o| o.1).unwrap_or_default(),
                _ => Obj::Null,
            },
            o => o.clone(),
        }
    }
    fn pack(&self, s: &Stream) -> Option<Pack> {
        let data = self.data(s).ok()?;
        let (count, first) = (s.dict.get("N").int()?, s.dict.get("First").int()? as usize);
        let mut l = Lexer::file(&data, 0);
        l.refs = false;
        let list = (0..count.clamp(0, 100_000)).map_while(|_| Some((l.obj().int()? as u32, first.checked_add(l.obj().int()? as usize)?))).collect();
        Some(Pack(data, list))
    }
    /// A stream's data as it is in the file, but not encrypted.
    pub fn raw(&self, s: &Stream) -> Vec<u8> {
        match &s.data {
            Data::New(d) => d.clone(),
            Data::File { at, len, id } => {
                let data = &self.file.data[*at..at + len];
                // The list of places is never encrypted.
                match &self.file.key {
                    Some(key) if !self.is_plain(s, key) => key.decrypt(*id, data, false),
                    _ => data.to_vec(),
                }
            }
        }
    }
    /// Whether a stream isn't encrypted in a file that is: its list of places,
    /// and what says so itself.
    fn is_plain(&self, s: &Stream, key: &PdfKey) -> bool {
        let kind = s.dict.get("Type").as_name();
        let own = || {
            let (how, params) = (self.of(&s.dict, "Filter"), self.of(&s.dict, "DecodeParms"));
            let names = if let Obj::Array(a) = &how { a.to_vec() } else { vec![how.clone()] };
            let at = names.iter().position(|n| self.get(n).as_name() == "Crypt")?;
            let params = if let Obj::Array(a) = &params { self.get(a.get(at)?) } else { params };
            Some(matches!(params.dict().get("Name").as_name(), "" | "Identity"))
        };
        kind == "XRef" || kind == "Metadata" && !key.metadata || own().unwrap_or(false)
    }
    /// The same dictionary without its own way of being encrypted.
    fn without_crypt(&self, d: &Dict) -> Dict {
        let (how, params) = (self.of(d, "Filter"), self.of(d, "DecodeParms"));
        match how {
            Obj::Name(n) if &*n == "Crypt" => d.clone().with("Filter", Obj::Null).with("DecodeParms", Obj::Null),
            Obj::Array(a) if a.iter().any(|n| self.get(n).as_name() == "Crypt") => {
                let left: Vec<usize> = (0..a.len()).filter(|i| self.get(&a[*i]).as_name() != "Crypt").collect();
                let params = params.array().iter().enumerate().filter(|p| left.contains(&p.0)).map(|p| p.1.clone()).collect::<Vec<_>>();
                let d = d.clone().with("Filter", Obj::list(left.iter().map(|i| a[*i].clone()).collect::<Vec<_>>()));
                d.with("DecodeParms", if params.is_empty() { Obj::Null } else { Obj::list(params) })
            }
            _ => d.clone(),
        }
    }

    // ----- Encryption ------------------------------------------------------------------

    /// The key that it is saved with.
    fn key(&self) -> Option<&PdfKey> {
        match &self.lock {
            Lock::AsFile => self.file.key.as_ref(),
            Lock::Off => None,
            Lock::On(how) => Some(&how.1),
        }
    }
    /// Whether it will be encrypted when it is saved.
    pub fn is_locked(&self) -> bool {
        self.key().is_some()
    }
    /// Whether it will be encrypted in another way than its file is.
    pub fn is_relocked(&self) -> bool {
        !matches!(self.lock, Lock::AsFile)
    }
    /// Whether everything can be done with it: it was opened with its owner's
    /// password, or has none.
    pub fn is_owned(&self) -> bool {
        self.owned || self.file.key.as_ref().is_none_or(|k| k.rights.is_none())
    }
    /// Takes the owner's password.
    pub fn own(&mut self, password: &Password) -> Result<()> {
        let (how, id) = self.lock_of();
        self.owned = self.is_owned() || PdfKey::open(&how, &id, Some(password)).is_ok_and(|k| k.rights.is_none());
        if self.owned { Ok(()) } else { Err("That isn't the owner's password of this PDF. Check it and try again.".into()) }
    }
    /// Encrypts it with a password from the next save on, or not any more.
    pub fn lock(&mut self, password: Option<&Password>) -> Result<()> {
        if !self.is_owned() {
            return Err("The author of this PDF doesn't allow this change.".into());
        }
        let how = self.lock_of().0;
        if how.has("EFF") && how.get("EFF") != how.get("StmF") {
            return Err("The files that are attached to this PDF are encrypted in a way of their own, so Wordpad++ can't change its encryption.".into());
        }
        self.lock = match password {
            Some(p) => {
                let text = crate::crypt::Pdf::new(p)?.dictionary;
                let how = Lexer::file(text.as_bytes(), 0).obj().dict();
                let key = PdfKey::open(&how, b"", Some(p))?;
                Lock::On(Arc::new((how, key)))
            }
            None if self.file.key.is_some() => Lock::Off,
            None => Lock::AsFile,
        };
        Ok(())
    }

    /// What the file was before, as far as that is still in it. Without `all`
    /// only what it is.
    pub fn history(&self, all: bool) -> History {
        let only = |cut| History { versions: self.file.places.iter().map(|(n, p)| (*n, vec![(0, *p)])).collect(), trailers: vec![self.file.trailer.clone()], first: 0, last: 0, cut };
        if !all {
            return only(false);
        }
        let Some((mut list, mut cut)) = self.file.start.and_then(|at| self.file.sections(at)) else { return only(self.file.ends_before(usize::MAX)) };
        // A file that is made to be shown while it is loaded has an end early.
        if find(&self.file.data[..self.file.data.len().min(1024)], b"/Linearized", 0).is_none() {
            cut |= list.last().is_some_and(|s| self.file.ends_before(s.at));
        }
        list.reverse();
        let mut out = History { versions: HashMap::new(), trailers: vec![], first: 0, last: list.len() as i32 - 1, cut };
        let mut trailer = Dict::default();
        for (i, part) in list.into_iter().enumerate() {
            let mut own = HashSet::new();
            for (n, place) in part.places.into_iter().filter(|p| p.0 <= HIGHEST && own.insert(p.0)) {
                let all = out.versions.entry(n).or_default();
                if all.last().is_none_or(|l| l.1 != place) {
                    all.push((i as i32, place));
                }
            }
            if part.trailer.has("Root") {
                trailer = part.trailer;
            }
            out.trailers.push(trailer.clone());
        }
        // The first ones can be no whole document.
        let out = Arc::new(out);
        let whole = |r: &i32| {
            let was = self.at(&out, *r);
            was.of(&was.catalog().1, "Pages").dict().iter().next().is_some()
        };
        let first = (0..out.last).find(whole).unwrap_or(out.last);
        History { first, ..Arc::into_inner(out).unwrap_or_else(|| only(true)) }
    }
    /// The document as it was in one of these versions.
    pub fn at(&self, history: &Arc<History>, version: i32) -> Self {
        if version == history.last {
            return Self::of_file(self.file.clone());
        }
        let trailer = history.trailers[version as usize].clone();
        let file = File { trailer, key: self.file.key.clone(), packs: self.file.packs.clone(), past: Some((history.clone(), version)), ..File::new(self.file.data.clone()) };
        Self::of_file(Arc::new(file))
    }
    /// The objects that were read so far.
    pub fn looked_at(&self) -> Vec<u32> {
        self.file.seen.lock().unwrap_or_else(|e| e.into_inner()).keys().copied().collect()
    }
    /// Whether something isn't as the file has it.
    pub fn changed(&self) -> bool {
        !self.changes.is_empty()
    }
    /// Where an object is, if it is as the file has it.
    fn place(&self, n: u32) -> Option<Place> {
        self.file.place(n).filter(|_| !self.changes.contains_key(&n))
    }
    /// Whether both have the same object there, without reading it.
    pub fn has_same(&self, other: &Self, n: u32) -> bool {
        let place = self.place(n);
        place.is_some() && place == other.place(n) && !matches!(place, Some(Place::In(pack)) if self.place(pack) != other.place(pack))
    }
    /// What a stream holds. An error for a picture format, which `picture`
    /// reads.
    pub fn data(&self, s: &Stream) -> Result<Vec<u8>> {
        match self.unpacked(s)? {
            (data, None) => Ok(data),
            _ => Err("This is a picture.".into()),
        }
    }
    /// The same, but only if nothing of it is damaged or missing.
    pub fn whole(&self, s: &Stream) -> Option<Vec<u8>> {
        let whole = Cell::new(true);
        match self.unpack(s, &whole).ok()? {
            (data, None) if whole.get() => Some(data),
            _ => None,
        }
    }
    /// The same, up to a picture format, with its name and settings.
    pub fn unpacked(&self, s: &Stream) -> Result<(Vec<u8>, Option<(String, Dict)>)> {
        self.unpack(s, &Cell::new(true))
    }
    fn unpack(&self, s: &Stream, whole: &Cell<bool>) -> Result<(Vec<u8>, Option<(String, Dict)>)> {
        let list = |long: &str, short: &str| match self.of(&s.dict, if s.dict.has(long) { long } else { short }) {
            Obj::Array(a) => a.iter().map(|o| self.get(o)).collect(),
            Obj::Null => vec![],
            o => vec![o],
        };
        let (names, params) = (list("Filter", "F"), list("DecodeParms", "DP"));
        filter::decode(self.raw(s), &names, whole, |i| {
            let mut d = params.get(i).map(Obj::dict).unwrap_or_default();
            for (k, v) in d.clone().iter() {
                if matches!(v, Obj::Ref(..)) {
                    d.set(k, self.get(v));
                }
            }
            d
        })
    }
    /// A stream that is written where it is drawn.
    pub fn inline(dict: Dict, data: &[u8]) -> Stream {
        Stream { dict, data: Data::New(data.to_vec()) }
    }
    pub fn catalog(&self) -> (u32, Dict) {
        let n = if let Obj::Ref(n, _) = self.file.trailer.get("Root") { *n } else { 0 };
        (n, self.object(n).dict())
    }
}

impl File {
    /// The object that begins here, with its number; it has to be `want` if
    /// that is given.
    fn object_at(&self, at: usize, want: Option<u32>, get: &dyn Fn(&Obj) -> Obj) -> Option<(u32, Obj)> {
        let mut l = Lexer::file(&self.data, at);
        l.refs = false;
        let (n, gen) = (l.obj().int()? as u32, l.obj().int()? as u16);
        if want.is_some_and(|w| w != n) || !matches!(l.next()?, Token::Word(w) if w == "obj") {
            return None;
        }
        l.refs = true;
        l.key = self.key.as_ref().map(|k| (k, (n, gen)));
        let o = l.obj();
        let Obj::Dict(dict) = o else { return Some((n, o)) };
        l.skip();
        if !self.data.get(l.at..).is_some_and(|d| d.starts_with(b"stream")) {
            return Some((n, Obj::Dict(dict)));
        }
        let mut at = l.at + 6;
        at += match self.data.get(at..) {
            Some([13, 10, ..]) => 2,
            Some([10 | 13, ..]) => 1,
            _ => 0,
        };
        let said = get(dict.get("Length")).int().and_then(|n| usize::try_from(n).ok()).filter(|len| {
            // It can be wrong.
            at.checked_add(*len).and_then(|end| self.data.get(end..)).is_some_and(|rest| {
                let gap = rest.iter().take(4).take_while(|b| space(**b)).count();
                rest[gap..].starts_with(b"endstream")
            })
        });
        let len = said.or_else(|| {
            let end = find(&self.data, b"endstream", at).or_else(|| find(&self.data, b"endobj", at)).unwrap_or(self.data.len());
            let data = &self.data[at..end];
            Some(data.strip_suffix(b"\r\n").or_else(|| data.strip_suffix(b"\n")).or_else(|| data.strip_suffix(b"\r")).unwrap_or(data).len())
        })?;
        Some((n, Obj::Stream(Arc::new(Stream { dict, data: Data::File { at, len, id: (n, gen) } }))))
    }
    /// Reads where the objects are, from the newest list to the oldest.
    fn lists(&mut self, start: usize) -> Option<()> {
        let (list, _) = self.sections(start)?;
        self.packed |= list[0].packed;
        for part in list {
            for (n, place) in part.places {
                self.places.entry(n).or_insert(place);
            }
            if self.trailer.get("Root").is_null() {
                self.trailer = part.trailer;
            }
        }
        (!self.trailer.get("Root").is_null()).then_some(())
    }
    /// The lists, the newest first, and whether some are missing.
    fn sections(&self, start: usize) -> Option<(Vec<Section>, bool)> {
        let (mut next, mut seen, mut out, mut cut) = (vec![start], HashSet::new(), vec![], false);
        while let Some(at) = next.pop() {
            if !seen.insert(at) || seen.len() > 10_000 {
                cut = true;
                continue;
            }
            let mut l = Lexer::file(&self.data, at);
            l.skip();
            let mut places = vec![];
            let (trailer, packed) = if self.data.get(l.at..)?.starts_with(b"xref") {
                l.at += 4;
                loop {
                    l.skip();
                    if self.data.get(l.at..)?.starts_with(b"trailer") {
                        l.at += 7;
                        break;
                    }
                    l.refs = false;
                    let (from, count) = (l.obj().int()? as u32, l.obj().int()?);
                    for i in 0..count {
                        let (place, _) = (l.obj().int()?, l.obj().int()?);
                        let Token::Word(kind) = l.next()? else { return None };
                        places.push((from.checked_add(i as u32)?, if kind == "n" { Place::At(place as usize) } else { Place::Gone }));
                    }
                }
                l.refs = true;
                let trailer = l.obj().dict();
                // Read before the older ones.
                next.extend(trailer.get("Prev").int().map(|p| p as usize));
                // The rest of this one, for programs that know of it.
                if let Some(rest) = trailer.get("XRefStm").int().map(|p| p as usize).filter(|at| seen.insert(*at)) {
                    let (_, Obj::Stream(s)) = self.object_at(rest, None, &|o| o.clone())? else { return None };
                    places.extend(self.stream_list(&s)?);
                    next.extend(s.dict.get("Prev").int().map(|p| p as usize).filter(|at| !next.contains(at)));
                }
                (trailer, false)
            } else {
                let (_, Obj::Stream(s)) = self.object_at(at, None, &|o| o.clone())? else { return None };
                places = self.stream_list(&s)?;
                next.extend(s.dict.get("Prev").int().map(|p| p as usize));
                (s.dict.clone(), true)
            };
            out.push(Section { at, places, trailer, packed });
        }
        Some((out, cut))
    }
    /// Whether an earlier version of the file ends before this place: there is
    /// a mark for its end, with more objects after it.
    fn ends_before(&self, at: usize) -> bool {
        let mut from = 0;
        while let Some(i) = find(&self.data, b"%%EOF", from).filter(|i| *i < at) {
            from = i + 5;
            let mut l = Lexer::file(&self.data, from);
            l.refs = false;
            if l.obj().int().is_some() && l.obj().int().is_some() && matches!(l.next(), Some(Token::Word(w)) if w == "obj") {
                return true;
            }
        }
        false
    }
    fn stream_list(&self, s: &Stream) -> Option<Vec<(u32, Place)>> {
        let Data::File { at, len, .. } = s.data else { return None };
        let names: Vec<Obj> = match s.dict.get("Filter") {
            Obj::Array(a) => a.to_vec(),
            Obj::Null => vec![],
            o => vec![o.clone()],
        };
        let params = s.dict.get("DecodeParms").clone();
        let data = filter::decode(self.data[at..at + len].to_vec(), &names, &Cell::new(true), |i| params.array().get(i).unwrap_or(&params).dict()).ok()?.0;
        let w: Vec<usize> = s.dict.get("W").array().iter().map(|n| n.int().unwrap_or(0).clamp(0, 8) as usize).collect();
        let &[a, b, c] = &w[..] else { return None };
        let size = s.dict.get("Size").int()?;
        let parts: Vec<i64> = if s.dict.has("Index") { s.dict.get("Index").array().iter().filter_map(Obj::int).collect() } else { vec![0, size] };
        let mut rows = data.chunks_exact((a + b + c).max(1));
        let mut out = vec![];
        for part in parts.chunks_exact(2) {
            for n in part[0]..part[0].saturating_add(part[1]) {
                let Some(row) = rows.next() else { break };
                let place = match if a == 0 { 1 } else { uint(&row[..a]) } {
                    0 => Place::Gone,
                    1 => Place::At(uint(&row[a..a + b])),
                    2 => Place::In(uint(&row[a..a + b]) as u32),
                    _ => continue,
                };
                out.push((n as u32, place));
            }
        }
        Some(out)
    }
    /// Finds the objects of a damaged file by looking at all of it.
    fn search(&mut self) {
        self.places.clear();
        (self.start, self.packed) = (None, true);
        *self.seen.get_mut().unwrap_or_else(|e| e.into_inner()) = HashMap::new();
        self.packs = Arc::default();
        let mut packs = vec![];
        let (mut root, mut trailer) = (None, Dict::default());
        let mut from = 0;
        while let Some(at) = find(&self.data, b"obj", from) {
            from = at + 3;
            // "12 0 obj", read from the right.
            let mut i = at;
            let mut back = |digits: bool| {
                let end = i;
                while i > 0 && if digits { self.data[i - 1].is_ascii_digit() } else { space(self.data[i - 1]) } {
                    i -= 1;
                }
                end - i
            };
            back(false);
            if back(true) == 0 || back(false) == 0 || back(true) == 0 {
                continue;
            }
            let Some((n, o)) = self.object_at(i, None, &|o| o.clone()) else { continue };
            self.places.insert(n, Place::At(i));
            let d = o.dict();
            match d.get("Type").as_name() {
                "Catalog" => root = Some(n),
                "ObjStm" => packs.push(n),
                "XRef" => trailer = d.clone(),
                _ => {}
            }
            if let Obj::Stream(s) = &o {
                if let Data::File { at, len, .. } = s.data {
                    from = at + len;
                }
            }
        }
        from = 0;
        while let Some(at) = find(&self.data, b"trailer", from) {
            from = at + 7;
            let d = Lexer::file(&self.data, from).obj().dict();
            if d.has("Root") {
                trailer = d;
            }
        }
        if trailer.has("Encrypt") {
            // What is packed can't be read yet: it is found by the old list.
            self.trailer = trailer.clone();
        }
        let doc = Doc::of_file(Arc::new(File { places: self.places.clone(), trailer: trailer.clone(), packed: true, ..File::new(std::mem::take(&mut self.data)) }));
        for n in packs {
            let Some(p) = (if let Obj::Stream(s) = doc.object(n) { doc.pack(&s) } else { None }) else { continue };
            for (inner, at) in &p.1 {
                if Lexer::file(&p.0, *at).obj().dict().get("Type").as_name() == "Catalog" {
                    root = Some(*inner);
                }
                self.places.entry(*inner).or_insert(Place::In(n));
            }
        }
        if let Ok(file) = Arc::try_unwrap(doc.file) {
            self.data = file.data;
        }
        if let (false, Some(n)) = (trailer.has("Root"), root) {
            trailer.set("Root", Obj::Ref(n, 0));
        }
        self.trailer = trailer;
    }
}

// ----- Pages ------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Page {
    /// The number of its object.
    pub id: u32,
    pub dict: Dict,
    pub resources: Dict,
    /// What is shown of it: left, bottom, right, top.
    pub area: [f32; 4],
    /// Turned clockwise: 0, 90, 180 or 270.
    pub turn: i32,
}
impl Page {
    /// Its width and height as it is shown, in points.
    pub fn size(&self) -> (f32, f32) {
        let (w, h) = (self.area[2] - self.area[0], self.area[3] - self.area[1]);
        if self.turn % 180 == 0 { (w, h) } else { (h, w) }
    }
}
/// More than any real document has.
const MOST_PAGES: usize = 500_000;
struct PageList {
    pages: Vec<Page>,
    /// What the one looked at is in.
    above: Vec<u32>,
    steps: usize,
    whole: bool,
}
/// What pages can have from what they are in.
const INHERITED: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

impl Doc {
    pub fn pages(&self) -> Vec<Page> {
        self.page_list().0
    }
    /// The pages, and whether they are all there. Where some can't be read, the
    /// list must not be written back: those would be gone from the file.
    pub fn page_list(&self) -> (Vec<Page>, bool) {
        let mut all = PageList { pages: vec![], above: vec![], steps: 0, whole: true };
        self.walk(self.catalog().1.get("Pages"), &Dict::default(), &mut all);
        (all.pages, all.whole)
    }
    fn walk(&self, node: &Obj, from: &Dict, list: &mut PageList) {
        let Obj::Ref(id, _) = *node else {
            list.whole &= node.is_null();
            return;
        };
        // Something that is inside of itself isn't another page.
        if list.above.contains(&id) {
            return;
        }
        list.steps += 1;
        if list.above.len() > 60 || list.pages.len() >= MOST_PAGES || list.steps > MOST_PAGES * 4 {
            list.whole = false;
            return;
        }
        let dict = self.object(id).dict();
        let mut all = from.clone();
        for key in INHERITED {
            if dict.has(key) {
                all.set(key, dict.get(key).clone());
            }
        }
        if let Obj::Array(kids) = self.of(&dict, "Kids") {
            list.above.push(id);
            for kid in kids.iter() {
                self.walk(kid, &all, list);
            }
            list.above.pop();
        } else if dict.has("Kids") || dict.get("Type").as_name() == "Pages" {
            // Pages that can't be found.
            list.whole = false;
        } else if dict.iter().next().is_some() {
            let area = |key: &str| self.rect(all.get(key)).filter(|r| r[2] - r[0] > 1. && r[3] - r[1] > 1.);
            let media = area("MediaBox").unwrap_or([0., 0., 612., 792.]);
            let crop = area("CropBox").map(|c| [c[0].max(media[0]), c[1].max(media[1]), c[2].min(media[2]), c[3].min(media[3])]);
            list.pages.push(Page {
                id,
                resources: self.of(&all, "Resources").dict(),
                area: crop.filter(|r| r[2] - r[0] > 1. && r[3] - r[1] > 1.).unwrap_or(media),
                turn: (self.of(&all, "Rotate").int().unwrap_or(0) as i32).rem_euclid(360) / 90 * 90,
                dict,
            });
        }
    }
    /// A rectangle with its corners in order.
    pub fn rect(&self, o: &Obj) -> Option<[f32; 4]> {
        let n: Vec<f32> = self.get(o).array().iter().filter_map(|n| self.get(n).num()).map(|n| n.clamp(-1e6, 1e6)).collect();
        let &[a, b, c, d] = &n[..] else { return None };
        Some([a.min(c), b.min(d), a.max(c), b.max(d)])
    }

    // ----- Changes ------------------------------------------------------------------

    pub fn set(&mut self, n: u32, o: Obj) {
        self.changes.insert(n, o);
    }
    pub fn add(&mut self, o: Obj) -> Obj {
        // Above all that the file has, or says that it has.
        let said = self.file.trailer.get("Size").int().unwrap_or(0).clamp(0, HIGHEST as i64) as u32;
        let last = self.file.places.keys().max().copied().unwrap_or(0).max(self.changes.keys().last().copied().unwrap_or(0)).max(said.saturating_sub(1));
        self.changes.insert(last + 1, o);
        Obj::Ref(last + 1, 0)
    }
    /// Puts the pages in this order, by where they are now. The ones left out
    /// are taken from the document. Refused where that would lose others.
    pub fn arrange(&mut self, order: &[usize]) -> Result<()> {
        let (pages, whole) = self.page_list();
        if !whole {
            return Err("Some pages of this PDF can't be read, so its pages can't be moved or deleted: the others would be lost.".into());
        }
        let (root, mut catalog) = self.catalog();
        let Obj::Ref(top, gen) = *catalog.get("Pages") else { return Err("The pages of this PDF can't be moved.".into()) };
        let mut kids = vec![];
        for p in order.iter().filter_map(|i| pages.get(*i)) {
            // It no longer gets these from what it was in.
            let mut dict = p.dict.clone();
            let mut at = self.of(&dict, "Parent").dict();
            for _ in 0..60 {
                for key in INHERITED {
                    if !dict.has(key) && at.has(key) {
                        dict.set(key, at.get(key).clone());
                    }
                }
                if !at.has("Parent") {
                    break;
                }
                at = self.of(&at, "Parent").dict();
            }
            dict.set("Parent", Obj::Ref(top, gen));
            if dict != p.dict {
                self.set(p.id, dict.into());
            }
            kids.push(Obj::Ref(p.id, self.generation(p.id)));
        }
        let node = self.object(top).dict().with("Count", (kids.len() as i32).into()).with("Kids", Obj::list(kids));
        self.set(top, node.into());
        // Page labels count the pages that were.
        if catalog.has("PageLabels") {
            catalog.set("PageLabels", Obj::Null);
            self.set(root, catalog.into());
        }
        Ok(())
    }
    fn generation(&self, n: u32) -> u16 {
        // Only references have it, and they are read as they are.
        match self.file.places.get(&n) {
            Some(Place::At(at)) => {
                let mut l = Lexer::file(&self.file.data, *at);
                l.refs = false;
                l.obj();
                l.obj().int().unwrap_or(0) as u16
            }
            _ => 0,
        }
    }

    // ----- Writing ------------------------------------------------------------------

    /// The file with its changes added at the end. One that was damaged is
    /// written anew if it can't be read again that way.
    pub fn saved(&self) -> Result<Vec<u8>> {
        if self.is_relocked() {
            // What is in the file is encrypted as that was, or not.
            return self.rewritten();
        }
        if self.changes.is_empty() {
            return Ok(self.file.data.to_vec());
        }
        let data = self.appended()?;
        if self.is_in(&data) { Ok(data) } else { self.rewritten() }
    }
    /// What is saved: without anything that was deleted or replaced. Only a
    /// signed file goes on as it was, with the changes after it, so that what
    /// was signed can still be seen. Also whether that went as it should: a
    /// file that can't be written anew has what was deleted in it still.
    pub fn kept(&self) -> Result<(Vec<u8>, bool)> {
        if self.is_relocked() {
            // There is no other way, and it must not be written as it was.
            return self.anew(false);
        }
        if self.changes.is_empty() || self.signed() {
            return Ok((self.saved()?, true));
        }
        #[cfg(test)]
        if NO_REWRITE.get() {
            return Ok((self.saved()?, false));
        }
        self.anew(false).or_else(|_| Ok((self.saved()?, false)))
    }
    /// Whether all the pages are there when a file is read again. Nothing is
    /// saved without that.
    fn is_in(&self, data: &[u8]) -> bool {
        let key = self.key().cloned();
        Self::open_with(data.to_vec(), |doc| {
            if let Some(file) = Arc::get_mut(&mut doc.file) {
                file.key = key.clone();
            }
            Ok(())
        })
        .is_ok_and(|doc| {
            let ((a, whole), (b, whole_too)) = (self.page_list(), doc.page_list());
            // With what they show, as far as that is packed up right.
            let same = |a: &Page, b: &Page| a.id == b.id && a.area == b.area && a.turn == b.turn && self.of(&a.dict, "Contents").is_null() == doc.of(&b.dict, "Contents").is_null();
            whole == whole_too && a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| same(a, b))
        })
    }
    fn appended(&self) -> Result<Vec<u8>> {
        let mut out = self.file.data.to_vec();
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        let mut places: BTreeMap<u32, (u8, usize, u16)> = BTreeMap::new();
        if self.file.start.is_none() {
            // The file's own list is of no use, so this one has all of it.
            for (n, place) in &self.file.places {
                match place {
                    Place::At(at) => places.insert(*n, (1, *at, self.generation(*n))),
                    Place::In(pack) => {
                        let at = if let Some(Place::At(at)) = self.file.places.get(pack) { *at } else { 0 };
                        let index = self.file.packs.lock().unwrap_or_else(|e| e.into_inner()).get(&at).and_then(|p| p.1.iter().position(|i| i.0 == *n));
                        places.insert(*n, (2, *pack as usize, index.unwrap_or(0) as u16))
                    }
                    Place::Gone => None,
                };
            }
        }
        for (n, o) in &self.changes {
            let gen = self.generation(*n);
            places.insert(*n, (1, out.len(), gen));
            self.write_object(&mut out, *n, gen, o);
        }
        self.write_list(&mut out, places, self.file.start, self.file.trailer.get("Encrypt"));
        check_size(out)
    }
    /// The document written anew, with only what is still part of it: what
    /// was deleted or replaced isn't in the file any more.
    pub fn rewritten(&self) -> Result<Vec<u8>> {
        self.anew(false).map(|a| a.0)
    }
    /// What is saved as another file: also without what was deleted before the
    /// file was opened, when it was only added to or another program left it.
    /// All that no page shows goes, and the version that was signed. Also
    /// whether that went as it should.
    pub fn copied(&self) -> Result<(Vec<u8>, bool)> {
        #[cfg(test)]
        if NO_REWRITE.get() {
            return Ok((self.saved()?, false));
        }
        match self.anew(true) {
            Err(_) if !self.is_relocked() => Ok((self.saved()?, false)),
            done => done,
        }
    }
    /// The same for a test, only if it did.
    #[cfg(test)]
    pub fn clean(&self) -> Result<Vec<u8>> {
        match self.copied()? {
            (data, true) => Ok(data),
            _ => Err("It can't be told whether what was deleted is gone.".into()),
        }
    }
    fn anew(&self, all: bool) -> Result<(Vec<u8>, bool)> {
        let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut places = BTreeMap::new();
        let list = self.page_list();
        let gone = Gone::new(self, &list, all);
        // Small things go together, where the file has them so.
        let mut small: Vec<(u32, Obj)> = vec![];
        let t = &self.file.trailer;
        let mut lock = if self.is_relocked() { Obj::Null } else { t.get("Encrypt").clone() };
        let mut next: Vec<Obj> = vec![t.get("Root").clone(), t.get("Info").clone(), lock.clone()];
        while let Some(o) = next.pop() {
            match o {
                Obj::Ref(n, gen) if !places.contains_key(&n) => {
                    let o = gone.left(self, n);
                    places.insert(n, (1, out.len(), gen));
                    if let Obj::Ref(e, _) = lock {
                        if e == n {
                            // It says how to decrypt, so it isn't encrypted.
                            out.extend_from_slice(format!("{n} {gen} obj\n").as_bytes());
                            write(&mut out, &o, &mut |b| b.to_vec());
                            out.extend_from_slice(b"\nendobj\n");
                            continue;
                        }
                    }
                    if self.file.packed && gen == 0 && !matches!(o, Obj::Stream(_)) {
                        small.push((n, o.clone()));
                    } else {
                        self.write_object(&mut out, n, gen, &o);
                    }
                    next.push(o);
                    if out.len() > LIMIT {
                        break;
                    }
                }
                Obj::Array(a) => next.extend(a.iter().cloned()),
                Obj::Dict(d) => next.extend(d.iter().map(|v| v.1.clone())),
                Obj::Stream(s) => next.extend(s.dict.iter().filter(|v| v.0 != "Length").map(|v| v.1.clone())),
                _ => {}
            }
        }
        let mut pack = places.keys().last().map_or(0, |n| n + 1);
        for part in small.chunks(200) {
            let (mut list, mut body) = (String::new(), vec![]);
            for (i, (n, o)) in part.iter().enumerate() {
                list += &format!("{n} {} ", body.len());
                write(&mut body, o, &mut |b| b.to_vec());
                body.push(b'\n');
                places.insert(*n, (2, pack as usize, i as u16));
            }
            let d = Dict::new([("Type", Obj::name("ObjStm")), ("N", (part.len() as i32).into()), ("First", (list.len() as i32).into())]);
            places.insert(pack, (1, out.len(), 0));
            self.write_object(&mut out, pack, 0, &Obj::stream(d, &[list.as_bytes(), &body].concat())?);
            pack += 1;
        }
        if let Lock::On(how) = &self.lock {
            places.insert(pack, (1, out.len(), 0));
            out.extend_from_slice(format!("{pack} 0 obj\n").as_bytes());
            write(&mut out, &how.0.clone().into(), &mut |b| b.to_vec());
            out.extend_from_slice(b"\nendobj\n");
            lock = Obj::Ref(pack, 0);
        }
        self.write_list(&mut out, places, None, &lock);
        if out.len() <= LIMIT && !self.is_in(&out) {
            return Err("This PDF is too damaged to be saved with changes. Nothing was written.".into());
        }
        Ok((check_size(out)?, !gone.spare.unsure.get()))
    }
    fn write_object(&self, out: &mut Vec<u8>, n: u32, gen: u16, o: &Obj) {
        out.extend_from_slice(format!("{n} {gen} obj\n").as_bytes());
        let (key, same) = (self.key(), !self.is_relocked());
        let mut lock = |b: &[u8]| key.map_or_else(|| b.to_vec(), |k| k.encrypt((n, gen), b, true));
        if let Obj::Stream(s) = o {
            let data = match (&s.data, key) {
                // Encrypted for this very object already.
                (Data::File { at, len, id }, Some(_)) if same && *id == (n, gen) => self.file.data[*at..at + len].to_vec(),
                (_, Some(k)) if !(same && self.is_plain(s, k)) => k.encrypt((n, gen), &self.raw(s), false),
                _ => self.raw(s),
            };
            let dict = if same { s.dict.clone() } else { self.without_crypt(&s.dict) };
            write(out, &Obj::Dict(dict.with("Length", (data.len() as i32).into())), &mut lock);
            out.extend_from_slice(b"\nstream\n");
            out.extend(data);
            out.extend_from_slice(b"\nendstream");
        } else {
            write(out, o, &mut lock);
        }
        out.extend_from_slice(b"\nendobj\n");
    }
    fn write_list(&self, out: &mut Vec<u8>, mut places: BTreeMap<u32, (u8, usize, u16)>, before: Option<usize>, lock: &Obj) {
        let start = out.len();
        let t = &self.file.trailer;
        let old = before.and(self.file.places.keys().max().copied());
        let last = places.keys().last().copied().max(old).unwrap_or(0);
        // As a stream where the file has those, or needs it for packed objects.
        let packed = self.file.packed && before.is_some() || places.values().any(|p| p.0 == 2);
        let size = last + 1 + packed as u32;
        let mut trailer = Dict::new([("Size", (size as i32).into())]);
        for key in ["Root", "Info", "ID"] {
            trailer.set(key, t.get(key).clone());
        }
        if self.is_locked() {
            trailer.set("Encrypt", lock.clone());
            // One that is encrypted has to have a number.
            if let (true, Ok(new)) = (self.of(t, "ID").array().is_empty(), crate::crypt::random::<16>()) {
                trailer.set("ID", Obj::list([0, 1].map(|_| Obj::Str(new[..].into()))));
            }
        }
        if let (Obj::Array(id), Ok(new)) = (self.of(t, "ID"), crate::crypt::random::<16>()) {
            // The first part stays, the second is of this version.
            trailer.set("ID", Obj::list([id.first().map(|i| self.get(i)).unwrap_or_default(), Obj::Str(new[..].into())]));
        }
        if let Some(at) = before {
            trailer.set("Prev", (at as i32).into());
        } else {
            places.insert(0, (0, 0, 65535));
        }
        if packed {
            places.insert(last + 1, (1, start, 0));
        }
        // Runs of numbers without a gap.
        let mut runs: Vec<(u32, u32)> = vec![];
        for n in places.keys() {
            match runs.last_mut() {
                Some((from, count)) if *from + *count == *n => *count += 1,
                _ => runs.push((*n, 1)),
            }
        }
        if packed {
            let rows: Vec<u8> = places.values().flat_map(|(kind, at, gen)| [&[*kind][..], &(*at as u32).to_be_bytes(), &gen.to_be_bytes()].concat()).collect();
            trailer.set("Type", Obj::name("XRef"));
            trailer.set("W", Obj::list([1, 4, 2].map(Obj::from)));
            trailer.set("Index", Obj::list(runs.iter().flat_map(|r| [r.0 as i32, r.1 as i32]).map(Obj::from)));
            trailer.set("Length", (rows.len() as i32).into());
            out.extend_from_slice(format!("{} 0 obj\n", last + 1).as_bytes());
            write(out, &trailer.into(), &mut |b| b.to_vec());
            out.extend_from_slice(b"\nstream\n");
            out.extend(rows);
            out.extend_from_slice(b"\nendstream\nendobj\n");
        } else {
            out.extend_from_slice(b"xref\n");
            let mut all = places.values();
            for (from, count) in runs {
                out.extend_from_slice(format!("{from} {count}\n").as_bytes());
                for (kind, at, gen) in all.by_ref().take(count as usize) {
                    out.extend_from_slice(format!("{at:010} {gen:05} {} \n", if *kind == 0 { 'f' } else { 'n' }).as_bytes());
                }
            }
            out.extend_from_slice(b"trailer\n");
            write(out, &trailer.into(), &mut |b| b.to_vec());
        }
        out.extend_from_slice(format!("\nstartxref\n{start}\n%%EOF\n").as_bytes());
    }
    /// Whether its author allows something: 4 changes, 5 copying its text,
    /// 6 notes, 9 filling in forms, 11 moving and turning pages.
    pub fn allows(&self, what: u32) -> bool {
        if self.is_owned() {
            return true;
        }
        self.file.key.as_ref().and_then(|k| k.rights).is_none_or(|r| r >> (what - 1) & 1 != 0)
    }
    /// Whether someone signed the document: any change is seen then.
    pub fn signed(&self) -> bool {
        // As the file has it: a change doesn't take that back.
        let doc = Self { changes: BTreeMap::new(), ..self.clone() };
        let catalog = doc.catalog().1;
        let form = doc.of(&catalog, "AcroForm").dict();
        if doc.of(&form, "SigFlags").int().unwrap_or(0) & 1 != 0 || doc.of(&catalog, "Perms").dict().iter().next().is_some() {
            return true;
        }
        // Not every program sets that, so look for a field with a signature.
        let mut next: Vec<(Obj, bool)> = doc.of(&form, "Fields").array().iter().map(|o| (o.clone(), false)).collect();
        let mut seen = HashSet::new();
        while let Some((o, is)) = next.pop() {
            if let Obj::Ref(n, _) = o {
                if !seen.insert(n) {
                    continue;
                }
            }
            let d = doc.get(&o).dict();
            let is = if d.has("FT") { doc.of(&d, "FT").as_name() == "Sig" } else { is };
            if is && doc.of(&d, "V").dict().iter().next().is_some() {
                return true;
            }
            next.extend(doc.of(&d, "Kids").array().iter().map(|o| (o.clone(), is)));
        }
        false
    }
}
fn check_size(out: Vec<u8>) -> Result<Vec<u8>> {
    if out.len() > LIMIT { Err("The PDF is too large to save.".into()) } else { Ok(out) }
}
/// Writes an object. Strings go through `lock`.
pub fn write(out: &mut Vec<u8>, o: &Obj, lock: &mut dyn FnMut(&[u8]) -> Vec<u8>) {
    match o {
        Obj::Null => out.extend_from_slice(b"null"),
        Obj::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        // Never with an exponent, which PDF doesn't have.
        Obj::Num(n) => out.extend_from_slice(format!("{n}").as_bytes()),
        Obj::Str(s) => {
            out.push(b'<');
            lock(s).iter().for_each(|b| out.extend_from_slice(format!("{b:02X}").as_bytes()));
            out.push(b'>');
        }
        Obj::Name(n) => {
            out.push(b'/');
            for c in n.chars() {
                let b = c as u32 as u8;
                if (33..127).contains(&b) && !ends(b) && b != b'#' {
                    out.push(b);
                } else {
                    out.extend_from_slice(format!("#{b:02X}").as_bytes());
                }
            }
        }
        Obj::Array(a) => {
            out.push(b'[');
            for (i, o) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                write(out, o, lock);
            }
            out.push(b']');
        }
        Obj::Dict(d) => {
            out.extend_from_slice(b"<<");
            for (k, v) in d.iter() {
                write(out, &Obj::name(k), lock);
                out.push(b' ');
                write(out, v, lock);
            }
            out.extend_from_slice(b">>");
        }
        Obj::Stream(s) => write(out, &Obj::Dict(s.dict.clone()), lock),
        Obj::Ref(n, gen) => out.extend_from_slice(format!("{n} {gen} R").as_bytes()),
    }
}

#[cfg(test)]
thread_local! {
    /// As if files could only be added to, for a test.
    pub static NO_REWRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// What isn't part of a document any more, but that others may still point to:
/// bookmarks to a page that was deleted, notes about a note, or the fields of a
/// form that were on it.
struct Gone<'a> {
    objects: HashSet<u32>,
    pages: HashSet<u32>,
    /// What the pages were before.
    past: Past<'a>,
    /// What those pages had for drawing.
    spare: Spare,
}
/// Pages and notes that something still leads to, but that aren't in the
/// document: they were deleted without that being told to all the rest. Also
/// the names of the fonts that fields take.
fn strays(doc: &Doc, here: &HashSet<u32>, on: &HashSet<u32>) -> (HashSet<u32>, HashSet<u32>, HashSet<Arc<str>>) {
    let (mut pages, mut notes, mut fonts) = (HashSet::new(), HashSet::new(), HashSet::new());
    let mut seen = HashSet::new();
    let mut next = vec![doc.file.trailer.get("Root").clone()];
    while let Some(o) = next.pop() {
        let (n, o) = match o {
            Obj::Ref(n, _) if !seen.insert(n) => continue,
            Obj::Ref(n, _) => (n, doc.object(n)),
            o => (0, o),
        };
        let d = match o {
            Obj::Ref(..) => {
                next.push(o);
                continue;
            }
            Obj::Array(a) => {
                next.extend(a.iter().filter(|o| matches!(o, Obj::Ref(..) | Obj::Array(_) | Obj::Dict(_))).cloned());
                continue;
            }
            Obj::Dict(d) => d,
            Obj::Stream(s) => s.dict.clone(),
            _ => continue,
        };
        if n != 0 {
            let (kind, sub) = (doc.of(&d, "Type"), doc.of(&d, "Subtype"));
            // Not every page says that it is one.
            let page = kind.as_name() == "Page" || kind.is_null() && sub.is_null() && d.has("MediaBox") && d.has("Parent") && !d.has("Kids");
            if page && !here.contains(&n) {
                pages.insert(n);
                continue;
            }
            // The window of a note is only there with that.
            if matches!(kind.as_name(), "" | "Annot") && !matches!(sub.as_name(), "" | "Popup") && doc.of(&d, "Rect").array().len() == 4 && !on.contains(&n) {
                notes.insert(n);
                continue;
            }
        }
        if d.has("DA") {
            fonts.extend(super::spare::fonts(doc.of(&d, "DA").bytes()));
        }
        next.extend(d.iter().filter(|v| matches!(v.1, Obj::Ref(..) | Obj::Array(_) | Obj::Dict(_))).map(|v| v.1.clone()));
    }
    (pages, notes, fonts)
}
impl<'a> Gone<'a> {
    fn new(doc: &'a Doc, (now, whole): &'a (Vec<Page>, bool), all: bool) -> Self {
        let was = Doc::of_file(doc.file.clone());
        let old = was.pages();
        let on = |doc: &Doc, pages: &[Page]| -> HashSet<u32> {
            pages.iter().flat_map(|p| doc.of(&p.dict, "Annots").array().to_vec()).filter_map(|o| if let Obj::Ref(n, _) = o { Some(n) } else { None }).collect()
        };
        let here: HashSet<u32> = now.iter().map(|p| p.id).collect();
        let pages: HashSet<u32> = old.iter().map(|p| p.id).filter(|n| !here.contains(n)).collect();
        let mut objects: HashSet<u32> = on(&was, &old).difference(&on(doc, now)).copied().collect();
        objects.extend(&pages);
        let other = |p: &Page| doc.changes.contains_key(&p.id) && doc.object(p.id).dict().get("Contents") != p.dict.get("Contents");
        let without: Vec<&Page> = old.iter().filter(|p| pages.contains(&p.id) || other(p)).collect();
        let mut spare = Spare::new(&was, &without, doc, now);
        // A page can be the same without some of its notes, or with others.
        for (p, n) in old.iter().filter_map(|p| now.iter().find(|n| n.id == p.id).map(|n| (p, n))) {
            spare.add_looks(&was, p, doc, n, now);
        }
        let past = Past::new(doc, now, all);
        let mut pages = pages;
        if all {
            // Without all the pages, it can't be told what isn't on any.
            spare.unsure.set(!whole || past.is_cut());
            let (more, notes, fonts) = if *whole { strays(doc, &here, &on(doc, now)) } else { Default::default() };
            objects.extend(more.iter().chain(&notes));
            pages.extend(more);
            spare.add_unused(doc, now, &fonts);
        }
        Self { objects, pages, past, spare }
    }
    fn has(&self, doc: &Doc, n: u32, depth: usize) -> bool {
        if self.objects.contains(&n) {
            return true;
        }
        if self.objects.is_empty() || depth > 20 {
            return false;
        }
        let Obj::Dict(d) = doc.object(n) else { return false };
        // A field whose places are all gone.
        if d.has("T") && d.has("Kids") {
            let kids = doc.of(&d, "Kids");
            return !kids.array().is_empty() && kids.array().iter().all(|k| matches!(k, Obj::Ref(k, _) if *k != n && self.has(doc, *k, depth + 1)));
        }
        // A part of what a reader for the blind says, about a deleted page.
        d.has("S") && matches!(d.get("Pg"), Obj::Ref(p, _) if self.pages.contains(p))
    }
    /// Whether a part of what a reader for the blind says is about something
    /// that was removed, or that was different in one of these versions: what
    /// it reads as can still have that. Also if it doesn't tell.
    fn is_about(&self, doc: &Doc, part: &Dict, when: &[(i32, i32)]) -> bool {
        let page = |d: &Dict| if let Obj::Ref(p, _) = d.get("Pg") { Some(*p) } else { None };
        // It has the page of what it is in, if it has none of its own.
        let (mut above, mut at) = (None, part.clone());
        for _ in 0..60 {
            above = page(&at);
            if above.is_some() || !at.has("P") {
                break;
            }
            at = doc.of(&at, "P").dict();
        }
        if above.is_some_and(|p| self.pages.contains(&p)) {
            return true;
        }
        let (mut next, mut seen) = (vec![(part.get("K").clone(), above)], HashSet::new());
        let (mut shows, mut count) = (false, 0);
        while let Some((o, above)) = next.pop() {
            count += 1;
            if count > 50_000 {
                return true;
            }
            if let Obj::Ref(n, _) = o {
                if self.objects.contains(&n) {
                    return true;
                }
                if !seen.insert(n) {
                    continue;
                }
            }
            match doc.get(&o) {
                Obj::Array(a) => next.extend(a.iter().map(|o| (o.clone(), above))),
                Obj::Dict(d) => {
                    let above = page(&d).or(above);
                    if above.is_some_and(|p| self.pages.contains(&p)) || matches!(d.get("Obj"), Obj::Ref(n, _) if self.objects.contains(n) || self.past.thing_differs(*n, when)) {
                        return true;
                    }
                    if d.has("MCID") {
                        // One can be in a picture of its own, and not on the page.
                        let differs = match d.get("Stm") {
                            Obj::Ref(n, _) => self.past.thing_differs(*n, when),
                            _ => self.past.differs(above, doc.of(&d, "MCID").int(), when),
                        };
                        if differs {
                            return true;
                        }
                        shows = true;
                    } else if d.has("Obj") {
                        shows = true;
                    } else {
                        next.push((d.get("K").clone(), above));
                    }
                }
                Obj::Num(n) => {
                    if self.past.differs(above, Some(n as i64), when) {
                        return true;
                    }
                    shows = true;
                }
                _ => {}
            }
        }
        !shows && self.past.differs(above, None, when)
    }
    /// A part of what a reader for the blind says, without words that can be
    /// from before something was removed or changed. Each counts for itself, as
    /// some can be new.
    fn unsaid(&self, doc: &Doc, d: &mut Dict) {
        let was = d.clone();
        let is_old = |kind: usize, o: &Obj| {
            let when = self.past.when(kind, o, true);
            // One that never told what it is about isn't about the parts of a
            // page that have a number.
            let silent = self.past.when(kind, o, false);
            let page = || if let Obj::Ref(p, _) = was.get("Pg") { Some(*p) } else { None };
            (!when.is_empty() || !self.objects.is_empty()) && self.is_about(doc, &was, when)
                || !silent.is_empty() && if was.has("K") { self.is_about(doc, &was, silent) } else { self.past.differs(page(), Some(OUTSIDE), silent) }
        };
        let part = d.has("P") && matches!(doc.of(d, "Type").as_name(), "" | "StructElem");
        for (i, k) in SAID.iter().enumerate() {
            // Other things have a T too.
            if d.has(k) && (i < 3 || part) && is_old(i, d.get(k)) {
                d.set(k, Obj::Null);
            }
        }
        // What a table is about.
        let without = |o: &Obj| match doc.get(o) {
            Obj::Dict(a) if a.has("Summary") && is_old(SUMMARY, a.get("Summary")) => Some(a.with("Summary", Obj::Null).into()),
            _ => None,
        };
        match doc.of(d, "A") {
            Obj::Array(a) if part && a.iter().any(|o| without(o).is_some()) => d.set("A", Obj::list(a.iter().map(|o| without(o).unwrap_or_else(|| o.clone())).collect::<Vec<_>>())),
            o if part => if let Some(new) = without(&o) { d.set("A", new) },
            _ => {}
        }
    }
    /// An object without what is gone.
    fn left(&self, doc: &Doc, n: u32) -> Obj {
        let o = doc.object(n);
        let mut o = if self.objects.is_empty() && self.past.is_none() { o } else { self.clean(doc, &o, 0) };
        if let Obj::Dict(d) = &mut o {
            for (i, k) in FORMS.iter().enumerate() {
                if d.has(k) && self.past.has_old(n, i) {
                    d.set(k, Obj::Null);
                }
            }
        }
        self.spare.without(doc, n, &mut o);
        o
    }
    fn clean(&self, doc: &Doc, o: &Obj, depth: usize) -> Obj {
        let gone = |o: &Obj| matches!(o, Obj::Ref(n, _) if self.has(doc, *n, 0));
        if depth > 40 {
            return o.clone();
        }
        match o {
            _ if gone(o) => Obj::Null,
            Obj::Array(a) => {
                // Where something else is in the list too, the order counts.
                let mixed = a.iter().any(|o| !matches!(o, Obj::Ref(..) | Obj::Dict(_)));
                Obj::list(a.iter().filter(|o| mixed || !gone(o)).map(|o| self.clean(doc, o, depth + 1)).collect::<Vec<_>>())
            }
            Obj::Dict(d) if d.has("S") || d.iter().any(|v| matches!(v.1, Obj::Ref(..) | Obj::Array(_) | Obj::Dict(_))) => {
                let mut out = d.clone();
                // As it was: what is gone from it below counts as well.
                if d.has("S") && (d.has("A") || SAID.iter().any(|k| d.has(k))) {
                    self.unsaid(doc, &mut out);
                }
                let d = &out.clone();
                for (k, v) in d.iter().filter(|v| matches!(v.1, Obj::Ref(..) | Obj::Array(_) | Obj::Dict(_))) {
                    let new = self.clean(doc, v, depth + 1);
                    if new != *v {
                        out.set(k, new);
                    }
                }
                out.into()
            }
            o => o.clone(),
        }
    }
}
