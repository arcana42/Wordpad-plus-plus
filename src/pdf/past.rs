//! What a document was before: as the file was when it was opened, and in the
//! earlier versions that are in the file, which programs leave there when they
//! only add to it. Small pictures of pages and the text for screen readers can
//! still be from then, whatever was done to them in the meantime, so they are
//! compared by what they hold and not by where they are.
use super::{draw, object::{write, Data, Dict, Doc, History, Lexer, Obj, Page, Stream, Token}};
use md5::{Digest, Md5};
use std::{cell::{OnceCell, RefCell}, collections::{BTreeMap, HashMap, HashSet}, rc::Rc, sync::Arc};

/// What can say what a part of the document reads as, or is about.
pub const SAID: [&str; 6] = ["ActualText", "Alt", "E", "T", "Phoneme", "AF"];
/// The number for what a table is about, which is in a dictionary of its own.
pub const SUMMARY: usize = 6;
/// Stands for what a page shows outside of its marked parts.
pub const OUTSIDE: i64 = i64::MIN;
/// Other forms of what a page shows.
pub const FORMS: [&str; 2] = ["Thumb", "PieceInfo"];
/// From one version to another, both included.
type Range = (i32, i32);
fn meet(a: &[Range], b: Range) -> bool {
    a.iter().any(|a| a.0 <= b.1 && b.0 <= a.1)
}
/// How a page was for some versions.
struct Was {
    range: Range,
    /// It had other text or pictures, and the numbers of the marked parts
    /// where. None if that can't be told.
    other: bool,
    parts: Option<HashSet<i64>>,
    /// Whether it looked different, but with the same other forms as now.
    forms: [bool; 2],
}
pub struct Past<'a> {
    doc: &'a Doc,
    now: HashMap<u32, &'a Page>,
    history: Arc<History>,
    /// The newest version that isn't the one there is now.
    top: i32,
    tagged: bool,
    /// Sums of streams, by where they are.
    sums: RefCell<HashMap<usize, [u8; 16]>>,
    pages: RefCell<HashMap<u32, Rc<Vec<Was>>>>,
    things: RefCell<HashMap<u32, Rc<Vec<Range>>>>,
    any: OnceCell<Vec<Range>>,
    said: OnceCell<Said>,
}
/// The versions with some words, by their kind and whether the part that had
/// them said what it is about.
type Said = HashMap<(usize, bool, Vec<u8>), Vec<Range>>;
impl<'a> Past<'a> {
    /// With `all`, also what it was before it was opened.
    pub fn new(doc: &'a Doc, now: &'a [Page], all: bool) -> Self {
        let history = Arc::new(doc.history(all));
        let top = history.last - !doc.changed() as i32;
        Self {
            now: now.iter().map(|p| (p.id, p)).collect(), tagged: doc.catalog().1.has("StructTreeRoot"), doc, history, top,
            sums: RefCell::default(), pages: RefCell::default(), things: RefCell::default(), any: OnceCell::new(), said: OnceCell::new(),
        }
    }
    /// Whether it was never different.
    pub fn is_none(&self) -> bool {
        self.top < self.history.first
    }
    /// Whether there were versions that can't be found, which matters.
    pub fn is_cut(&self) -> bool {
        self.history.cut && (self.tagged || self.now.values().any(|p| FORMS.iter().any(|k| p.dict.has(k))))
    }
    /// Goes back through the versions, as far as what was looked at differs.
    fn back(&self, mut look: impl FnMut(&Doc, &dyn Fn() -> Range)) {
        let mut r = self.top;
        while r >= self.history.first {
            let view = self.doc.at(&self.history, r);
            let from = std::cell::Cell::new(r);
            look(&view, &|| {
                from.set(if r == self.history.last { r } else { view.looked_at().into_iter().map(|n| self.history.since(n, r)).max().unwrap_or(0).max(0) });
                (from.get(), r)
            });
            r = from.get() - 1;
        }
    }
    /// Whether all that this leads to is in the same place now.
    fn is_still(&self, view: &Doc, o: &Obj, seen: &mut HashSet<u32>, depth: usize) -> bool {
        if depth > 60 || seen.len() > 20_000 {
            return false;
        }
        let all = |d: &Dict, seen: &mut HashSet<u32>| d.iter().filter(|(k, _)| !AWAY.contains(k)).all(|(_, o)| self.is_still(view, o, seen, depth + 1));
        match o {
            Obj::Ref(n, _) => view.has_same(self.doc, *n) && (!seen.insert(*n) || self.is_still(view, &view.object(*n), seen, depth + 1)),
            Obj::Array(a) => a.iter().all(|o| self.is_still(view, o, seen, depth + 1)),
            Obj::Dict(d) => all(d, seen),
            Obj::Stream(s) => all(&s.dict, seen),
            _ => true,
        }
    }
    /// A sum of all that this leads to. None if that is too much.
    fn sum(&self, doc: &Doc, o: &Obj) -> Option<[u8; 16]> {
        let mut out = vec![];
        self.print(doc, o, &mut out, &mut HashMap::new(), 0)?;
        Some(Md5::digest(&out).into())
    }
    fn print(&self, doc: &Doc, o: &Obj, out: &mut Vec<u8>, seen: &mut HashMap<u32, usize>, depth: usize) -> Option<()> {
        if depth > 60 || seen.len() > 20_000 {
            return None;
        }
        match o {
            Obj::Ref(n, _) => {
                let next = seen.len();
                if let Some(i) = seen.get(n) {
                    out.extend(format!("={i} ").bytes());
                } else {
                    seen.insert(*n, next);
                    self.print(doc, &doc.object(*n), out, seen, depth + 1)?;
                }
            }
            Obj::Array(a) => {
                out.push(b'[');
                a.iter().try_for_each(|o| self.print(doc, o, out, seen, depth + 1))?;
                out.push(b']');
            }
            Obj::Dict(d) => self.print_all(doc, d, &[], out, seen, depth)?,
            Obj::Stream(s) => {
                let (sum, whole) = self.sum_of(doc, s);
                out.extend(sum);
                self.print_all(doc, &s.dict, if whole { &["Length", "Filter", "DecodeParms"] } else { &["Length"] }, out, seen, depth)?;
            }
            o => {
                write(out, o, &mut |b| b.to_vec());
                out.push(b' ');
            }
        }
        Some(())
    }
    fn print_all(&self, doc: &Doc, d: &Dict, without: &[&str], out: &mut Vec<u8>, seen: &mut HashMap<u32, usize>, depth: usize) -> Option<()> {
        let mut all: Vec<_> = d.iter().filter(|(k, v)| !AWAY.contains(k) && !without.contains(k) && !v.is_null()).collect();
        all.sort_by_key(|v| v.0);
        out.extend(b"<<");
        for (k, v) in all {
            out.extend(format!("/{k} ").bytes());
            self.print(doc, v, out, seen, depth + 1)?;
        }
        out.extend(b">>");
        Some(())
    }
    /// Of what a stream holds, and whether that could be unpacked.
    fn sum_of(&self, doc: &Doc, s: &Stream) -> ([u8; 16], bool) {
        let at = if let Data::File { at, .. } = s.data { Some(at) } else { None };
        let make = || {
            let data = doc.whole(s);
            let mut sum: [u8; 16] = Md5::digest(data.as_ref().unwrap_or(&doc.raw(s))).into();
            sum[0] = sum[0] & !1 | data.is_some() as u8;
            sum
        };
        let sum = match at {
            Some(at) => {
                let known = self.sums.borrow().get(&at).copied();
                known.unwrap_or_else(|| *self.sums.borrow_mut().entry(at).or_insert_with(make))
            }
            None => make(),
        };
        (sum, sum[0] & 1 == 1)
    }

    // ----- Pages ------------------------------------------------------------------

    /// How a page looks, without what only says something about it.
    fn look(&self, doc: &Doc, p: &Page) -> Option<[u8; 16]> {
        let list = p.dict.only(|k, _| !matches!(k, "Type" | "Contents" | "Resources" | "Thumb" | "PieceInfo" | "StructParents" | "Metadata" | "LastModified" | "B" | "Tabs" | "AA" | "ID"));
        let mut out = vec![];
        let mut seen = HashMap::new();
        self.print(doc, &list.into(), &mut out, &mut seen, 0)?;
        self.print(doc, &p.resources.clone().into(), &mut out, &mut seen, 0)?;
        match draw::whole_content(doc, p) {
            Some(data) => out.extend(data.trim_ascii()),
            None => self.print(doc, p.dict.get("Contents"), &mut out, &mut seen, 0)?,
        }
        Some(Md5::digest(&out).into())
    }
    fn page(&self, id: u32) -> Rc<Vec<Was>> {
        if let Some(known) = self.pages.borrow().get(&id) {
            return known.clone();
        }
        let mut out = vec![];
        if let Some(&now) = self.now.get(&id) {
            let has = FORMS.map(|k| now.dict.has(k));
            let (parts, look) = (OnceCell::new(), OnceCell::new());
            self.back(|view, range| {
                let p = page_at(view, id).filter(|p| contents(view, p).iter().all(|n| !view.object(*n).is_null()));
                let Some(p) = p else {
                    range();
                    return;
                };
                let (a, b) = (p.dict.get("Contents"), now.dict.get("Contents"));
                let text = a == b && self.is_still(view, a, &mut HashSet::new(), 0);
                let (c, d) = (p.resources.get("XObject"), now.resources.get("XObject"));
                let pictures = c == d && self.is_still(view, c, &mut HashSet::new(), 0);
                let mut was = Was { range: (0, 0), other: false, parts: Some(HashSet::new()), forms: [false; 2] };
                if self.tagged && !(text && pictures) {
                    was.parts = self.marked(view, &p).as_ref().zip(parts.get_or_init(|| self.marked(self.doc, now)).as_ref()).map(|(a, b)| a.keys().chain(b.keys()).filter(|n| a.get(n) != b.get(n)).copied().collect());
                    was.other = was.parts.as_ref().is_none_or(|p| !p.is_empty()) || !text && draw::whole_content(view, &p) != draw::whole_content(self.doc, now);
                }
                if has != [false; 2] {
                    let whole = |p: &Page| -> Obj { p.dict.only(|k, _| !FORMS.contains(&k)).into() };
                    let same = whole(&p) == whole(now) && p.resources == now.resources && self.is_still(view, &whole(&p), &mut HashSet::new(), 0) && self.is_still(view, &p.resources.clone().into(), &mut HashSet::new(), 0);
                    if !same && !self.look(view, &p).is_some_and(|l| Some(l) == *look.get_or_init(|| self.look(self.doc, now))) {
                        for (i, k) in FORMS.iter().enumerate().filter(|(i, _)| has[*i]) {
                            let (a, b) = (self.sum(view, p.dict.get(k)), self.sum(self.doc, now.dict.get(k)));
                            was.forms[i] = a.is_none() || b.is_none() || a == b;
                        }
                    }
                }
                was.range = range();
                if was.other || was.forms != [false; 2] {
                    out.push(was);
                }
            });
        }
        let out = Rc::new(out);
        self.pages.borrow_mut().insert(id, out.clone());
        out
    }
    /// Whether the other form of a page is of how it looked before.
    pub fn has_old(&self, page: u32, form: usize) -> bool {
        self.page(page).iter().any(|w| w.forms[form])
    }
    /// Whether a part of a page showed something else in one of these versions,
    /// or may have: without a page it can be about any of them.
    pub fn differs(&self, page: Option<u32>, part: Option<i64>, when: &[Range]) -> bool {
        let Some(page) = page else {
            let any = self.any.get_or_init(|| self.now.keys().flat_map(|p| self.page(*p).iter().filter(|w| w.other).map(|w| w.range).collect::<Vec<_>>()).collect());
            return any.iter().any(|r| meet(when, *r));
        };
        !when.is_empty() && self.page(page).iter().any(|w| w.other && meet(when, w.range) && match (&w.parts, part) {
            (Some(all), Some(n)) => all.contains(&n),
            _ => true,
        })
    }
    /// The same for a note, by what it says, or a picture.
    pub fn thing_differs(&self, n: u32, when: &[Range]) -> bool {
        if when.is_empty() {
            return false;
        }
        let known = self.things.borrow().get(&n).cloned();
        let all = known.unwrap_or_else(|| {
            let mut out = vec![];
            let what = |doc: &Doc| match doc.object(n) {
                Obj::Dict(d) if d.has("Rect") => self.sum(doc, &d.only(|k, _| matches!(k, "Contents" | "RC")).into()),
                o => self.sum(doc, &o),
            };
            let now = OnceCell::new();
            self.back(|view, range| {
                let there = !view.object(n).is_null();
                let same = !there || self.is_still(view, &Obj::Ref(n, 0), &mut HashSet::new(), 0) || what(view).is_some_and(|w| Some(w) == *now.get_or_init(|| what(self.doc)));
                let range = range();
                if !same {
                    out.push(range);
                }
            });
            let out = Rc::new(out);
            self.things.borrow_mut().insert(n, out.clone());
            out
        });
        all.iter().any(|r| meet(when, *r))
    }
    /// What the marked parts of a page hold, by their numbers, and the rest.
    fn marked(&self, doc: &Doc, page: &Page) -> Option<HashMap<i64, Vec<u8>>> {
        let data = draw::whole_content(doc, page)?;
        let named = doc.of(&page.resources, "Properties").dict();
        let pictures = doc.of(&page.resources, "XObject").dict();
        let mut l = Lexer::content(&data);
        let (mut open, mut args, mut out): (Vec<(Option<i64>, usize)>, Vec<Obj>, HashMap<i64, Vec<u8>>) = (vec![], vec![], HashMap::new());
        let (mut rest, mut last) = (vec![], 0);
        loop {
            let before = l.at;
            let end = match l.next() {
                Some(Token::Obj(o)) => {
                    args.push(o);
                    continue;
                }
                Some(Token::Word(op)) => {
                    match op.as_str() {
                        "BI" => drop(draw::inline(&mut l)),
                        "BDC" | "BMC" => {
                            let about = match args.last() {
                                Some(Obj::Dict(d)) => d.clone(),
                                Some(Obj::Name(n)) if op == "BDC" => doc.of(&named, n).dict(),
                                _ => Dict::default(),
                            };
                            open.push((doc.of(&about, "MCID").int(), l.at));
                        }
                        // A picture can be another one with the same name.
                        "Do" => if let Some(Obj::Name(name)) = args.last() {
                            let sum = self.sum(doc, pictures.get(name))?;
                            if open.iter().all(|o| o.0.is_none()) {
                                rest.extend(sum);
                            }
                            open.iter().filter_map(|o| o.0).for_each(|n| out.entry(n).or_default().extend(sum));
                        },
                        _ => {}
                    }
                    args.clear();
                    op == "EMC"
                }
                None if open.is_empty() => {
                    rest.extend_from_slice(&data[last..]);
                    out.insert(OUTSIDE, rest);
                    return Some(out);
                }
                None => true,
            };
            if let Some((Some(n), from)) = open.pop_if(|_| end) {
                out.entry(n).or_default().extend_from_slice(&data[from..before]);
                if open.iter().all(|o| o.0.is_none()) {
                    rest.extend_from_slice(&data[last..from]);
                    last = before;
                }
            }
        }
    }

    // ----- Words ------------------------------------------------------------------

    /// What a value stands for when words are compared.
    fn word(&self, doc: &Doc, kind: usize, o: &Obj) -> Option<Vec<u8>> {
        if kind == 5 {
            return self.sum(doc, o).map(|s| s.to_vec());
        }
        if let Obj::Str(s) = doc.get(o) { Some(s.to_vec()) } else { None }
    }
    /// The versions that had these words anywhere, in a part that said what it
    /// is about (`tells`) or in one that didn't.
    pub fn when(&self, kind: usize, o: &Obj, tells: bool) -> &[Range] {
        if !self.tagged || self.is_none() {
            return &[];
        }
        let said = self.said.get_or_init(|| self.all_said());
        self.word(self.doc, kind, o).and_then(|w| said.get(&(kind, tells, w))).map_or(&[], Vec::as_slice)
    }
    fn all_said(&self) -> Said {
        let mut out = Said::new();
        let mut by: BTreeMap<i32, Vec<(u32, i32)>> = BTreeMap::new();
        let within = |(a, b): Range| (a.max(self.history.first), b.min(self.top));
        for n in self.history.objects() {
            for (from, to) in self.history.ranges(n).map(within).filter(|r| r.0 <= r.1) {
                by.entry(from).or_default().push((n, to));
            }
        }
        for (from, all) in by {
            let view = self.doc.at(&self.history, from);
            for (n, to) in all {
                let mut next = vec![view.object(n)];
                while let Some(o) = next.pop() {
                    let d = match o {
                        Obj::Array(a) => {
                            next.extend(a.iter().filter(|o| matches!(o, Obj::Array(_) | Obj::Dict(_))).cloned());
                            continue;
                        }
                        Obj::Dict(d) => d,
                        Obj::Stream(s) => s.dict.clone(),
                        _ => continue,
                    };
                    next.extend(d.iter().filter(|v| matches!(v.1, Obj::Array(_) | Obj::Dict(_))).map(|v| v.1.clone()));
                    for (kind, key) in SAID.iter().chain(&["Summary"]).enumerate().filter(|k| d.has(k.1)) {
                        let o = d.get(key);
                        // Words that are an object of their own can change alone.
                        let parts: Vec<Range> = match o {
                            Obj::Ref(m, _) => self.history.ranges(*m).map(|(a, b)| (a.max(from), b.min(to))).filter(|r| r.0 <= r.1).collect(),
                            _ => vec![(from, to)],
                        };
                        for r in parts {
                            let word = if r.0 == from { self.word(&view, kind, o) } else { self.word(&self.doc.at(&self.history, r.0), kind, o) };
                            if let Some(w) = word {
                                // What a table is about is in a dictionary of its own.
                                out.entry((kind, kind == SUMMARY || d.has("K"), w)).or_default().push(r);
                            }
                        }
                    }
                }
            }
        }
        out
    }
}
/// What only leads elsewhere, or says when something was made.
const AWAY: [&str; 8] = ["Parent", "P", "Popup", "IRT", "StructParent", "StructParents", "M", "NM"];
/// The objects with what a page shows.
fn contents(doc: &Doc, page: &Page) -> Vec<u32> {
    let id = |o: &Obj| if let Obj::Ref(n, _) = o { Some(*n) } else { None };
    let all = page.dict.get("Contents");
    match doc.get(all) {
        Obj::Array(a) => id(all).into_iter().chain(a.iter().filter_map(id)).collect(),
        _ => id(all).into_iter().collect(),
    }
}
/// A page by its number, as far as what it shows needs.
fn page_at(doc: &Doc, id: u32) -> Option<Page> {
    let Obj::Dict(dict) = doc.object(id) else { return None };
    if !matches!(doc.of(&dict, "Type").as_name(), "" | "Page") || dict.has("Kids") {
        return None;
    }
    let mut at = dict.clone();
    for _ in 0..60 {
        if at.has("Resources") || !at.has("Parent") {
            break;
        }
        at = doc.of(&at, "Parent").dict();
    }
    Some(Page { id, resources: doc.of(&at, "Resources").dict(), dict, area: [0.; 4], turn: 0 })
}
