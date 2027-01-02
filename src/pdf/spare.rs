//! What pages that were deleted or changed had for drawing, and the others
//! don't use. Pages often share one list of fonts, pictures and drawings, so
//! what only one of them showed stays in the file as long as that list has it.
use super::{draw, object::{write, Dict, Doc, Lexer, Obj, Page, Stream, Token}};
use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}, rc::Rc, sync::Arc};

/// The lists that the operations of a page take things from by name.
const KINDS: [&str; 7] = ["Font", "XObject", "ExtGState", "ColorSpace", "Pattern", "Shading", "Properties"];
const FONT: usize = 0;
const XOBJECT: usize = 1;
const STATE: usize = 2;
const SPACE: usize = 3;
const PATTERN: usize = 4;
const SHADING: usize = 5;
const ABOUT: usize = 6;
/// Names with the list that each is in. None if what has them can't be read.
type Names = Option<Vec<(usize, Arc<str>)>>;

/// The names that operations use.
fn names(data: &[u8]) -> Names {
    let mut l = Lexer::content(data);
    let (mut args, mut out): (Vec<Arc<str>>, HashSet<(usize, Arc<str>)>) = (vec![], HashSet::new());
    // Whether what comes before the operation is a name.
    let mut named = false;
    while let Some(t) = l.next() {
        let op = match t {
            Token::Obj(Obj::Name(n)) => {
                args.push(n);
                named = true;
                continue;
            }
            Token::Obj(_) => {
                named = false;
                continue;
            }
            Token::Word(op) => op,
        };
        let kind = match op.as_str() {
            "Tf" => FONT,
            "Do" => XOBJECT,
            "gs" => STATE,
            "cs" | "CS" => SPACE,
            "sc" | "scn" | "SC" | "SCN" => PATTERN,
            "sh" => SHADING,
            "BDC" | "DP" => ABOUT,
            "BI" => {
                let pic = draw::inline(&mut l)?;
                let space = if pic.dict.has("CS") { "CS" } else { "ColorSpace" };
                out.extend(names_in(pic.dict.get(space)).into_iter().map(|n| (SPACE, n)));
                args.clear();
                continue;
            }
            _ => {
                args.clear();
                continue;
            }
        };
        // What is said about a part of the page has its kind first, and can be
        // there itself: then that kind is no name of something in a list.
        let from = if kind != ABOUT { 0 } else if named && args.len() > 1 { args.len() - 1 } else { args.len() };
        out.extend(args.drain(..).skip(from).map(|n| (kind, n)));
    }
    Some(out.into_iter().collect())
}
/// The fonts in how a field's text is written.
pub fn fonts(how: &[u8]) -> impl Iterator<Item = Arc<str>> {
    names(how).unwrap_or_default().into_iter().filter(|n| n.0 == FONT).map(|n| n.1)
}
/// The names in the description of colors.
fn names_in(o: &Obj) -> Vec<Arc<str>> {
    match o {
        Obj::Name(n) => vec![n.clone()],
        Obj::Array(a) => a.iter().filter_map(|o| if let Obj::Name(n) = o { Some(n.clone()) } else { None }).collect(),
        _ => vec![],
    }
}
fn id(o: &Obj) -> u32 {
    if let Obj::Ref(n, _) = o { *n } else { 0 }
}
/// What shows a note: its appearances, each of which can have several.
fn looks(doc: &Doc, page: &Page) -> Vec<Obj> {
    let mut out = vec![];
    for note in doc.of(&page.dict, "Annots").array() {
        let all = doc.of(&doc.get(note).dict(), "AP").dict();
        for (_, look) in all.iter() {
            match doc.get(look) {
                Obj::Dict(d) => out.extend(d.iter().map(|l| l.1.clone())),
                _ => out.push(look.clone()),
            }
        }
    }
    out
}

/// What was on pages that aren't there any more, or show something else.
#[derive(Default)]
pub struct Spare {
    objects: HashSet<u32>,
    /// Those that aren't objects of their own, as they are written.
    others: HashSet<Vec<u8>>,
    /// The pages that are left, and what they are in.
    pages: HashMap<u32, Page>,
    above: HashSet<u32>,
    read: RefCell<HashMap<u32, Rc<Names>>>,
    /// Something had to stay because it can't be told whether it is used.
    pub unsure: Cell<bool>,
}
impl Spare {
    pub fn new(was: &Doc, gone: &[&Page], doc: &Doc, now: &[Page]) -> Self {
        let mut all = Self::default();
        let mut seen = HashSet::new();
        for p in gone {
            all.add_all(was, &p.resources, &mut seen, 0);
            looks(was, p).iter().for_each(|l| all.add_from(was, l, &mut seen, 0));
        }
        all.add_pages(doc, now);
        all
    }
    fn add_pages(&mut self, doc: &Doc, now: &[Page]) {
        if self.objects.is_empty() && self.others.is_empty() || !self.pages.is_empty() {
            return;
        }
        for p in now {
            let mut at = p.dict.clone();
            for _ in 0..60 {
                let Obj::Ref(n, _) = *at.get("Parent") else { break };
                if !self.above.insert(n) {
                    break;
                }
                at = doc.object(n).dict();
            }
            self.pages.insert(p.id, p.clone());
        }
    }
    /// Adds how notes looked that are gone from a page, or look different now.
    pub fn add_looks(&mut self, was: &Doc, old: &Page, doc: &Doc, same: &Page, now: &[Page]) {
        let here = looks(doc, same);
        let mut seen = HashSet::new();
        for look in looks(was, old).iter().filter(|l| !here.contains(l)) {
            self.objects.extend((id(look) != 0).then(|| id(look)));
            self.add_from(was, look, &mut seen, 0);
            // One without a list of its own takes things from that of the page.
            if !matches!(was.get(look), Obj::Stream(s) if s.dict.has("Resources")) {
                self.add_all(was, &old.resources, &mut seen, 0);
            }
        }
        self.add_pages(doc, now);
    }
    /// Adds all that is in a list but that no page and no note shows, whenever
    /// that came to be. `fonts` are the names that fields use.
    pub fn add_unused(&mut self, doc: &Doc, now: &[Page], fonts: &HashSet<Arc<str>>) {
        let mut seen = HashSet::new();
        for p in now {
            self.add_all(doc, &p.resources, &mut seen, 0);
            looks(doc, p).iter().for_each(|l| self.add_from(doc, l, &mut seen, 0));
        }
        let list = doc.of(&doc.of(&doc.catalog().1, "AcroForm").dict(), "DR").dict();
        self.add_all(doc, &list.only(|key, _| key != "Encoding"), &mut seen, 0);
        let (mut shown, mut others) = (HashSet::new(), HashSet::new());
        for p in now {
            let mut use_ = Use::new(self, doc);
            use_.page(p);
            shown.extend(use_.shown);
            others.extend(use_.others);
        }
        let mut use_ = Use::new(self, doc);
        for (_, font) in doc.of(&list, "Font").dict().iter().filter(|f| fonts.contains(f.0)) {
            use_.one(FONT, font, &[(0, list.clone())], 0);
        }
        shown.extend(use_.shown);
        others.extend(use_.others);
        self.objects.retain(|n| !shown.contains(n));
        self.others.retain(|o| !others.contains(o));
        self.add_pages(doc, now);
    }
    fn add_all(&mut self, doc: &Doc, resources: &Dict, seen: &mut HashSet<u32>, depth: usize) {
        for (key, _) in resources.iter().filter(|r| r.0 != "ProcSet") {
            for (_, o) in doc.of(resources, key).dict().iter() {
                match o {
                    Obj::Ref(n, _) => drop(self.objects.insert(*n)),
                    o => drop(self.others.insert(written(o))),
                }
                self.add_from(doc, o, seen, depth);
            }
        }
    }
    /// What a drawing, a pattern or a drawn font has for itself.
    fn add_from(&mut self, doc: &Doc, o: &Obj, seen: &mut HashSet<u32>, depth: usize) {
        if depth > 40 || id(o) != 0 && !seen.insert(id(o)) {
            return;
        }
        let d = match doc.get(o) {
            Obj::Stream(s) => s.dict.clone(),
            Obj::Dict(d) => d,
            _ => return,
        };
        self.add_all(doc, &doc.of(&d, "Resources").dict(), seen, depth + 1);
        // A mask of a way of drawing is a drawing.
        let mask = doc.of(&d, "SMask").dict();
        if mask.has("G") {
            self.add_from(doc, mask.get("G"), seen, depth + 1);
        }
    }
    fn is(&self, o: &Obj) -> bool {
        if let Obj::Ref(n, _) = o { self.objects.contains(n) } else { self.others.contains(&written(o)) }
    }
    fn any_in(&self, doc: &Doc, resources: &Dict) -> bool {
        !(self.objects.is_empty() && self.others.is_empty()) && resources.iter().any(|(k, _)| doc.of(resources, k).dict().iter().any(|o| self.is(o.1)))
    }
    /// An object without what is spare in it. `o` is object `n`.
    pub fn without(&self, doc: &Doc, n: u32, o: &mut Obj) {
        if self.objects.is_empty() && self.others.is_empty() {
            return;
        }
        match o {
            Obj::Dict(d) => {
                if let Some(p) = self.pages.get(&n) {
                    if self.any_in(doc, &p.resources) {
                        let mut use_ = Use::new(self, doc);
                        use_.page(p);
                        d.set("Resources", use_.rest(&p.resources).into());
                    }
                } else if self.above.contains(&n) {
                    // The pages have their own now.
                    if self.any_in(doc, &doc.of(d, "Resources").dict()) {
                        d.set("Resources", Obj::Null);
                    }
                } else if d.get("Subtype").as_name() == "Type3" {
                    let own = doc.of(d, "Resources").dict();
                    if self.any_in(doc, &own) {
                        let mut use_ = Use::new(self, doc);
                        use_.letters(d, &[(n, own.clone())], 0);
                        d.set("Resources", use_.rest(&own).into());
                    }
                }
                // The form has a list of its own, which can be the same.
                let (root, catalog) = doc.catalog();
                if n == id(catalog.get("AcroForm")) {
                    self.form(doc, d);
                } else if n == root && matches!(d.get("AcroForm"), Obj::Dict(_)) {
                    let mut form = d.get("AcroForm").dict();
                    self.form(doc, &mut form);
                    d.set("AcroForm", form.into());
                }
            }
            Obj::Stream(s) if s.dict.has("Resources") && s.dict.get("Subtype").as_name() != "Image" => {
                let own = doc.of(&s.dict, "Resources").dict();
                if self.any_in(doc, &own) {
                    let mut use_ = Use::new(self, doc);
                    let names = self.names_of(doc, n, s);
                    use_.all(&names, &[(n, own.clone())], 0);
                    let rest = use_.rest(&own);
                    Arc::make_mut(s).dict.set("Resources", rest.into());
                }
            }
            _ => {}
        }
    }
    /// Fields only take fonts from it, by their names in the fields.
    fn form(&self, doc: &Doc, form: &mut Dict) {
        let mut list = doc.of(form, "DR").dict();
        if !self.any_in(doc, &list) {
            return;
        }
        for (key, _) in list.clone().iter().filter(|l| l.0 != "Encoding") {
            let all = doc.of(&list, key).dict();
            // A font that is drawn can show anything.
            let goes = |o: &Obj| self.is(o) && (key != KINDS[FONT] || doc.get(o).dict().get("Subtype").as_name() == "Type3");
            if all.iter().any(|o| goes(o.1)) {
                list.set(key, all.only(|_, o| !goes(o)).into());
            }
        }
        form.set("DR", list.into());
    }
    fn names_of(&self, doc: &Doc, n: u32, s: &Stream) -> Rc<Names> {
        let read = || Rc::new(doc.whole(s).and_then(|data| names(&data)));
        if n == 0 { read() } else { self.read.borrow_mut().entry(n).or_insert_with(read).clone() }
    }
}
fn written(o: &Obj) -> Vec<u8> {
    let mut out = vec![];
    write(&mut out, o, &mut |b| b.to_vec());
    out
}

/// Lists to take things from, the closest one first: a drawing without one of
/// its own uses that of what it is in, and some programs also look there for
/// what it lacks. Each with the object that has it.
type Lists = [(u32, Dict)];
/// Finds what is used of the last of these lists.
struct Use<'a> {
    spare: &'a Spare,
    doc: &'a Doc,
    used: HashSet<(usize, Arc<str>)>,
    seen: HashSet<(u32, Vec<u32>)>,
    steps: usize,
    sure: bool,
    /// All that was come across, as in `Spare`.
    shown: HashSet<u32>,
    others: HashSet<Vec<u8>>,
}
impl<'a> Use<'a> {
    fn new(spare: &'a Spare, doc: &'a Doc) -> Self {
        Self { spare, doc, used: HashSet::new(), seen: HashSet::new(), steps: 0, sure: true, shown: HashSet::new(), others: HashSet::new() }
    }
    fn page(&mut self, p: &Page) {
        let lists = [(p.id, p.resources.clone())];
        let names = draw::whole_content(self.doc, p).and_then(|data| names(&data));
        self.all(&names, &lists, 0);
        for look in looks(self.doc, p) {
            self.one(XOBJECT, &look, &lists, 0);
        }
    }
    fn all(&mut self, names: &Names, lists: &Lists, depth: usize) {
        let Some(names) = names.as_ref().filter(|_| depth <= 40) else {
            self.sure = false;
            return;
        };
        for (kind, name) in names {
            let found = lists.iter().position(|l| self.doc.of(&l.1, KINDS[*kind]).dict().has(name));
            let Some(i) = found else { continue };
            if i + 1 == lists.len() && !self.used.insert((*kind, name.clone())) && lists.len() == 1 {
                continue;
            }
            let o = self.doc.of(&lists[i].1, KINDS[*kind]).dict().get(name).clone();
            self.one(*kind, &o, lists, depth + 1);
        }
    }
    /// Goes on with what something uses itself.
    fn one(&mut self, kind: usize, o: &Obj, lists: &Lists, depth: usize) {
        match o {
            Obj::Ref(n, _) => drop(self.shown.insert(*n)),
            Obj::Null => {}
            o => drop(self.others.insert(written(o))),
        }
        self.steps += 1;
        if self.steps > 100_000 || depth > 40 {
            self.sure = false;
            return;
        }
        // One that is inside of itself is being looked at already.
        let n = id(o);
        if n != 0 && (lists.iter().any(|l| l.0 == n) || !self.seen.insert((n, lists.iter().map(|l| l.0).collect()))) {
            return;
        }
        let colors = |d: &Dict| Some(names_in(&self.doc.of(d, "ColorSpace")).into_iter().map(|n| (SPACE, n)).collect::<Vec<_>>());
        match (kind, self.doc.get(o)) {
            (SPACE, o) => self.all(&Some(names_in(&o).into_iter().map(|n| (SPACE, n)).collect()), lists, depth),
            (XOBJECT, Obj::Stream(s)) if s.dict.get("Subtype").as_name() == "Image" => self.all(&colors(&s.dict), lists, depth),
            (SHADING, Obj::Stream(s)) => self.all(&colors(&s.dict), lists, depth),
            (SHADING, Obj::Dict(d)) => self.all(&colors(&d), lists, depth),
            (XOBJECT | PATTERN, Obj::Stream(s)) => {
                let names = self.spare.names_of(self.doc, id(o), &s);
                let lists = self.with_own(&s.dict, id(o), lists);
                self.all(&names, &lists, depth);
            }
            (PATTERN, Obj::Dict(d)) => self.one(SHADING, d.get("Shading"), lists, depth + 1),
            (FONT, Obj::Dict(d)) if d.get("Subtype").as_name() == "Type3" => {
                let lists = self.with_own(&d, id(o), lists);
                self.letters(&d, &lists, depth);
            }
            (STATE, Obj::Dict(d)) => {
                if let Obj::Dict(mask) = self.doc.of(&d, "SMask") {
                    self.one(XOBJECT, mask.get("G"), lists, depth + 1);
                }
                if let Some(font) = self.doc.of(&d, "Font").array().first() {
                    self.one(FONT, font, lists, depth + 1);
                }
            }
            _ => {}
        }
    }
    fn letters(&mut self, font: &Dict, lists: &Lists, depth: usize) {
        for (_, o) in self.doc.of(font, "CharProcs").dict().iter() {
            if let Obj::Stream(s) = self.doc.get(o) {
                let names = self.spare.names_of(self.doc, id(o), &s);
                self.all(&names, lists, depth + 1);
            }
        }
    }
    fn with_own(&self, d: &Dict, n: u32, lists: &Lists) -> Vec<(u32, Dict)> {
        let own = self.doc.of(d, "Resources");
        let own = (!own.is_null()).then(|| (n, own.dict()));
        own.into_iter().chain(lists.iter().cloned()).collect()
    }
    /// This list without what is spare and not used.
    fn rest(&self, list: &Dict) -> Dict {
        let mut out = list.clone();
        for (key, _) in list.iter().filter(|l| l.0 != "ProcSet") {
            let kind = KINDS.iter().position(|k| *k == key);
            let all = self.doc.of(list, key).dict();
            let goes = |name: &str, o: &Obj| {
                let used = kind.is_some_and(|k| self.used.contains(&(k, name.into())) || k == SPACE && name.starts_with("Default"));
                !used && self.spare.is(o)
            };
            if all.iter().any(|(n, o)| goes(n, o)) {
                if self.sure {
                    out.set(key, all.only(|n, o| !goes(n, o)).into());
                } else {
                    self.spare.unsure.set(true);
                }
            }
        }
        out
    }
}
