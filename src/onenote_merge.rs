//! Changes to a OneNote section that keep everything else in it.
//!
//! A section is read whole: every list of file nodes ([MS-ONESTORE] 2.4)
//! with the data it points to, whether Wordpad++ knows what it is or not.
//! Changing a page writes a new revision of that page's object space, and
//! everything else is copied through as it was. What the page held before
//! stays in the section as an older version of the page, the way OneNote
//! keeps its page history.
use super::*;
use crate::crypt::{self, Lists};
use crate::onenote::Seen;
use std::collections::{HashMap, HashSet};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

/// The context that holds a page's list of versions names them with these.
const VERSION_PROXY: u32 = 0x0006003D;
const HAS_VERSIONS: u32 = 0x08003462;
const FILE_LIST: u16 = 0x090;
const FILE_ENTRY: u16 = 0x094;
const NOT_READ: &str = "This OneNote section is laid out in a way Wordpad++ can't change.";

/// The section's data, in the file read or new.
#[derive(Clone)]
enum Blob {
    At(Range<usize>),
    New(Rc<[u8]>),
}
#[derive(Clone)]
enum Target {
    None,
    /// A data reference, which can be nil.
    Data(Option<Blob>),
    List(Vec<Raw>),
}
/// A file node.
#[derive(Clone)]
struct Raw {
    id: u16,
    target: Target,
    body: Vec<u8>,
}
impl Raw {
    /// Whether an entry of the file list is for one of these.
    fn is_in(&self, files: &HashSet<Guid>) -> bool {
        <Guid>::try_from(self.body.as_slice()).is_ok_and(|g| files.contains(&g))
    }
}
/// The file a file data object's name stands for (see `stored`).
fn stored_as(name: &str) -> Option<Guid> {
    uuid::Uuid::parse_str(name.strip_prefix("<ifndf>")?).ok().map(|u| u.to_bytes_le())
}
/// An item of an object space's list of revisions: a node as read, or a new
/// revision, written out when the section is.
#[derive(Clone)]
enum Item {
    Node(Rc<Raw>),
    New(Rc<Revision>),
}
#[derive(Clone)]
struct PageSpace {
    gosid: ExGuid,
    items: Vec<Item>,
}

/// A section, to change and write again. Copies share what they hold.
#[derive(Clone)]
pub struct SectionFile {
    /// The file, without its protection.
    src: Rc<Vec<u8>>,
    /// The root list, with the object spaces and stored files taken out.
    root: Vec<Raw>,
    spaces: Vec<PageSpace>,
    files: Vec<Raw>,
    /// Current revisions read so far, by object space and context.
    seen: RefCell<HashMap<(ExGuid, ExGuid), Rc<State>>>,
}
/// A revision's objects, and which of them has each role.
type State = (Objects, HashMap<u32, ExGuid>);
/// Identifies a page in its section for as long as the section exists.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PageId(ExGuid);

/// An older version of a page.
#[derive(Clone, Debug, PartialEq)]
pub struct PageVersion {
    context: ExGuid,
    /// Milliseconds since 1970.
    pub time: u64,
    pub author: String,
}

type Objects = HashMap<ExGuid, Object>;

fn exguid(b: &[u8]) -> Option<ExGuid> {
    Some(ExGuid { guid: b.get(..16)?.try_into().ok()?, n: crypt::u32_at(b, 16)? })
}
/// A revision as listed: its ID, the one it builds on, its role, and its
/// context if it isn't the page itself.
struct Start {
    rid: ExGuid,
    base: ExGuid,
    role: u32,
    context: ExGuid,
}
fn start(n: &Raw) -> Option<Start> {
    if !matches!(n.id, 0x01e | 0x01f) {
        return None;
    }
    Some(Start {
        rid: exguid(&n.body)?,
        base: exguid(n.body.get(20..)?)?,
        role: crypt::u32_at(&n.body, 40)?,
        context: if n.id == 0x01f { exguid(n.body.get(46..)?)? } else { ExGuid::NIL },
    })
}

impl SectionFile {
    /// Reads a section. Fails for the few that aren't in OneNote's desktop
    /// file format, such as ones downloaded from OneDrive.
    pub fn read(data: Vec<u8>, password: Option<&Password>) -> Result<Self> {
        let src = crypt::note_unlock_in_place(data, password)?;
        let parts = || -> Option<_> {
            if src.get(..16)? != guid(SECTION_FILE) || src.get(48..64)? != guid(FILE_FORMAT) {
                return None;
            }
            let lists = Lists::new(&src)?;
            let mut root = tree(&lists, &src, lists.root()?, 0)?;
            let mut spaces = vec![];
            let mut files = vec![];
            let mut rest = vec![];
            for n in root.drain(..) {
                match (n.id, n.target) {
                    (0x008, Target::List(inner)) => {
                        // Of several lists of revisions the last one counts.
                        let revisions = inner.into_iter().rev().find_map(|n| match n.target {
                            Target::List(l) if n.id == 0x010 => Some(l),
                            _ => None,
                        })?;
                        // The key goes in again when the section is written.
                        let items = revisions.into_iter().filter(|n| n.id != 0x07c).map(|n| Item::Node(Rc::new(n))).collect();
                        spaces.push(PageSpace { gosid: exguid(&n.body)?, items });
                    }
                    (FILE_LIST, Target::List(l)) => files.extend(l),
                    (id, target) => rest.push(Raw { id, target, body: n.body }),
                }
            }
            Some((rest, spaces, files))
        };
        let (root, spaces, files) = parts().ok_or(NOT_READ)?;
        Ok(Self { src: Rc::new(src), root, spaces, files, seen: RefCell::default() })
    }

    /// The section as a file, protected when there is a password.
    pub fn write(&self, password: Option<&Password>) -> Result<Vec<u8>> {
        let mut store = Store::new();
        store.note = password.map(Note::new).transpose()?;
        let mut root = vec![];
        for n in &self.root {
            root.push(self.put(&mut store, n)?);
        }
        for s in &self.spaces {
            let mut nodes = vec![];
            for item in &s.items {
                match item {
                    Item::Node(n) => nodes.push(self.put(&mut store, n)?),
                    Item::New(r) => nodes.extend(revision_nodes(&mut store, r, false)?),
                }
            }
            // The key comes second in the space's first revision.
            if let Some(block) = store.note.as_ref().map(|n| n.block.clone()) {
                let at = store.blob(&block);
                let first = nodes.iter().position(|n| matches!(n.id, 0x01b | 0x01e | 0x01f)).ok_or(NOT_READ)?;
                nodes.insert(first + 1, data_node(0x07C, at, vec![]));
            }
            let revisions = store.list(&nodes);
            let mut b = vec![];
            s.gosid.bytes(&mut b);
            let manifests = store.list(&[node(0x00C, b.clone()), list_node(0x010, revisions, vec![])]);
            root.push(list_node(0x008, manifests, b));
        }
        if !self.files.is_empty() {
            let mut entries = vec![];
            for f in &self.files {
                entries.push(self.put(&mut store, f)?);
            }
            let list = store.list(&entries);
            root.push(list_node(FILE_LIST, list, vec![]));
        }
        // OneNote names the root object space first.
        root.sort_by_key(|n| n.id != 0x004);
        let root = store.list(&root);
        let (log, length) = store.log();
        let mut out = store.buf;
        // The header is the file's own, for the new contents.
        out[..1024].copy_from_slice(&self.src[..1024]);
        let mut set = |at: usize, b: &[u8]| out[at..at + b.len()].copy_from_slice(b);
        let reference = |r: Ref| [&r.stp.to_le_bytes()[..], &r.cb.to_le_bytes()].concat();
        set(96, &1u32.to_le_bytes());
        set(148, &reference(NIL_REF)); // hashed chunk list
        set(160, &reference(log));
        set(172, &reference(root));
        set(184, &reference(NIL_REF)); // free chunk list
        set(196, &length.to_le_bytes());
        set(204, &0u64.to_le_bytes());
        set(212, &new_guid());
        set(228, &(crypt::u64_at(&self.src, 228).unwrap_or(0) + 1).to_le_bytes());
        set(236, &new_guid());
        set(252, &0u32.to_le_bytes());
        set(256, &reference(ZERO_REF));
        set(268, &reference(ZERO_REF));
        Ok(out)
    }
    fn bytes<'a>(&'a self, b: &'a Blob) -> &'a [u8] {
        match b {
            Blob::At(r) => &self.src[r.clone()],
            Blob::New(v) => v,
        }
    }
    /// Copies a node with what it refers to, protecting what OneNote
    /// protects.
    fn put(&self, store: &mut Store, n: &Raw) -> Result<Node> {
        let mut body = n.body.clone();
        // Whether a revision's property sets are encrypted.
        let flag = match n.id {
            0x01e | 0x01f => 44,
            0x01b => 52,
            _ => 0,
        };
        if flag > 0 {
            body.get_mut(flag..flag + 2).ok_or(NOT_READ)?.copy_from_slice(&if store.note.is_some() { 2u16 } else { 0 }.to_le_bytes());
        }
        match &n.target {
            Target::None => Ok(node(n.id, body)),
            Target::Data(None) => Ok(data_node(n.id, NIL_REF, body)),
            Target::Data(Some(blob)) => {
                let data = self.bytes(blob);
                let at = if crypt::is_set(n.id as u32) {
                    let (clear, end) = set_size(data).ok_or(NOT_READ)?;
                    // What protection left over isn't part of it.
                    let mut set = data[..end].to_vec();
                    set.resize(end.div_ceil(8) * 8, 0);
                    let sealed = store.note.as_ref().map(|n| n.seal_set(&set, clear)).transpose()?;
                    store.blob(sealed.as_ref().unwrap_or(&set))
                } else if n.id == FILE_ENTRY {
                    let len = crypt::u64_at(data, 16).ok_or(NOT_READ)? as usize;
                    let file = data.get(36..36usize.checked_add(len).ok_or(NOT_READ)?).ok_or(NOT_READ)?;
                    stored_file(store, file)?
                } else {
                    store.blob(data)
                };
                Ok(data_node(n.id, at, body))
            }
            Target::List(list) => {
                let mut nodes = vec![];
                for n in list {
                    nodes.push(self.put(store, n)?);
                }
                let at = store.list(&nodes);
                Ok(list_node(n.id, at, body))
            }
        }
    }

    // ----- Reading object spaces ------------------------------------------

    fn space(&self, id: ExGuid) -> Option<&PageSpace> {
        self.spaces.iter().find(|s| s.gosid == id)
    }
    /// The section's own object space, which lists the pages.
    fn section_space(&self) -> Option<ExGuid> {
        self.root.iter().find(|n| n.id == 0x004).and_then(|n| exguid(&n.body))
    }
    /// The current revision of a context, as the position it starts at.
    fn active(&self, s: &PageSpace, context: ExGuid) -> Option<usize> {
        let mut rid = None;
        for (i, item) in s.items.iter().enumerate() {
            match item {
                Item::New(r) if r.context.unwrap_or(ExGuid::NIL) == context => rid = Some(i),
                Item::New(_) => {}
                Item::Node(n) => {
                    let position = |id: ExGuid| {
                        s.items.iter().position(|i| matches!(i, Item::Node(n) if start(n).is_some_and(|s| s.rid == id)))
                    };
                    if let Some(st) = start(n) {
                        if st.context == context && st.role == 1 {
                            rid = Some(i);
                        }
                    } else if matches!(n.id, 0x05c | 0x05d) && crypt::u32_at(&n.body, 20) == Some(1) {
                        let to = if n.id == 0x05d { exguid(n.body.get(24..)?)? } else { ExGuid::NIL };
                        if to == context {
                            rid = position(exguid(&n.body)?);
                        }
                    }
                }
            }
        }
        rid
    }
    /// The objects and roots of the revision starting at `at`, with those it
    /// builds on.
    fn revision(&self, s: &PageSpace, at: usize, depth: usize) -> Option<State> {
        let n = match &s.items[at] {
            Item::New(r) => {
                let objects = r.objects.iter().map(|o| (o.oid, o.clone())).collect();
                return Some((objects, r.roots.iter().map(|(o, role)| (*role, *o)).collect()));
            }
            Item::Node(n) => n,
        };
        let first = start(n)?;
        let mut objects = Objects::new();
        if first.base != ExGuid::NIL {
            if depth > 200 {
                return None;
            }
            let base = s.items.iter().position(|i| matches!(i, Item::Node(n) if start(n).is_some_and(|s| s.rid == first.base)))?;
            objects = self.revision(s, base, depth + 1)?.0;
        }
        let mut roots = HashMap::new();
        for item in &s.items[at + 1..] {
            let Item::Node(n) = item else { break };
            match (n.id, &n.target) {
                (0x01c, _) => return Some((objects, roots)),
                (0x0b0, Target::List(group)) => self.group(group, &mut objects)?,
                (0x05a, _) => {
                    roots.insert(crypt::u32_at(&n.body, 20)?, exguid(&n.body)?);
                }
                (0x084 | 0x08c | 0x022 | 0x024 | 0x028, _) => {}
                // Older layouts are left to the caller's other way.
                _ => return None,
            }
        }
        None
    }
    fn group(&self, group: &[Raw], objects: &mut Objects) -> Option<()> {
        let mut table: HashMap<u32, Guid> = HashMap::new();
        for n in group {
            match (n.id, &n.target) {
                (0x022, _) => table.clear(),
                (0x024, _) => {
                    table.insert(crypt::u32_at(&n.body, 0)?, n.body.get(4..20)?.try_into().ok()?);
                }
                (0x0a4 | 0x0a5 | 0x0c4 | 0x0c5, Target::Data(Some(b))) => {
                    let oid = expand(crypt::u32_at(&n.body, 0)?, &table)?;
                    let props = parse_set(self.bytes(b), &table)?;
                    objects.insert(oid, Object { oid, jcid: crypt::u32_at(&n.body, 4)?, props, file: None });
                }
                (0x072 | 0x073, _) => {
                    let oid = expand(crypt::u32_at(&n.body, 0)?, &table)?;
                    let at = if n.id == 0x072 { 9 } else { 12 };
                    let (name, next) = string_at(&n.body, at)?;
                    let (ext, _) = string_at(&n.body, next)?;
                    objects.insert(oid, Object { oid, jcid: crypt::u32_at(&n.body, 4)?, props: vec![], file: Some((name, ext)) });
                }
                (0x0b4 | 0x0b8 | 0x028 | 0x08c, _) => {}
                _ => return None,
            }
        }
        Some(())
    }
    /// The current objects of a context of an object space.
    fn look(&self, space: ExGuid, context: ExGuid) -> Option<Rc<State>> {
        if let Some(state) = self.seen.borrow().get(&(space, context)) {
            return Some(state.clone());
        }
        let s = self.space(space)?;
        let state = Rc::new(self.revision(s, self.active(s, context)?, 0)?);
        self.seen.borrow_mut().insert((space, context), state.clone());
        Some(state)
    }
    /// The same, to change.
    fn current(&self, space: ExGuid, context: ExGuid) -> Option<State> {
        self.look(space, context).map(|s| State::clone(&s))
    }

    /// The section's pages, in order.
    pub fn pages(&self) -> Option<Vec<PageId>> {
        let state = self.look(self.section_space()?, ExGuid::NIL)?;
        let (objects, roots) = &*state;
        let section = objects.get(roots.get(&1)?)?;
        let mut out = vec![];
        for series in section.children(prop::ELEMENT_CHILD_NODES) {
            for page in objects.get(series)?.props.iter() {
                if let (prop::CHILD_GRAPH_SPACE_ELEMENT_NODES, Value::Spaces(list)) = page {
                    out.extend(list.iter().copied().map(PageId));
                }
            }
        }
        Some(out)
    }

    /// Stands for what a page says: its objects, without who changed them
    /// and when, and without the IDs they have. A program that writes the
    /// same page again gives it other ones.
    fn seen(&self, page: PageId, files: &HashMap<Guid, (usize, u32)>) -> Option<Seen> {
        self.seen_in(page, ExGuid::NIL, files)
    }
    /// The same for one of its versions, by context.
    fn seen_in(&self, page: PageId, context: ExGuid, files: &HashMap<Guid, (usize, u32)>) -> Option<Seen> {
        const NOT_SAID: [u32; 8] = [
            prop::LAST_MODIFIED_TIME,
            prop::LAST_MODIFIED_TIME_STAMP,
            prop::CREATION_TIME_STAMP,
            prop::TOPOLOGY_CREATION_TIME_STAMP,
            prop::AUTHOR_MOST_RECENT,
            prop::AUTHOR_ORIGINAL,
            prop::VERSION_HISTORY_CONTEXTS,
            HAS_VERSIONS,
        ];
        use std::fmt::Write;
        /// What there is so far, and text that is still to be added to it.
        struct Digest(md5::Md5, String);
        impl Digest {
            fn add(&mut self) {
                md5::Digest::update(&mut self.0, self.1.as_bytes());
                self.1.clear();
            }
            /// The same text as `{:?}` of `Value::Bytes` gives, which takes
            /// many times as long. Drafts keep these digests, so it stays.
            fn bytes(&mut self, bytes: &[u8]) {
                self.1.push_str("Bytes([");
                for (i, b) in bytes.iter().enumerate() {
                    if i > 0 {
                        self.1.push_str(", ");
                    }
                    for (least, unit) in [(100, 100), (10, 10), (0, 1)] {
                        if *b >= least {
                            self.1.push((b'0' + b / unit % 10) as char);
                        }
                    }
                    if self.1.len() > 1 << 16 {
                        self.add();
                    }
                }
                self.1.push_str("])");
            }
        }
        /// An object is named by when it is first come to.
        struct Order(HashMap<ExGuid, usize>, Vec<ExGuid>);
        impl Order {
            fn of(&mut self, id: ExGuid) -> usize {
                let next = self.0.len();
                *self.0.entry(id).or_insert_with(|| {
                    self.1.push(id);
                    next
                })
            }
            fn props(&mut self, props: &[(u32, Value)], to: &mut Digest) -> std::fmt::Result {
                for (id, v) in props.iter().filter(|p| !NOT_SAID.contains(&p.0)) {
                    write!(to.1, "{id:x}=")?;
                    match v {
                        Value::Bytes(b) => to.bytes(b),
                        Value::Object(o) => write!(to.1, "#{}", self.of(*o))?,
                        Value::Objects(l) => l.iter().try_for_each(|o| write!(to.1, "#{}", self.of(*o)))?,
                        Value::Sets(_, l) => {
                            for p in l {
                                to.1.push('[');
                                self.props(p, to)?;
                            }
                        }
                        Value::Set(p) => self.props(p, to)?,
                        v => write!(to.1, "{v:?}")?,
                    }
                    to.1.push(';');
                }
                Ok(())
            }
        }
        let state = self.look(page.0, context)?;
        let (objects, roots) = &*state;
        let mut digest = Digest(Default::default(), String::new());
        let mut order = Order(HashMap::new(), vec![]);
        order.of(*roots.get(&1)?);
        let mut at = 0;
        while let Some(id) = order.1.get(at).copied() {
            at += 1;
            let Some(o) = objects.get(&id) else { continue };
            write!(digest.1, "{}:", o.jcid).ok()?;
            if let Some((name, ext)) = &o.file {
                // A stored file is what is in it, and others are their name.
                match stored_as(name).and_then(|id| files.get(&id)) {
                    Some(file) => write!(digest.1, "{file:?}{ext}").ok()?,
                    None => write!(digest.1, "{name}{ext}").ok()?,
                }
            }
            order.props(&o.props, &mut digest).ok()?;
            digest.add();
        }
        let (_, title, level) = roots.get(&2).and_then(|id| objects.get(id)).map_or_else(|| self.listed(page.0), |o| titled(page.0, Some(o)));
        write!(digest.1, "{title:?}{level}").ok()?;
        digest.add();
        Some(md5::Digest::finalize(digest.0).into())
    }
    /// The size and checksum of each stored file.
    fn stored_files(&self) -> HashMap<Guid, (usize, u32)> {
        let sum = |f: &Raw| {
            let Target::Data(Some(b)) = &f.target else { return None };
            let data = self.bytes(b);
            let len = crypt::u64_at(data, 16)? as usize;
            let file = data.get(36..36usize.checked_add(len)?)?;
            Some((f.body.as_slice().try_into().ok()?, (len, crc32fast::hash(file))))
        };
        self.files.iter().filter_map(sum).collect()
    }

    // ----- Page versions ---------------------------------------------------

    fn versions_context(objects: &Objects, roots: &HashMap<u32, ExGuid>) -> Option<ExGuid> {
        match objects.get(roots.get(&1)?)?.get(prop::VERSION_HISTORY_CONTEXTS)? {
            Value::Contexts(l) => l.first().copied(),
            Value::Context(c) => Some(*c),
            _ => None,
        }
    }
    /// The page's older versions, newest first.
    pub fn versions(&self, page: PageId) -> Vec<PageVersion> {
        let list = || {
            let state = self.look(page.0, ExGuid::NIL)?;
            let state = self.look(page.0, Self::versions_context(&state.0, &state.1)?)?;
            let (list, roots) = &*state;
            let mut out: Vec<PageVersion> = list
                .get(roots.get(&1)?)?
                .children(prop::ELEMENT_CHILD_NODES)
                .iter()
                .filter_map(|id| {
                    let o = list.get(id)?;
                    let context = match o.get(prop::VERSION_HISTORY_CONTEXTS)? {
                        Value::Contexts(l) => *l.first()?,
                        _ => return None,
                    };
                    let time = match o.get(prop::LAST_MODIFIED_TIME_STAMP)? {
                        Value::U64(t) => (t / 10_000).checked_sub(11_644_473_600_000)?,
                        _ => return None,
                    };
                    let author = match o.get(prop::AUTHOR_MOST_RECENT) {
                        Some(Value::Object(a)) => list.get(a).and_then(|a| a.text(prop::AUTHOR)).unwrap_or_default(),
                        _ => String::new(),
                    };
                    Some(PageVersion { context, time, author })
                })
                .collect();
            out.sort_by_key(|v| std::cmp::Reverse(v.time));
            Some(out)
        };
        list().unwrap_or_default()
    }
    /// A section in which this page is as it was in an older version.
    pub fn at_version(&self, page: PageId, version: &PageVersion) -> Result<Vec<u8>> {
        let (mut objects, mut roots) = self.current(page.0, version.context).ok_or("That version of the page can't be read.")?;
        // The first version of a page can lack what names it.
        if let Some(state) = self.look(page.0, ExGuid::NIL) {
            let (now, now_roots) = &*state;
            for role in [2, 4] {
                if let (None, Some(id)) = (roots.get(&role), now_roots.get(&role)) {
                    roots.insert(role, *id);
                    for id in reachable(now, [*id]) {
                        objects.entry(id).or_insert_with(|| now[&id].clone());
                    }
                }
            }
        }
        let revision = Revision { objects: ordered(&objects, &roots), roots: root_list(&roots), context: None };
        let mut copy = self.clone();
        copy.leave_only(page.0, revision);
        copy.write(None)
    }
}

impl Object {
    fn get(&self, id: u32) -> Option<&Value> {
        self.props.iter().find(|p| p.0 == id).map(|p| &p.1)
    }
    fn set(&mut self, id: u32, value: Value) {
        match self.props.iter_mut().find(|p| p.0 == id) {
            Some(p) => p.1 = value,
            None => self.props.push((id, value)),
        }
    }
    /// Takes the text and its look from properties, in place of its own.
    fn take_text(&mut self, from: &[(u32, Value)]) {
        const TEXT: [u32; 5] =
            [prop::RICH_TEXT_UNICODE, prop::TEXT_EXTENDED_ASCII, prop::TEXT_IS_ASCII, prop::TEXT_RUN_FORMATTING, prop::TEXT_RUN_INDEX];
        self.props.retain(|p| !TEXT.contains(&p.0));
        self.props.extend(from.iter().filter(|p| TEXT.contains(&p.0)).cloned());
    }
    fn remove(&mut self, id: u32) {
        self.props.retain(|p| p.0 != id);
    }
    fn children(&self, id: u32) -> &[ExGuid] {
        match self.get(id) {
            Some(Value::Objects(l)) => l,
            Some(Value::Object(o)) => std::slice::from_ref(o),
            _ => &[],
        }
    }
    fn text(&self, id: u32) -> Option<String> {
        match self.get(id)? {
            Value::Bytes(b) => {
                Some(utf16(b).trim_end_matches('\0').to_owned())
            }
            _ => None,
        }
    }
}

// ----- Changing pages ------------------------------------------------------

/// The page has older versions no more often than this while it is edited
/// here, in seconds. What OneNote wrote always becomes one.
const VERSION_EVERY: u32 = 30 * 60;

impl SectionFile {
    /// An empty section, for pages that have none of their own yet.
    fn empty(color: Option<u32>) -> Result<Self> {
        let blank = Section { name: String::new(), color, pages: vec![] };
        let mut file = Self::read(section_file(&blank, None)?.0, None)?;
        file.keep_pages(&[])?;
        Ok(file)
    }
    /// The GUID OneNote gives a page, which its copies keep.
    fn guid(&self, page: ExGuid) -> Option<Guid> {
        self.meta(page, |o| match o.get(prop::NOTEBOOK_MANAGEMENT_ENTITY_GUID)? {
            Value::Bytes(b) => b.as_slice().try_into().ok(),
            _ => None,
        })
    }
    /// The section's pages by GUID.
    pub fn index(&self) -> Option<Vec<(Guid, PageId)>> {
        self.pages()?.into_iter().map(|p| Some((self.guid(p.0)?, p))).collect()
    }
    /// Sets the section to these pages, in order: their object spaces with
    /// their titles and levels.
    fn arrange(&mut self, pages: &[(ExGuid, String, u32)]) -> Option<()> {
        let id = self.section_space()?;
        let (mut objects, roots) = self.current(id, ExGuid::NIL)?;
        let section = *roots.get(&1)?;
        let mut series = objects.get(&section)?.children(prop::ELEMENT_CHILD_NODES).to_vec();
        // The pages of each series, with the metadata kept above them.
        let mut lists: Vec<Vec<(ExGuid, Option<ExGuid>)>> = vec![];
        for s in &series {
            let o = objects.get(s)?;
            let Some(Value::Spaces(spaces)) = o.get(prop::CHILD_GRAPH_SPACE_ELEMENT_NODES) else {
                lists.push(vec![]);
                continue;
            };
            let above = o.children(prop::META_DATA_OBJECTS_ABOVE_GRAPH_SPACE);
            lists.push(spaces.iter().enumerate().map(|(i, p)| (*p, above.get(i).copied())).collect());
        }
        let old: Vec<ExGuid> = lists.iter().flatten().map(|p| p.0).collect();
        let kept: Vec<ExGuid> = old.iter().copied().filter(|p| pages.iter().any(|n| n.0 == *p)).collect();
        let still: Vec<ExGuid> = pages.iter().map(|n| n.0).filter(|p| old.contains(p)).collect();
        if kept == still {
            // Pages that stay keep their series, and a new one goes with the
            // page above it.
            lists.iter_mut().for_each(|l| l.retain(|p| still.contains(&p.0)));
            let mut above: Option<ExGuid> = None;
            for (page, ..) in pages {
                if !old.contains(page) {
                    let at = above.and_then(|a| lists.iter().enumerate().find_map(|(i, l)| Some((i, l.iter().position(|p| p.0 == a)? + 1))));
                    match at {
                        Some((list, i)) => lists[list].insert(i, (*page, None)),
                        None => match lists.first_mut() {
                            Some(l) => l.insert(0, (*page, None)),
                            None => lists.push(vec![(*page, None)]),
                        },
                    }
                }
                above = Some(*page);
            }
        } else {
            // Another order: one series with all of them.
            let above: HashMap<ExGuid, Option<ExGuid>> = lists.iter().flatten().copied().collect();
            lists = vec![pages.iter().map(|p| (p.0, above.get(&p.0).copied().flatten())).collect()];
        }
        let mut ids = Ids::new();
        let mut rest = vec![];
        for (i, list) in lists.into_iter().enumerate() {
            if list.is_empty() && old.len() + pages.len() > 0 {
                continue;
            }
            let id = match series.get(i) {
                Some(s) => *s,
                None => {
                    let id = ids.next();
                    let props = vec![
                        (prop::NOTEBOOK_MANAGEMENT_ENTITY_GUID, Value::Bytes(new_guid().to_vec())),
                        (prop::TOPOLOGY_CREATION_TIME_STAMP, Value::U64(filetime())),
                    ];
                    objects.insert(id, Object { oid: id, jcid: jcid::PAGE_SERIES, props, file: None });
                    id
                }
            };
            let mut above = vec![];
            for (page, meta) in &list {
                let (_, title, level) = pages.iter().find(|p| p.0 == *page)?;
                let mut o = match meta.and_then(|m| objects.get(&m)) {
                    Some(o) => o.clone(),
                    None => {
                        let mut o = self.meta(*page, |o| Some(o.clone()))?;
                        o.oid = ids.next();
                        o
                    }
                };
                if o.text(prop::CACHED_TITLE_STRING).as_deref() != Some(title) {
                    o.set(prop::CACHED_TITLE_STRING, text(title));
                }
                o.set(prop::PAGE_LEVEL, Value::U32(*level));
                if !self.versions(PageId(*page)).is_empty() {
                    o.set(HAS_VERSIONS, Value::Bool(true));
                }
                above.push(o.oid);
                objects.insert(o.oid, o);
            }
            let o = objects.get_mut(&id)?;
            o.set(prop::CHILD_GRAPH_SPACE_ELEMENT_NODES, Value::Spaces(list.iter().map(|p| p.0).collect()));
            o.set(prop::META_DATA_OBJECTS_ABOVE_GRAPH_SPACE, Value::Objects(above));
            rest.push(id);
        }
        series = rest;
        objects.get_mut(&section)?.set(prop::ELEMENT_CHILD_NODES, Value::Objects(series));
        let before = self.look(id, ExGuid::NIL)?;
        let list = ordered(&objects, &roots);
        if list.len() != before.0.len() || list.iter().any(|o| before.0.get(&o.oid) != Some(o)) {
            self.put_revision(id, Revision::new(list, root_list(&roots)));
        }
        Some(())
    }
    /// Leaves only these pages in the section.
    fn keep_pages(&mut self, pages: &[PageId]) -> Result<()> {
        let list: Vec<_> = pages.iter().map(|p| self.listed(p.0)).collect();
        let all = self.pages().ok_or(NOT_READ)?;
        self.arrange(&list).ok_or(NOT_READ)?;
        self.spaces.retain(|s| !all.iter().any(|p| p.0 == s.gosid) || pages.iter().any(|p| p.0 == s.gosid));
        Ok(())
    }
    /// Reads the object with a page's title, level and GUID.
    fn meta<T>(&self, page: ExGuid, read: impl FnOnce(&Object) -> Option<T>) -> Option<T> {
        let state = self.look(page, ExGuid::NIL)?;
        read(state.0.get(state.1.get(&2)?)?)
    }
    /// A page with its title and level, for `arrange`.
    fn listed(&self, page: ExGuid) -> (ExGuid, String, u32) {
        self.meta(page, |o| Some(titled(page, Some(o)))).unwrap_or_else(|| titled(page, None))
    }
    /// Leaves a page with this revision alone, without its versions: for
    /// reading, not to be kept.
    fn leave_only(&mut self, page: ExGuid, revision: Revision) {
        self.seen.borrow_mut().retain(|k, _| k.0 != page);
        if let Some(s) = self.spaces.iter_mut().find(|s| s.gosid == page) {
            s.items.retain(|i| matches!(i, Item::Node(n) if n.id == 0x014));
            s.items.push(Item::New(Rc::new(revision)));
        }
    }
    /// Makes this the current revision of its context, in place of the last
    /// one. Revisions others build on stay.
    fn put_revision(&mut self, space: ExGuid, revision: Revision) {
        let Some(s) = self.spaces.iter_mut().find(|s| s.gosid == space) else { return };
        let context = revision.context.unwrap_or(ExGuid::NIL);
        self.seen.borrow_mut().remove(&(space, context));
        let starts: Vec<Start> = s.items.iter().filter_map(|i| if let Item::Node(n) = i { start(n) } else { None }).collect();
        let mut needed: HashSet<ExGuid> = starts.iter().filter(|s| s.context != context).map(|s| s.rid).collect();
        // One revision can also be named as a context's own.
        let named = |i: &Item| match i {
            Item::Node(n) if n.id == 0x05d => Some((exguid(&n.body)?, exguid(n.body.get(24..)?)?)),
            _ => None,
        };
        needed.extend(s.items.iter().filter_map(named).filter(|n| n.1 != context).map(|n| n.0));
        // Newer revisions come after those they build on.
        for s in starts.iter().rev() {
            if needed.contains(&s.rid) && s.base != ExGuid::NIL {
                needed.insert(s.base);
            }
        }
        let mut dropped = false;
        s.items.retain(|item| match item {
            Item::New(r) => r.context.unwrap_or(ExGuid::NIL) != context,
            Item::Node(n) => {
                if let Some(s) = start(n) {
                    dropped = !needed.contains(&s.rid);
                }
                match n.id {
                    0x014 => true,
                    // Which revision is current, or was of a dropped one.
                    0x05c => context != ExGuid::NIL,
                    0x05d => exguid(&n.body).is_some_and(|r| needed.contains(&r)) && exguid(n.body.get(24..).unwrap_or(&[])) != Some(context),
                    _ => !dropped,
                }
            }
        });
        s.items.push(Item::New(Rc::new(revision)));
    }

    /// Makes a page's new contents current, and keeps what it held as a
    /// version of the page: `always`, or when the last one isn't recent.
    fn commit(&mut self, page: ExGuid, objects: &mut Objects, roots: &mut HashMap<u32, ExGuid>, w: &mut PageWriter, always: bool) -> Option<()> {
        let state = self.look(page, ExGuid::NIL)?;
        let (was, was_roots) = &*state;
        let author = |objects: &Objects, roots: &HashMap<u32, ExGuid>| -> Option<(ExGuid, Option<u64>)> {
            let o = objects.get(roots.get(&4)?)?;
            let time = if let Some(Value::U64(t)) = o.get(prop::LAST_MODIFIED_TIME_STAMP) { Some(*t) } else { None };
            Some((*o.children(prop::AUTHOR_MOST_RECENT).first()?, time))
        };
        let last = author(was, was_roots);
        let ours = last.is_some_and(|a| was.get(&a.0).and_then(|a| a.text(prop::AUTHOR)).as_deref() == Some(AUTHOR_NAME));
        let context = Self::versions_context(was, was_roots);
        let history = context.and_then(|c| self.current(page, c));
        let newest = history.as_ref().and_then(|(o, r)| {
            let list = o.get(r.get(&1)?)?.children(prop::ELEMENT_CHILD_NODES);
            match o.get(list.first()?)?.get(prop::CREATION_TIME_STAMP)? {
                Value::U32(t) => Some(*t),
                _ => None,
            }
        });
        if always || !(ours && newest.is_some_and(|t| w.now.saturating_sub(t) < VERSION_EVERY)) {
            // The page as it was goes to a context of its own, and the
            // page's list of versions names it.
            let version = ExGuid { guid: new_guid(), n: 1 };
            let (mut list, list_roots, home) = match (history, context) {
                (Some((o, r)), Some(c)) => (o, r, c),
                _ => {
                    let guid = context.map_or_else(new_guid, |c| c.guid);
                    let new = version_history(guid);
                    let home = context.unwrap_or(ExGuid { guid, n: 1 });
                    (new.objects.iter().map(|o| (o.oid, o.clone())).collect(), new.roots.iter().map(|r| (r.1, r.0)).collect(), home)
                }
            };
            objects.get_mut(roots.get(&1)?)?.set(prop::VERSION_HISTORY_CONTEXTS, Value::Contexts(vec![home]));
            let mut props = vec![
                (prop::CREATION_TIME_STAMP, Value::U32(w.now)),
                (prop::LAST_MODIFIED_TIME_STAMP, Value::U64(last.and_then(|a| a.1).unwrap_or_else(filetime))),
            ];
            if let Some(by) = last.and_then(|a| was.get(&a.0)) {
                let mut by = by.clone();
                by.oid = w.ids.next();
                props.push((prop::AUTHOR_MOST_RECENT, Value::Object(by.oid)));
                list.insert(by.oid, by);
            }
            props.push((prop::VERSION_HISTORY_CONTEXTS, Value::Contexts(vec![version])));
            let proxy = w.ids.next();
            list.insert(proxy, Object { oid: proxy, jcid: VERSION_PROXY, props, file: None });
            let node = list.get_mut(list_roots.get(&1)?)?;
            let mut all = vec![proxy];
            all.extend_from_slice(node.children(prop::ELEMENT_CHILD_NODES));
            node.set(prop::ELEMENT_CHILD_NODES, Value::Objects(all));
            let mut old = Revision::new(ordered(was, was_roots), root_list(was_roots));
            old.context = Some(version);
            self.put_revision(page, old);
            let mut index = Revision::new(ordered(&list, &list_roots), root_list(&list_roots));
            index.context = Some(home);
            self.put_revision(page, index);
            objects.get_mut(roots.get(&2)?)?.set(HAS_VERSIONS, Value::Bool(true));
        }
        // Who made this revision, and when.
        let metadata = match roots.get(&4) {
            Some(id) => *id,
            None => {
                let id = w.ids.next();
                objects.insert(id, Object { oid: id, jcid: jcid::REVISION_METADATA, props: vec![], file: None });
                roots.insert(4, id);
                id
            }
        };
        let o = objects.get_mut(&metadata)?;
        o.set(prop::AUTHOR_MOST_RECENT, Value::Object(w.author));
        o.set(prop::LAST_MODIFIED_TIME_STAMP, Value::U64(filetime()));
        self.take_new(objects, w);
        self.put_revision(page, Revision::new(ordered(objects, roots), root_list(roots)));
        Some(())
    }
    /// Moves what the writer made to the page and the section.
    fn take_new(&mut self, objects: &mut Objects, w: &mut PageWriter) {
        objects.extend(w.objects.drain(..).map(|o| (o.oid, o)));
        self.add_files(std::mem::take(&mut w.files));
    }
    fn add_files(&mut self, files: Vec<(Guid, Vec<u8>)>) {
        for (id, data) in files {
            // As `stored_file` lays it out, up to the file's end.
            let mut blob = guid(STORE_HEADER).to_vec();
            blob.extend_from_slice(&(data.len() as u64).to_le_bytes());
            blob.extend_from_slice(&[0; 12]);
            blob.extend(data);
            self.files.push(Raw { id: FILE_ENTRY, target: Target::Data(Some(Blob::New(blob.into()))), body: id.to_vec() });
        }
    }
    /// Adds a page that is written from its contents alone.
    fn add_written(&mut self, page: WrittenPage) -> ExGuid {
        let id = page.space.gosid;
        let mut b = vec![];
        id.bytes(&mut b);
        b.extend_from_slice(&0u32.to_le_bytes());
        let mut items = vec![Item::Node(Rc::new(Raw { id: 0x014, target: Target::None, body: b }))];
        items.extend(page.space.revisions.into_iter().map(|r| Item::New(Rc::new(r))));
        self.spaces.push(PageSpace { gosid: id, items });
        self.add_files(page.files);
        id
    }
    /// Copies a page from another section with everything in it, its
    /// versions included.
    fn add_page_of(&mut self, from: &SectionFile, page: PageId) -> Option<ExGuid> {
        fn own(from: &SectionFile, n: &Raw, files: &mut HashSet<Guid>) -> Raw {
            if matches!(n.id, 0x072 | 0x073) {
                let name = string_at(&n.body, if n.id == 0x072 { 9 } else { 12 });
                files.extend(name.and_then(|n| stored_as(&n.0)));
            }
            let target = match &n.target {
                Target::Data(Some(b)) => Target::Data(Some(Blob::New(from.bytes(b).into()))),
                Target::List(l) => Target::List(l.iter().map(|n| own(from, n, files)).collect()),
                t => t.clone(),
            };
            Raw { id: n.id, target, body: n.body.clone() }
        }
        let mut files = HashSet::new();
        let items = from
            .space(page.0)?
            .items
            .iter()
            .map(|i| match i {
                Item::Node(n) => Item::Node(Rc::new(own(from, n, &mut files))),
                Item::New(r) => Item::New(r.clone()),
            })
            .collect();
        self.seen.borrow_mut().retain(|k, _| k.0 != page.0);
        self.spaces.retain(|s| s.gosid != page.0);
        self.spaces.push(PageSpace { gosid: page.0, items });
        let have: HashSet<&[u8]> = self.files.iter().map(|f| f.body.as_slice()).collect();
        let new: Vec<Raw> = from
            .files
            .iter()
            .filter(|f| !have.contains(f.body.as_slice()) && f.is_in(&files))
            .map(|f| own(from, f, &mut HashSet::new()))
            .collect();
        self.files.extend(new);
        Some(page.0)
    }

    /// These pages as Wordpad++ reads them, each paragraph with the objects
    /// it is made from: their numbers count into the list for its page.
    fn marked(&self, pages: &[PageId]) -> Result<Vec<(Page, Vec<ExGuid>)>> {
        let mut copy = self.clone();
        copy.keep_pages(pages)?;
        let mut names = vec![];
        let mut files = HashSet::new();
        for page in pages {
            let (mut objects, roots) = self.current(page.0, ExGuid::NIL).ok_or(NOT_READ)?;
            let mut marks: Vec<ExGuid> = objects
                .values()
                .filter(|o| matches!(o.jcid, jcid::RICH_TEXT | jcid::IMAGE | jcid::TABLE | jcid::EMBEDDED_FILE))
                .map(|o| o.oid)
                .collect();
            marks.sort();
            let number = |id: &ExGuid| marks.binary_search(id).ok().map(|i| i + 1);
            label(&mut objects, number);
            let list = ordered(&objects, &roots);
            files.extend(list.iter().filter_map(|o| stored_as(&o.file.as_ref()?.0)));
            copy.leave_only(page.0, Revision::new(list, root_list(&roots)));
            names.push(marks);
        }
        copy.files.retain(|f| f.is_in(&files));
        let read = crate::onenote::import_marked(&copy.write(None)?)?;
        if read.len() != pages.len() {
            return Err(NOT_READ.into());
        }
        Ok(read.into_iter().zip(names).collect())
    }
    /// The section with the tags of every object that has several put into
    /// one: the parser gives each of them the first one's definition. None
    /// if that can't be done.
    pub fn single_tags(data: Vec<u8>, password: Option<&Password>) -> Option<Vec<u8>> {
        let mut file = Self::read(data, password).ok()?;
        for page in file.pages()? {
            let (mut objects, roots) = file.current(page.0, ExGuid::NIL)?;
            let several: Vec<ExGuid> = objects.values().filter(|o| o.tags().len() > 1).map(|o| o.oid).collect();
            if !several.is_empty() {
                label(&mut objects, |id| several.contains(id).then_some(0));
                file.put_revision(page.0, Revision::new(ordered(&objects, &roots), root_list(&roots)));
            }
        }
        file.write(None).ok()
    }
    /// Changes a page to say what `now` does. `was` is what it says, read
    /// from this section. With `always` that becomes a version of the page
    /// even if one was just kept. What didn't change stays as it is, with all that
    /// Wordpad++ doesn't show. None if the page can't be changed in part.
    fn change(&mut self, id: PageId, was: &(Page, Vec<ExGuid>), now: &Page, always: bool) -> Option<()> {
        let (objects, mut roots) = self.current(id.0, ExGuid::NIL)?;
        let page = *objects.get(roots.get(&1)?)?.children(prop::CONTENT_CHILD_NODES).first()?;
        let mut m = Merge { w: PageWriter::new(), objects, names: &was.1, page, changed: false };
        m.page(&was.0, now)?;
        let title = page_body(now).0;
        let meta = m.objects.get_mut(roots.get(&2)?)?;
        if page_body(&was.0).0 != title {
            meta.set(prop::CACHED_TITLE_STRING, text(&title));
            m.changed = true;
        }
        let level = now.level.clamp(1, 3) as u32;
        if was.0.level.clamp(1, 3) as u32 != level {
            meta.set(prop::PAGE_LEVEL, Value::U32(level));
            m.changed = true;
        }
        if !m.changed {
            return Some(());
        }
        let author = m.w.author;
        let when = m.w.now;
        m.touch(page, author, when);
        let Merge { mut w, mut objects, .. } = m;
        self.commit(id.0, &mut objects, &mut roots, &mut w, always)
    }
    /// Gives a page new contents altogether. What it held stays as a
    /// version of it.
    fn rewrite(&mut self, id: PageId, now: &Page, always: bool) -> Option<()> {
        let written = write_page(now);
        let mut revisions = written.space.revisions.into_iter();
        let new = revisions.next()?;
        let mut objects: Objects = new.objects.into_iter().map(|o| (o.oid, o)).collect();
        let mut roots: HashMap<u32, ExGuid> = new.roots.into_iter().map(|r| (r.1, r.0)).collect();
        let state = self.look(id.0, ExGuid::NIL)?;
        let (was, was_roots) = &*state;
        // The page stays the same one.
        if let Some(context) = Self::versions_context(was, was_roots) {
            objects.get_mut(roots.get(&1)?)?.set(prop::VERSION_HISTORY_CONTEXTS, Value::Contexts(vec![context]));
        }
        let mut meta = was.get(was_roots.get(&2)?)?.clone();
        meta.set(prop::CACHED_TITLE_STRING, text(&written.title));
        meta.set(prop::PAGE_LEVEL, Value::U32(written.level.clamp(1, 3) as u32));
        roots.insert(2, meta.oid);
        objects.insert(meta.oid, meta);
        self.add_files(written.files);
        self.commit(id.0, &mut objects, &mut roots, &mut PageWriter::new(), always)
    }
}

/// A page with the title and level in this object.
fn titled(page: ExGuid, o: Option<&Object>) -> (ExGuid, String, u32) {
    let level = o.and_then(|o| if let Some(Value::U32(l)) = o.get(prop::PAGE_LEVEL) { Some(*l) } else { None });
    (page, o.and_then(|o| o.text(prop::CACHED_TITLE_STRING)).unwrap_or_default(), level.unwrap_or(1))
}

// ----- Two copies of a section ----------------------------------------------

/// What came of bringing another copy of a section into it.
#[derive(Debug, Default)]
pub struct Settled {
    /// The section with the pages of both. None if it had it all.
    pub data: Option<Vec<u8>>,
    /// Pages that only the copy had, or had changed.
    pub taken: usize,
    /// Titles of pages that both had changed: the copy's is a subpage.
    pub both: Vec<String>,
}
/// Brings the pages of `other`, a copy of the section `main` that another
/// device went on with, into it. `when` names what both changed.
pub fn settle(main: &[u8], other: &[u8], password: Option<&Password>, when: &str) -> Result<Settled> {
    let mut file = SectionFile::read(main.to_vec(), password)?;
    let other = SectionFile::read(other.to_vec(), password)?;
    let (ours, theirs) = (file.index().ok_or(NOT_READ)?, other.index().ok_or(NOT_READ)?);
    let (our_files, their_files) = (file.stored_files(), other.stored_files());
    let mut out = Settled::default();
    let mut pages: Vec<ExGuid> = ours.iter().map(|p| p.1 .0).collect();
    // The page that the next one comes after.
    let mut above: Option<ExGuid> = None;
    for (id, page) in &theirs {
        let place = |pages: &[ExGuid], above: Option<ExGuid>| above.map_or(0, |a| pages.iter().position(|p| *p == a).map_or(pages.len(), |i| i + 1));
        let Some((_, own)) = ours.iter().find(|o| o.0 == *id) else {
            // It isn't known which device made or deleted it: it stays.
            let at = place(&pages, above);
            above = Some(file.add_page_of(&other, *page).ok_or(NOT_READ)?);
            pages.insert(at, page.0);
            out.taken += 1;
            continue;
        };
        above = Some(own.0);
        let (a, b) = (file.seen(*own, &our_files).ok_or(NOT_READ)?, other.seen(*page, &their_files).ok_or(NOT_READ)?);
        let went_on_from = |f: &SectionFile, p: PageId, files: &HashMap<Guid, (usize, u32)>, from: Seen| {
            f.versions(p).iter().any(|v| f.seen_in(p, v.context, files) == Some(from))
        };
        if a == b || went_on_from(&file, *own, &our_files, b) {
            continue;
        }
        if own.0 == page.0 && went_on_from(&other, *page, &their_files, a) {
            // Only the copy changed it. Its versions come along.
            file.add_page_of(&other, *page).ok_or(NOT_READ)?;
            out.taken += 1;
            continue;
        }
        // Whichever device does this, the page gets the same GUID, so it is
        // there once.
        let new: Guid = <md5::Md5 as md5::Digest>::digest([&id[..], &b].concat()).into();
        if ours.iter().any(|o| o.0 == new) {
            continue;
        }
        let mut alone = other.clone();
        alone.keep_pages(&[*page])?;
        let mut copy = crate::onenote::import_page(alone.write(None)?, *id)?;
        let title = format!("{} (other version {when})", copy.title);
        crate::tabs::retitle(&mut copy.blocks, &copy.title, &title);
        out.both.push(std::mem::replace(&mut copy.title, title));
        copy.level = (copy.level + 1).clamp(2, 3);
        copy.origin = crate::onenote::Origin { id: Some(new), ..Default::default() };
        let at = place(&pages, above);
        above = Some(file.add_written(write_page(&copy)));
        pages.extend(above);
        pages[at..].rotate_right(1);
    }
    if out.taken > 0 || !out.both.is_empty() {
        let arranged: Vec<_> = pages.iter().map(|p| file.listed(*p)).collect();
        file.arrange(&arranged).ok_or(NOT_READ)?;
        out.data = Some(file.write(password)?);
    }
    Ok(out)
}

/// What the pages of a section file say.
struct Held {
    pages: Vec<(Guid, Seen)>,
    /// Stands for the whole file.
    file: Seen,
    /// The pages can't be told apart, so the file counts for each of them.
    whole: bool,
}
impl Held {
    fn of(data: &[u8], file: Option<&SectionFile>) -> Self {
        Self::some(data, file, |_| true)
    }
    /// The same with only the pages that are `wanted`. The others still have
    /// to be there to read.
    fn some(data: &[u8], file: Option<&SectionFile>, wanted: impl Fn(Guid) -> bool) -> Self {
        let pages = file.and_then(|f| {
            let files = f.stored_files();
            let mut out = vec![];
            for (id, p) in f.index()? {
                if wanted(id) {
                    out.push((id, f.seen(p, &files)?));
                } else {
                    f.look(p.0, ExGuid::NIL)?.1.get(&1)?;
                }
            }
            Some(out)
        });
        Self { whole: pages.is_none(), pages: pages.unwrap_or_default(), file: <md5::Md5 as md5::Digest>::digest(data).into() }
    }
    fn get(&self, id: Guid) -> Option<Seen> {
        if self.whole {
            return Some(self.file);
        }
        self.pages.iter().find(|p| p.0 == id).map(|p| p.1)
    }
}
/// What the pages of a notebook's files say when it is opened.
pub struct SeenPages {
    held: Vec<(std::path::PathBuf, Held)>,
    /// The folder of a notebook that has its sections in files.
    folder: Option<std::path::PathBuf>,
}
impl SeenPages {
    pub fn of(path: &Path, password: Option<&Password>) -> Self {
        Self::while_reading(path, password, || ()).0
    }
    /// The same beside `read`, which reads the notebook. The files are read
    /// first, so a change made meanwhile is noticed when the pages are saved.
    pub fn while_reading<T>(path: &Path, password: Option<&Password>, read: impl FnOnce() -> T) -> (Self, T) {
        let files = section_files(path);
        let tell = || {
            let held = files.iter().map(|(p, data)| {
                let file = SectionFile::read(data.clone(), password).ok();
                (p.clone(), Held::of(data, file.as_ref()))
            });
            held.collect()
        };
        #[cfg(target_family = "wasm")]
        let (held, out) = (tell(), read());
        #[cfg(not(target_family = "wasm"))]
        let (held, out) = std::thread::scope(|s| {
            // If no thread can be had, it is done afterwards.
            let beside = std::thread::Builder::new().spawn_scoped(s, tell).ok();
            let out = read();
            (beside.map_or_else(tell, |t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))), out)
        });
        let folder = path.parent().filter(|_| crate::onenote::format(path) == Some("onetoc2"));
        (Self { held, folder: folder.map(Path::to_path_buf) }, out)
    }
    /// Gives each page of the notebook, just read, what its file says.
    pub fn give(&self, sections: &mut [Section]) {
        let names: Vec<&str> = sections.iter().map(|s| s.name.as_str()).collect();
        let paths = self.folder.as_ref().map(|dir| section_paths(&names).into_iter().map(|p| path_in(dir, &p)).collect::<Vec<_>>());
        for (i, s) in sections.iter_mut().enumerate() {
            let named = paths.as_ref().and_then(|p| self.held.iter().find(|h| h.0 == p[i]));
            let count = |h: &Held| s.pages.iter().filter(|p| p.origin.id.is_some_and(|id| h.pages.iter().any(|x| x.0 == id))).count();
            let most = || {
                let at = home(self.held.len(), |i| count(&self.held[i].1))?;
                self.held.get(at)
            };
            let Some((_, held)) = named.or_else(most) else { continue };
            for p in &mut s.pages {
                p.origin.seen = p.origin.id.and_then(|id| held.get(id));
            }
        }
    }
}
/// Whether the user chose to put back a page that another program deleted.
fn put_back(page: &Page) -> bool {
    page.origin.replaced && page.origin.seen.is_none()
}
/// Which of these section files a section's pages are in: the one that has
/// most of them, or the only one.
fn home(files: usize, count: impl Fn(usize) -> usize) -> Option<usize> {
    (0..files).filter(|i| files == 1 || count(*i) > 0).max_by_key(|i| (count(*i), std::cmp::Reverse(*i)))
}
/// The section files of a notebook, with where they are.
fn section_files(path: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        fn folder(dir: &Path, depth: usize, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
            let mut paths: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
            paths.sort();
            for p in paths {
                if p.is_dir() {
                    if depth < 8 && !crate::watch::left_out(&p.file_name().unwrap_or_default().to_string_lossy()) {
                        folder(&p, depth + 1, out);
                    }
                } else if crate::files::extension(&p) == "one" {
                    out.extend(std::fs::read(&p).map(|b| (p, b)));
                }
            }
        }
        let mut files = vec![];
        match crate::onenote::format(path) {
            Some("one") => files.extend(std::fs::read(path).map(|b| (path.to_path_buf(), b))),
            Some("onetoc2") => {
                if let Some(dir) = path.parent() {
                    folder(dir, 0, &mut files);
                }
            }
            Some("onepkg") => files.extend(crate::onenote::package_sections(path).unwrap_or_default().into_iter().map(|b| (path.to_path_buf(), b))),
            _ => {}
        }
        files
}

/// The sections a notebook was opened from, to save it from.
pub struct Sources {
    files: Vec<SectionFile>,
    held: Vec<Held>,
    /// Stand for the files that can't be read.
    unread: Vec<Seen>,
    /// What the pages just written say.
    written: RefCell<Vec<(Guid, Option<Seen>)>>,
}
impl Sources {
    /// The files a notebook has now.
    pub fn of(path: &Path, password: Option<&Password>) -> Self {
        Self::read(section_files(path).into_iter().map(|f| f.1).collect(), password)
    }
    /// These section files.
    pub fn read(all: Vec<Vec<u8>>, password: Option<&Password>) -> Self {
        let (mut files, mut held, mut unread) = (vec![], vec![], vec![]);
        for data in all {
            let digest = Held::of(&data, None).file;
            match SectionFile::read(data, password) {
                Ok(f) => {
                    held.push(Held { file: digest, ..Held::of(&[], Some(&f)) });
                    files.push(f);
                }
                Err(_) => unread.push(digest),
            }
        }
        Self { files, held, unread, written: RefCell::default() }
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }
    /// What the pages written from these say in their new files.
    pub fn written(self) -> Vec<(Guid, Option<Seen>)> {
        self.written.into_inner()
    }
    /// Notes what the pages written to a section's file say: those that
    /// changed, or `all`. The others can say something else by now than what
    /// the editor shows, which saving a change to them has to tell.
    pub fn wrote(&self, data: &[u8], section: &Section, all: bool, password: Option<&Password>) {
        let file = SectionFile::read(data.to_vec(), password).ok();
        let pages: HashSet<Guid> = section.pages.iter().filter(|p| all || !p.origin.clean).filter_map(|p| p.origin.id).collect();
        let held = Held::some(data, file.as_ref(), |id| pages.contains(&id));
        self.written.borrow_mut().extend(pages.into_iter().map(|id| (id, held.get(id))));
    }
    /// Whether the files hold what the editor read and no more, so that
    /// writing the section from what the editor has loses nothing of theirs.
    pub fn as_read(&self, section: &Section, known: &[Guid]) -> bool {
        let same = section.pages.iter().all(|p| {
            let Some(id) = p.origin.id else { return true };
            let now = self.held.iter().find_map(|h| h.get(id));
            // One that is gone would come back.
            let there = now.is_some() || !known.contains(&id) || p.origin.seen.is_some_and(|s| self.unread.contains(&s));
            there && !p.origin.replaced && (now.is_none() || now == p.origin.seen) && (self.unread.is_empty() || p.origin.seen.is_none_or(|s| now == Some(s) || self.unread.contains(&s)))
        });
        same && self.held.iter().flat_map(|h| &h.pages).all(|p| known.contains(&p.0) || section.pages.iter().any(|q| q.origin.id == Some(p.0)))
    }
    /// Whether another program has deleted a whole section, that has no
    /// changes here. `known` are the pages the notebook had.
    pub fn lacks(&self, section: &Section, known: &[Guid]) -> bool {
        self.unread.is_empty()
            && !self.held.is_empty()
            && !section.pages.is_empty()
            && section.pages.iter().all(|p| p.origin.clean && p.origin.id.is_some_and(|id| known.contains(&id) && self.held.iter().all(|h| h.get(id).is_none())))
    }
    /// Whether a section has none of these pages.
    pub fn has_others(&self, pages: &HashSet<Guid>) -> bool {
        self.files.iter().any(|f| f.index().is_none_or(|i| !i.iter().any(|p| pages.contains(&p.0))))
    }

    /// Whether a page is in one of the files.
    pub fn has_pages(&self) -> bool {
        self.files.iter().any(|f| f.index().is_none_or(|i| !i.is_empty()))
    }

    /// A section file holding these pages, made from the files they came
    /// from: only what changed is written anew. `known` lists the pages the
    /// notebook had when it was opened, so that ones added to its file since
    /// are kept; None leaves them out, for a copy. A page that both the
    /// editor and another window or program changed isn't written over: that
    /// is an error, or for a copy a version of the page.
    pub fn section(&self, section: &Section, known: Option<&[Guid]>, password: Option<&Password>) -> std::result::Result<Vec<u8>, NotSaved> {
        let mut indexes = vec![];
        for f in &self.files {
            indexes.push(f.index().ok_or(NOT_READ)?);
        }
        // The section goes on from the file most of its pages are in.
        let count = |i: &Vec<(Guid, PageId)>| section.pages.iter().filter(|p| p.origin.id.is_some_and(|id| i.iter().any(|x| x.0 == id))).count();
        let home = home(self.files.len(), |i| count(&indexes[i]));
        let mut file = match home {
            Some(i) => self.files[i].clone(),
            None => SectionFile::empty(section.color)?,
        };
        let mut index = home.map(|i| std::mem::take(&mut indexes[i])).unwrap_or_default();
        let mut taken = HashSet::new();
        let mut list: Vec<Option<ExGuid>> = vec![];
        let mut edits = vec![];
        let mut changed = vec![];
        for page in &section.pages {
            let mut found = None;
            let mut holds = None;
            if let Some(id) = page.origin.id.filter(|id| taken.insert(*id)) {
                found = index.iter().find(|x| x.0 == id).map(|x| x.1);
                holds = home.filter(|_| found.is_some()).and_then(|i| self.held[i].get(id));
                if found.is_none() {
                    // It is in another section.
                    for ((from, i), held) in self.files.iter().zip(&indexes).zip(&self.held) {
                        if let Some(p) = i.iter().find(|x| x.0 == id) {
                            found = file.add_page_of(from, p.1).map(PageId);
                            holds = held.get(id);
                            break;
                        }
                    }
                }
                if found.is_none() && known.is_some_and(|k| k.contains(&id)) && !put_back(page) {
                    if !self.unread.is_empty() {
                        // It can be in the file that can't be read.
                        return Err(NOT_READ.into());
                    }
                    // Another program deleted it, and it stays deleted. If it
                    // was changed here, that is for the user to say.
                    if !page.origin.clean {
                        changed.push(ChangedPage { id, title: page.title.clone(), now: None });
                    }
                    continue;
                }
            } else if page.origin.id.is_some() {
                // A second copy of a page is a page of its own.
                let copy = Page { origin: Default::default(), ..page.clone() };
                let id = file.add_written(write_page(&copy));
                list.push(Some(id));
                continue;
            }
            match found {
                Some(id) => {
                    let other = holds != page.origin.seen;
                    if known.is_some() && other && !page.origin.clean {
                        changed.push(ChangedPage { id: page.origin.id.unwrap_or_default(), title: page.title.clone(), now: holds });
                    }
                    // A copy says what the editor shows.
                    if !page.origin.clean || (known.is_none() && other) {
                        edits.push((id, page, page.origin.replaced || other));
                    }
                    list.push(Some(id.0));
                }
                None => list.push(Some(file.add_written(write_page(page)))),
            }
        }
        if !changed.is_empty() {
            return Err(NotSaved::Changed(changed));
        }
        if !edits.is_empty() {
            let ids: Vec<PageId> = edits.iter().map(|e| e.0).collect();
            // Pages that can't be told apart from their text are replaced,
            // and what they held stays as a version of the page.
            let was = file.marked_each(&ids);
            for ((id, page, always), was) in edits.iter().zip(&was) {
                if was.as_ref().and_then(|was| file.change(*id, was, page, *always)).is_none() {
                    file.rewrite(*id, page, *always).ok_or(NOT_READ)?;
                }
            }
        }
        let mut pages: Vec<ExGuid> = list.into_iter().flatten().collect();
        // Pages added to the file since it was opened stay, after the page
        // they follow there.
        if let Some(known) = known {
            let mut above = None;
            for (guid, id) in index.drain(..) {
                if !pages.contains(&id.0) && !known.contains(&guid) {
                    let at = above.and_then(|a| pages.iter().position(|p| *p == a)).map_or(0, |i| i + 1);
                    pages.insert(at, id.0);
                }
                above = Some(id.0);
            }
        }
        let arranged: Vec<_> = pages.iter().map(|id| file.listed(*id)).collect();
        let before = file.pages().ok_or(NOT_READ)?;
        file.arrange(&arranged).ok_or(NOT_READ)?;
        file.spaces.retain(|s| pages.contains(&s.gosid) || !before.iter().any(|p| p.0 == s.gosid));
        Ok(file.write(password)?)
    }
}

impl SectionFile {
    /// `marked` for each page; if one can't be read the others still are.
    fn marked_each(&self, pages: &[PageId]) -> Vec<Option<(Page, Vec<ExGuid>)>> {
        match self.marked(pages) {
            Ok(list) => list.into_iter().map(Some).collect(),
            Err(_) => pages.iter().map(|p| self.marked(&[*p]).ok()?.pop()).collect(),
        }
    }
}

// ----- Merging a page ------------------------------------------------------

/// A part of a page as it was, or as it is.
#[derive(Clone, Copy)]
struct Piece<'a> {
    part: Part<'a>,
    depth: i32,
    /// The objects it came from.
    ids: &'a [u32],
}
fn pieces<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> Vec<Piece<'a>> {
    let mut out = vec![];
    for b in blocks {
        match b {
            Block::Para(p) => paragraph_pieces(p, &mut out),
            Block::Table(t) => out.push(Piece { part: Part::Table(t), depth: 0, ids: &[] }),
        }
    }
    out
}
fn paragraph_pieces<'a>(p: &'a Paragraph, out: &mut Vec<Piece<'a>>) {
    for (i, part) in parts(p).into_iter().enumerate() {
        out.push(Piece { part, depth: depth(p), ids: if i == 0 { &p.extra.note_ids } else { &[] } });
    }
}
fn words(p: &Paragraph) -> String {
    p.runs.iter().filter(|r| r.0.attachment.is_none()).map(|r| r.1.as_str()).collect()
}
/// A paragraph's text with how it looks, in as few runs as it takes.
fn looks(p: &Paragraph) -> Vec<(Font, String)> {
    let mut out: Vec<(Font, String)> = vec![];
    for (f, t) in p.runs.iter().filter(|r| r.0.attachment.is_none() && !r.1.is_empty()) {
        let mut f = f.clone();
        if f.face.is_empty() {
            f.face = "Calibri".into();
        }
        if f.size <= 0 {
            f.size = 220;
        }
        if f.link.is_some() {
            // Links have their own look, whatever they were given.
            (f.color, f.effects) = (None, f.effects & !crate::edit::UNDERLINE);
        }
        match out.last_mut() {
            Some((last, s)) if *last == f => s.push_str(t),
            _ => out.push((f, t.clone())),
        }
    }
    out
}
fn file_of(f: &Font) -> Option<(String, Vec<u8>)> {
    package_parts(&package_native(&f.attachment.as_ref()?.data)?)
}
fn same_file(a: &Font, b: &Font) -> bool {
    match (&a.attachment, &b.attachment) {
        (Some(x), Some(y)) => x.data == y.data || file_of(a).is_some_and(|f| Some(f) == file_of(b)),
        _ => false,
    }
}
fn table_words(t: &Table) -> String {
    t.rows.iter().map(|r| row_words(r)).collect::<Vec<_>>().join("\n")
}
fn row_words(row: &[Vec<Paragraph>]) -> String {
    row.iter()
        .map(|c| c.iter().map(|p| words(p) + &p.extra.nested.as_deref().map(table_words).unwrap_or_default()).collect::<Vec<_>>().join("\n"))
        .collect::<Vec<_>>()
        .join("\t")
}
/// A text to compare with others: its characters, and how often its pairs
/// of characters fall into each of a few groups.
struct Gist {
    text: Vec<char>,
    pairs: [u16; 64],
}
impl Gist {
    fn new(text: &str) -> Self {
        let text: Vec<char> = text.chars().collect();
        let mut pairs = [0u16; 64];
        for p in text.windows(2) {
            let n = (p[0] as u32).wrapping_mul(31).wrapping_add(p[1] as u32).wrapping_mul(0x9E37_79B1) >> 26;
            pairs[n as usize] = pairs[n as usize].saturating_add(1);
        }
        Self { text, pairs }
    }
    /// How alike two texts are, 0 to 1.
    fn like(&self, other: &Gist) -> f32 {
        let (a, b) = (&self.text, &other.text);
        if a == b {
            return 1.;
        }
        let long = a.len().max(b.len()) as f32;
        let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
        let ends = (start + end) as f32 / long;
        // Short texts share pairs by chance, and pairs give 0.9 at most.
        if long < 12. || ends >= 0.9 {
            return ends.min(0.99);
        }
        let shared: u32 = self.pairs.iter().zip(&other.pairs).map(|(x, y)| *x.min(y) as u32).sum();
        ends.max(shared as f32 / long * 0.9).min(0.99)
    }
}
pub fn alike(a: &str, b: &str) -> f32 {
    Gist::new(a).like(&Gist::new(b))
}
fn gist(p: &Piece) -> Gist {
    match p.part {
        Part::Text(p) => Gist::new(note_tags::bare(&words(p))),
        Part::Table(t) => Gist::new(&table_words(t)),
        _ => Gist::new(""),
    }
}
/// How well a part now matches one that was: 0 if they can't be the same.
fn match_of(was: (&Piece, &Gist), now: (&Piece, &Gist)) -> f32 {
    match (was.0.part, now.0.part) {
        (Part::Text(_), Part::Text(_)) => match was.1.like(now.1) {
            1. if was.1.text.is_empty() => 0.6,
            1. => 1.,
            l if l > 0.4 => l * 0.8,
            _ => 0.,
        },
        (Part::Picture(a), Part::Picture(b)) => (a.data == b.data) as u8 as f32,
        (Part::File(a), Part::File(b)) => same_file(a, b) as u8 as f32,
        (Part::Table(_), Part::Table(_)) => 0.5 + 0.5 * was.1.like(now.1),
        _ => 0.,
    }
}
/// Which of what was each of what is now came from, keeping their order.
pub fn align(was: usize, now: usize, like: impl Fn(usize, usize) -> f32) -> Vec<Option<usize>> {
    let mut out = vec![None; now];
    let start = (0..was.min(now)).take_while(|i| like(*i, *i) == 1.).count();
    let end = (0..(was.min(now) - start)).take_while(|i| like(was - 1 - i, now - 1 - i) == 1.).count();
    (0..start).for_each(|i| out[i] = Some(i));
    (0..end).for_each(|i| out[now - 1 - i] = Some(was - 1 - i));
    let (n, m) = (was - start - end, now - start - end);
    if n == 0 || m == 0 {
        return out;
    }
    if n.saturating_mul(m) > 4_000_000 {
        // Too long to weigh every pair: take what is the same, in order.
        let mut from = start;
        for (j, slot) in out.iter_mut().enumerate().take(start + m).skip(start) {
            if let Some(i) = (from..(from + 200).min(start + n)).find(|i| like(*i, j) == 1.) {
                *slot = Some(i);
                from = i + 1;
            }
        }
        return out;
    }
    // Only the next row of scores is needed. Keep the chosen step for
    // reconstruction. Resolve ties in the original order: pair, skip, advance.
    let mut scores = vec![0f32; m + 1];
    let mut steps = vec![0u8; n * m];
    for i in (0..n).rev() {
        let mut diagonal = 0.;
        for j in (0..m).rev() {
            let l = like(start + i, start + j);
            let both = if l > 0. { l + diagonal } else { 0. };
            let below = scores[j];
            let best = both.max(below).max(scores[j + 1]);
            steps[i * m + j] = if l > 0. && best == both { 0 } else if best == below { 1 } else { 2 };
            scores[j] = best;
            diagonal = below;
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        match steps[i * m + j] {
            0 => {
                out[start + j] = Some(start + i);
                (i, j) = (i + 1, j + 1);
            }
            1 => i += 1,
            _ => j += 1,
        }
    }
    out
}

/// A page's versions in the file its section is in, and that file.
pub struct History {
    file: SectionFile,
    page: PageId,
    id: Guid,
    pub versions: Vec<PageVersion>,
}
impl History {
    /// The page with this GUID in section `at` of the notebook at `path`,
    /// whose sections have these names there.
    pub fn of(path: &Path, names: &[&str], at: usize, id: Guid, password: Option<&Password>) -> Option<Self> {
        let files = if crate::onenote::format(path) == Some("onetoc2") {
            let (groups, name) = section_paths(names).into_iter().nth(at)?;
            let file = groups.iter().fold(path.parent()?.to_path_buf(), |d, g| d.join(g)).join(name);
            Sources::of(&file, password).files
        } else {
            Sources::of(path, password).files
        };
        files.into_iter().find_map(|file| {
            let page = file.index()?.into_iter().find(|p| p.0 == id)?.1;
            let versions = file.versions(page);
            Some(Self { file, page, id, versions })
        })
    }
    /// The page as it was in one of its versions.
    pub fn page(&self, version: &PageVersion) -> Result<Page> {
        let mut page = crate::onenote::import_page(self.file.at_version(self.page, version)?, self.id)?;
        page.origin.clean = false;
        page.origin.replaced = true;
        Ok(page)
    }
}

struct Merge<'a> {
    w: PageWriter,
    objects: Objects,
    /// The marked objects of the page, by number.
    names: &'a [ExGuid],
    page: ExGuid,
    changed: bool,
}
/// Where an outline element is.
#[derive(Clone)]
struct Place {
    id: ExGuid,
    depth: i32,
}
impl Merge<'_> {
    fn touch(&mut self, id: ExGuid, author: ExGuid, now: u32) {
        if let Some(o) = self.objects.get_mut(&id) {
            o.set(prop::LAST_MODIFIED_TIME, Value::U32(now));
            if matches!(o.jcid, jcid::OUTLINE_ELEMENT | jcid::PAGE) {
                o.set(prop::AUTHOR_MOST_RECENT, Value::Object(author));
            }
        }
        self.changed = true;
    }
    fn edited(&mut self, id: ExGuid) {
        let (author, now) = (self.w.author, self.w.now);
        self.touch(id, author, now);
    }
    /// The objects made by the writer join the page's.
    fn take(&mut self) {
        let new = std::mem::take(&mut self.w.objects);
        self.objects.extend(new.into_iter().map(|o| (o.oid, o)));
    }
    /// The object a number stands for.
    fn named(&self, id: u32) -> Option<ExGuid> {
        if id & crate::onenote::PAGE_ITEM != 0 {
            let at = (id & !crate::onenote::PAGE_ITEM) as usize;
            return self.objects.get(&self.page)?.children(prop::ELEMENT_CHILD_NODES).get(at).copied();
        }
        self.names.get((id as usize).checked_sub(1)?).copied()
    }

    fn page(&mut self, was: &Page, now: &Page) -> Option<()> {
        use crate::onenote::area_origin;
        let ((old_title, old), (title, new)) = (page_body(was), page_body(now));
        if old_title != title {
            self.title(&title)?;
        }
        self.placed(was, now)?;
        // The page's main text, then its other text areas.
        let main = |b: &&Block| area_origin(b).is_none();
        let first = self.objects.get(&self.page)?.children(prop::ELEMENT_CHILD_NODES).iter().copied().find(|c| self.objects.get(c).is_some_and(|o| o.jcid == jcid::OUTLINE));
        let first = first.filter(|_| old.iter().any(|b| main(&b)));
        self.flow(&pieces(old.iter().filter(main)), &pieces(new.iter().filter(main)), first, None)?;
        let areas = |blocks: &'_ [Block]| -> Vec<((i32, i32), usize, usize)> {
            let mut out = vec![];
            let mut at = 0;
            for list in blocks.chunk_by(|a, b| area_origin(a) == area_origin(b)) {
                if let Some(origin) = area_origin(&list[0]) {
                    out.push((origin, at, at + list.len()));
                }
                at += list.len();
            }
            out
        };
        let (a, b) = (areas(old), areas(new));
        let said = |blocks: &[Block], r: &((i32, i32), usize, usize)| {
            blocks[r.1..r.2].iter().map(|b| if let Block::Para(p) = b { words(p) } else { String::new() }).collect::<Vec<_>>().join("\n")
        };
        let mut left: Vec<usize> = (0..a.len()).collect();
        let mut pairs = vec![None; b.len()];
        // Areas that stayed where they are, then those that moved.
        for (j, n) in b.iter().enumerate() {
            if let Some(k) = left.iter().position(|i| a[*i].0 == n.0) {
                pairs[j] = Some(left.remove(k));
            }
        }
        for (j, n) in b.iter().enumerate().filter(|x| pairs[x.0].is_none()).collect::<Vec<_>>() {
            let like = |i: usize| alike(&said(old, &a[i]), &said(new, n));
            let best = (0..left.len()).max_by(|x, y| like(left[*x]).total_cmp(&like(left[*y])));
            if let Some(k) = best.filter(|k| like(left[*k]) > 0.3) {
                pairs[j] = Some(left.remove(k));
            }
        }
        for (n, pair) in b.iter().zip(&pairs) {
            let now = pieces(&new[n.1..n.2]);
            let Some(i) = *pair else {
                self.flow(&[], &now, None, Some(n.0))?;
                continue;
            };
            let was = pieces(&old[a[i].1..a[i].2]);
            let home = self.outline_of(&was)?;
            if a[i].0 != n.0 {
                let o = self.objects.get_mut(&home)?;
                offsets(n.0).into_iter().for_each(|(p, v)| o.set(p, v));
                self.edited(home);
            }
            self.flow(&was, &now, Some(home), None)?;
        }
        for i in left {
            let was = pieces(&old[a[i].1..a[i].2]);
            let home = self.outline_of(&was)?;
            self.drop_item(home);
        }
        Some(())
    }
    fn drop_item(&mut self, id: ExGuid) {
        if let Some(o) = self.objects.get_mut(&self.page) {
            let list: Vec<ExGuid> = o.children(prop::ELEMENT_CHILD_NODES).iter().copied().filter(|c| *c != id).collect();
            if list.len() != o.children(prop::ELEMENT_CHILD_NODES).len() {
                o.set(prop::ELEMENT_CHILD_NODES, Value::Objects(list));
                self.changed = true;
            }
        }
    }
    fn add_item(&mut self, id: ExGuid, first: bool) {
        self.take();
        if let Some(o) = self.objects.get_mut(&self.page) {
            let mut list = o.children(prop::ELEMENT_CHILD_NODES).to_vec();
            list.insert(if first { 0 } else { list.len() }, id);
            o.set(prop::ELEMENT_CHILD_NODES, Value::Objects(list));
            self.changed = true;
        }
    }
    /// The page item that holds these parts.
    fn outline_of(&self, list: &[Piece]) -> Option<ExGuid> {
        let id = list.iter().find_map(|p| self.named(*p.ids.first()?))?;
        let owners = self.owners();
        let mut at = *owners.get(&id)?;
        while self.objects.get(&at)?.jcid != jcid::OUTLINE {
            at = *owners.get(&at)?;
        }
        Some(at)
    }
    /// What each object in the page's outlines is in.
    fn owners(&self) -> HashMap<ExGuid, ExGuid> {
        let mut out = HashMap::new();
        for o in self.objects.values().filter(|o| o.jcid & 0xffff_0000 == 0x0006_0000) {
            for list in [prop::ELEMENT_CHILD_NODES, prop::CONTENT_CHILD_NODES] {
                for c in o.children(list) {
                    out.insert(*c, o.oid);
                }
            }
        }
        out
    }
    fn title(&mut self, title: &str) -> Option<()> {
        // The first text of the page's title.
        let mut at = self.objects.get(&self.page)?.children(prop::STRUCTURE_ELEMENT_CHILD_NODES).first().copied();
        while let Some(o) = at.and_then(|id| self.objects.get(&id)) {
            if o.jcid == jcid::RICH_TEXT {
                break;
            }
            at = o.children(prop::ELEMENT_CHILD_NODES).first().or(o.children(prop::CONTENT_CHILD_NODES).first()).copied();
        }
        match at.filter(|id| self.objects.contains_key(id)) {
            Some(id) => {
                let o = self.objects.get_mut(&id)?;
                let mut new = text_props(title);
                new.extend(o.children(prop::TEXT_RUN_FORMATTING).last().map(|style| (prop::TEXT_RUN_FORMATTING, Value::Objects(vec![*style]))));
                o.take_text(&new);
                self.edited(id);
            }
            None => {
                let id = self.w.title(title);
                self.take();
                self.objects.get_mut(&self.page)?.set(prop::STRUCTURE_ELEMENT_CHILD_NODES, Value::Objects(vec![id]));
                self.changed = true;
            }
        }
        Some(())
    }
    /// The pictures placed freely on the page.
    fn placed(&mut self, was: &Page, now: &Page) -> Option<()> {
        fn list(page: &Page) -> Vec<(&crate::layout::Picture, (i32, i32), u32)> {
            let mut out = vec![];
            for b in &page.blocks {
                if let Block::Para(p) = b {
                    let mut ids = p.extra.note_placed.iter();
                    for pic in &p.extra.images {
                        if let Some(at) = pic.at {
                            out.push((pic, at, ids.next().copied().unwrap_or(0)));
                        }
                    }
                }
            }
            out
        }
        let mut old = list(was);
        for (pic, at, _) in list(now) {
            let far = |o: &(i32, i32)| (o.0 as i64 - at.0 as i64).abs() + (o.1 as i64 - at.1 as i64).abs();
            let found = (0..old.len()).filter(|i| old[*i].0.data == pic.data).min_by_key(|i| far(&old[*i].1));
            match found {
                Some(i) => {
                    let (before, from, id) = old.remove(i);
                    let id = self.named(id)?;
                    // A twip either way is only rounding.
                    if far(&from) > 2 {
                        let o = self.objects.get_mut(&id)?;
                        offsets(at).into_iter().for_each(|(p, v)| o.set(p, v));
                        self.edited(id);
                    }
                    self.resize(id, before, pic)?;
                }
                None => {
                    if let Some(id) = self.w.picture(pic) {
                        self.add_item(id, false);
                    }
                }
            }
        }
        for (_, _, id) in old {
            let id = self.named(id)?;
            self.drop_item(id);
        }
        Some(())
    }
    fn resize(&mut self, id: ExGuid, was: &crate::layout::Picture, now: &crate::layout::Picture) -> Option<()> {
        let o = self.objects.get_mut(&id)?;
        if o.jcid != jcid::IMAGE {
            // Drawings keep their strokes' size.
            return Some(());
        }
        let mut edited = false;
        if (was.width - now.width).abs() > 15 || (was.height - now.height).abs() > 15 {
            picture_size(now).into_iter().for_each(|(p, v)| o.set(p, v));
            edited = true;
        }
        if was.right != now.right && now.at.is_none() {
            if now.right {
                AT_RIGHT.into_iter().for_each(|(p, v)| o.set(p, v));
            } else {
                o.remove(prop::LAYOUT_ALIGNMENT_IN_PARENT);
                o.remove(prop::LAYOUT_ALIGNMENT_SELF);
            }
            edited = true;
        }
        if edited {
            self.edited(id);
        }
        Some(())
    }

    // ----- A run of paragraphs --------------------------------------------

    /// Changes the outline elements of an outline or a table's cell. `home`
    /// is where new ones go when nothing is there to go by; without one, a
    /// new outline is made, `at` its place for a text area.
    fn flow(&mut self, was: &[Piece], now: &[Piece], home: Option<ExGuid>, at: Option<(i32, i32)>) -> Option<()> {
        // The editor ends with an empty line of its own.
        let blank = |p: &Piece| matches!(p.part, Part::Text(p) if words(p).is_empty());
        let mut now = now;
        if now.len() > was.len() && now.last().is_some_and(blank) && !was.last().is_some_and(blank) && at.is_none() {
            now = &now[..now.len() - 1];
        }
        let (a, b): (Vec<Gist>, Vec<Gist>) = (was.iter().map(gist).collect(), now.iter().map(gist).collect());
        let pairs = align(was.len(), now.len(), |i, j| match_of((&was[i], &a[i]), (&now[j], &b[j])));
        let owners = self.owners();
        // Each part that was: its object, the outline element it is in and
        // the outline or cell that is in.
        let mut places = vec![];
        for p in was {
            let ids: Vec<ExGuid> = p.ids.iter().filter_map(|id| self.named(*id)).collect();
            let element = ids.first().and_then(|id| owners.get(id)).copied().filter(|id| *id != self.page);
            let mut top = element;
            while let Some(id) = top {
                if matches!(self.objects.get(&id)?.jcid, jcid::OUTLINE | jcid::TABLE_CELL) {
                    break;
                }
                top = owners.get(&id).copied();
            }
            places.push((ids, element, top));
        }
        // Contents first.
        for (j, pair) in pairs.iter().enumerate() {
            if let Some(i) = *pair {
                let id = *places[i].0.first()?;
                self.contents(id, places[i].1, &was[i], &now[j])?;
            }
        }
        let mut kept = vec![false; was.len()];
        for &i in pairs.iter().flatten() {
            kept[i] = true;
        }
        let gone: Vec<usize> = (0..was.len()).filter(|&i| !kept[i]).collect();
        let moved = pairs.iter().enumerate().any(|(j, i)| i.is_none_or(|i| was[i].depth != now[j].depth));
        if gone.is_empty() && !moved {
            return Some(());
        }
        self.changed = true;
        // What is gone: page items at once, others with their element.
        let mut dropped = HashSet::new();
        for i in gone {
            let (ids, element, _) = &places[i];
            if ids.is_empty() {
                // It can't be told what it was.
                return None;
            }
            match element {
                None => ids.iter().for_each(|id| self.drop_item(*id)),
                Some(e) => {
                    let o = self.objects.get_mut(e)?;
                    let rest: Vec<ExGuid> = o.children(prop::CONTENT_CHILD_NODES).iter().copied().filter(|c| !ids.contains(c)).collect();
                    if rest.is_empty() {
                        dropped.insert(*e);
                    }
                    o.set(prop::CONTENT_CHILD_NODES, Value::Objects(rest));
                }
            }
        }
        // The elements in their new order, by the outline they are in.
        let first = places.iter().find_map(|p| p.2).or(home);
        let mut lists: Vec<(ExGuid, Vec<Place>)> = vec![];
        for t in places.iter().filter_map(|p| p.2).chain(home) {
            if !lists.iter().any(|l| l.0 == t) {
                lists.push((t, vec![]));
            }
        }
        let olds: Vec<Vec<Place>> = lists.iter().map(|l| self.elements(l.0)).collect();
        let mut into = first;
        let mut fresh: Vec<Place> = vec![];
        for (j, pair) in pairs.iter().enumerate() {
            let place = match *pair {
                Some(i) => {
                    // An item of the page itself stays where it is.
                    let (Some(element), Some(top)) = (places[i].1, places[i].2) else { continue };
                    into = Some(top);
                    let old = olds.iter().flatten().find(|p| p.id == element)?;
                    Place { id: element, depth: old.depth + now[j].depth - was[i].depth }
                }
                None => {
                    let Some((id, list)) = self.w.part(now[j].part) else { continue };
                    let id = self.w.wrap(id, list, vec![]);
                    self.take();
                    Place { id, depth: now[j].depth }
                }
            };
            let list = match into {
                Some(t) => &mut lists.iter_mut().find(|l| l.0 == t)?.1,
                None => &mut fresh,
            };
            if !list.iter().any(|p| p.id == place.id) {
                list.push(place);
            }
        }
        if !fresh.is_empty() {
            let id = self.w.outline(vec![], false, at);
            self.add_item(id, at.is_none());
            self.nest(id, fresh, false)?;
        }
        for ((top, mut list), old) in lists.into_iter().zip(olds) {
            // Elements with nothing Wordpad++ shows stay after the one they
            // followed.
            let mut above = None;
            for p in &old {
                if !list.iter().any(|n| n.id == p.id) && !dropped.contains(&p.id) {
                    let at = above.and_then(|a| list.iter().position(|n| n.id == a)).map_or(0, |i| i + 1);
                    list.insert(at, p.clone());
                }
                above = Some(p.id);
            }
            if list.is_empty() {
                // An outline or cell always has a line.
                let style = self.w.paragraph_style("p", None);
                let line = self.w.rich_text(&[], style, false);
                let id = self.w.element(vec![line], vec![], None);
                self.take();
                list.push(Place { id, depth: 0 });
            }
            let groups = self.has_groups(top);
            self.nest(top, list, groups)?;
        }
        Some(())
    }
    /// The outline elements in an outline or cell, in reading order.
    fn elements(&self, top: ExGuid) -> Vec<Place> {
        fn walk(m: &Merge, id: ExGuid, depth: i32, out: &mut Vec<Place>) {
            let Some(o) = m.objects.get(&id).filter(|_| depth < 200) else { return };
            for c in o.children(prop::ELEMENT_CHILD_NODES) {
                match m.objects.get(c).map(|o| o.jcid) {
                    Some(jcid::OUTLINE_GROUP) => walk(m, *c, depth + 1, out),
                    Some(_) => {
                        out.push(Place { id: *c, depth });
                        walk(m, *c, depth + 1, out);
                    }
                    None => {}
                }
            }
        }
        let mut out = vec![];
        walk(self, top, 0, &mut out);
        out
    }
    fn has_groups(&self, top: ExGuid) -> bool {
        let mut at: Vec<ExGuid> = vec![top];
        let mut budget = 100_000;
        while let Some(id) = at.pop() {
            let Some(o) = self.objects.get(&id) else { continue };
            if o.jcid == jcid::OUTLINE_GROUP {
                return true;
            }
            budget -= 1;
            if budget == 0 {
                return false;
            }
            at.extend(o.children(prop::ELEMENT_CHILD_NODES));
        }
        false
    }
    /// Puts elements into an outline or cell, each under the last one less
    /// deep. With `groups`, ones deeper than that by more than a level go
    /// into groups, as OneNote indents them.
    fn nest(&mut self, top: ExGuid, list: Vec<Place>, groups: bool) -> Option<()> {
        let mut children: HashMap<ExGuid, Vec<ExGuid>> = HashMap::new();
        children.insert(top, vec![]);
        let mut open: Vec<(i32, ExGuid)> = vec![];
        for p in &list {
            children.entry(p.id).or_default();
            while open.last().is_some_and(|o| o.0 >= p.depth) {
                open.pop();
            }
            if groups {
                while open.last().map_or(0, |o| o.0 + 1) < p.depth {
                    let depth = open.last().map_or(0, |o| o.0 + 1);
                    let group = self.w.add(jcid::OUTLINE_GROUP, vec![(prop::LAST_MODIFIED_TIME, Value::U32(self.w.now)), (prop::CHILD_LEVEL, Value::U8(1))]);
                    let parent = open.last().map_or(top, |o| o.1);
                    children.get_mut(&parent)?.push(group);
                    children.insert(group, vec![]);
                    open.push((depth, group));
                }
            }
            let parent = open.last().map_or(top, |o| o.1);
            children.get_mut(&parent)?.push(p.id);
            open.push((p.depth, p.id));
        }
        self.take();
        for (id, list) in children {
            let o = self.objects.get_mut(&id)?;
            if o.children(prop::ELEMENT_CHILD_NODES) == list {
                continue;
            }
            if list.is_empty() {
                o.remove(prop::ELEMENT_CHILD_NODES);
            } else {
                o.set(prop::ELEMENT_CHILD_NODES, Value::Objects(list));
            }
            self.edited(id);
        }
        Some(())
    }

    // ----- One part -------------------------------------------------------

    fn contents(&mut self, id: ExGuid, element: Option<ExGuid>, was: &Piece, now: &Piece) -> Option<()> {
        match (was.part, now.part) {
            (Part::Text(a), Part::Text(b)) => self.text(id, element, a, b),
            (Part::Picture(a), Part::Picture(b)) => self.resize(id, a, b),
            (Part::Table(a), Part::Table(b)) => self.table(id, element, a, b),
            _ => Some(()),
        }
    }
    fn text(&mut self, id: ExGuid, element: Option<ExGuid>, was: &Paragraph, now: &Paragraph) -> Option<()> {
        // A paragraph read from anything else isn't changed this way.
        let same = looks(was) == looks(now);
        let is_text = self.objects.get(&id)?.jcid == jcid::RICH_TEXT;
        if !is_text {
            return same.then_some(());
        }
        let mut edited = false;
        if !same {
            // Which symbols in front are the tags it has.
            let had: Vec<char> = self.objects[&id].tags().iter().filter_map(|t| self.symbol(t)).collect();
            let (tags, runs) = note_tags::take(&now.runs, &had);
            let (_, before) = note_tags::take(&was.runs, &had);
            let plain = |runs: Vec<(Font, String)>| looks(&Paragraph { runs, ..Default::default() });
            if plain(before) != plain(runs.clone()) {
                let new = self.w.plain_text(&runs, ExGuid::NIL, false);
                let at = self.w.objects.iter().position(|o| o.oid == new)?;
                let new = self.w.objects.remove(at);
                self.take();
                self.objects.get_mut(&id)?.take_text(&new.props);
                edited = true;
            }
            if tags != had {
                self.set_tags(id, &tags)?;
                edited = true;
            }
        }
        let (a, b) = (&was.layout, &now.layout);
        let spacing = |x: i32, y: i32| (x - y).abs() > 10;
        if a.align.max(1) != b.align.max(1) || spacing(a.before, b.before) || spacing(a.after, b.after) {
            // The paragraph's style with its new layout; its name and font
            // stay.
            let style = self.objects[&id].children(prop::PARAGRAPH_STYLE).first().copied();
            let mut style = style.and_then(|s| self.objects.get(&s)).cloned().unwrap_or(Object { oid: ExGuid::NIL, jcid: jcid::PARAGRAPH_STYLE, props: vec![], file: None });
            style.oid = self.w.ids.next();
            let o = self.objects.get_mut(&id)?;
            for (p, v) in paragraph_props(b) {
                // The text's own value would win over its style's.
                if o.get(p).is_some() {
                    o.set(p, v.clone());
                }
                style.set(p, v);
            }
            o.set(prop::PARAGRAPH_STYLE, Value::Object(style.oid));
            self.objects.insert(style.oid, style);
            edited = true;
        }
        if edited {
            self.edited(id);
        }
        if a.list != b.list || b.list > 1 && a.list_start.max(1) != b.list_start.max(1) {
            let list = (b.list > 0).then(|| self.w.list(b.list, b.list_start));
            self.take();
            let o = self.objects.get_mut(&element?)?;
            match list {
                Some(l) => o.set(prop::LIST_NODES, Value::Objects(vec![l])),
                None => o.remove(prop::LIST_NODES),
            }
            edited = true;
        }
        if let Some(e) = element.filter(|_| edited) {
            self.edited(e);
        }
        Some(())
    }
    /// The symbol a tag shows as.
    fn symbol(&self, tag: &[(u32, Value)]) -> Option<char> {
        symbol_of(&self.objects, tag)
    }
    /// Gives an object these tags. Those it has keep their kind and name.
    fn set_tags(&mut self, id: ExGuid, symbols: &[char]) -> Option<()> {
        let mut old = self.objects.get(&id)?.tags().to_vec();
        let mut new = vec![];
        for c in symbols {
            let at = old.iter().position(|t| self.symbol(t) == Some(*c)).or_else(|| old.iter().position(|t| self.symbol(t).is_some_and(|o| note_tags::same(o, *c))));
            let Some(at) = at else {
                new.extend(self.w.tag(*c));
                continue;
            };
            let mut tag = old.remove(at);
            if self.symbol(&tag) != Some(*c) {
                let done = *c == note_tags::DONE;
                tag.retain(|p| p.0 != prop::TAG_COMPLETED);
                if done {
                    let at = tag.iter().position(|p| p.0 == prop::ITEM_STATUS).unwrap_or(tag.len());
                    tag.insert(at, (prop::TAG_COMPLETED, Value::U32(self.w.now)));
                }
                for p in &mut tag {
                    if let (prop::ITEM_STATUS, Value::U16(s)) = p {
                        p.1 = Value::U16(*s & !1 | done as u16);
                    }
                }
            }
            new.push(tag);
        }
        // Tags without a symbol only color the text; they stay.
        new.extend(old.into_iter().filter(|t| self.symbol(t).is_none()));
        self.take();
        let o = self.objects.get_mut(&id)?;
        if new.is_empty() {
            o.remove(prop::NOTE_TAGS);
        } else {
            o.set(prop::NOTE_TAGS, Value::Sets(prop::NOTE_TAG, new));
        }
        Some(())
    }
    fn table(&mut self, id: ExGuid, element: Option<ExGuid>, was: &Table, now: &Table) -> Option<()> {
        let rows = self.objects.get(&id)?.children(prop::ELEMENT_CHILD_NODES).to_vec();
        let columns = |t: &Table| t.rows.iter().map(Vec::len).max().unwrap_or(0);
        let cells = |m: &Self, row: &ExGuid| m.objects.get(row).map_or(vec![], |o| o.children(prop::ELEMENT_CHILD_NODES).to_vec());
        let whole = rows.len() == was.rows.len() && rows.iter().zip(&was.rows).all(|(r, w)| cells(self, r).len() == w.len());
        if !whole || columns(was) != columns(now) {
            // Other columns: a new table in its place.
            if table_words(was) == table_words(now) && was.rows.len() == now.rows.len() && columns(was) == columns(now) {
                return Some(());
            }
            let new = self.w.table(now);
            self.take();
            let tags = self.objects.get(&id)?.get(prop::NOTE_TAGS).cloned();
            if let Some(tags) = tags {
                self.objects.get_mut(&new)?.set(prop::NOTE_TAGS, tags);
            }
            let o = self.objects.get_mut(&element?)?;
            let list = o.children(prop::CONTENT_CHILD_NODES).iter().map(|c| if *c == id { new } else { *c }).collect();
            o.set(prop::CONTENT_CHILD_NODES, Value::Objects(list));
            self.edited(element?);
            return Some(());
        }
        let count = columns(now);
        let widths = column_widths(now, count);
        let (a, b): (Vec<String>, Vec<String>) = (was.rows.iter().map(|r| row_words(r)).collect(), now.rows.iter().map(|r| row_words(r)).collect());
        let pairs = if a.len() == b.len() {
            // Rows change places by their text; the same number of them is
            // taken to be the same rows, unless they match better otherwise.
            let own = align(a.len(), b.len(), |i, j| alike(&a[i], &b[j]));
            if own.iter().flatten().count() == a.len() { own } else { (0..a.len()).map(Some).collect() }
        } else {
            align(a.len(), b.len(), |i, j| match alike(&a[i], &b[j]) {
                l if l > 0.3 => l,
                _ => 0.,
            })
        };
        let mut list = vec![];
        for (j, pair) in pairs.iter().enumerate() {
            let Some(i) = *pair else {
                list.push(self.w.row(&now.rows[j], &widths));
                self.take();
                continue;
            };
            for (k, cell) in cells(self, &rows[i]).into_iter().enumerate() {
                let blank = vec![];
                let (old, new) = (&was.rows[i][k], now.rows[j].get(k).unwrap_or(&blank));
                let (mut from, mut to) = (vec![], vec![]);
                old.iter().for_each(|p| paragraph_pieces(p, &mut from));
                new.iter().for_each(|p| paragraph_pieces(p, &mut to));
                self.flow(&from, &to, Some(cell), None)?;
                let fill = |c: &[Paragraph]| c.first().and_then(|p| p.layout.cell_fill);
                if fill(old) != fill(new) {
                    let o = self.objects.get_mut(&cell)?;
                    match fill(new) {
                        Some(f) => o.set(prop::CELL_BACKGROUND, Value::U32(colorref(Some(f)))),
                        None => o.remove(prop::CELL_BACKGROUND),
                    }
                    self.edited(cell);
                }
            }
            list.push(rows[i]);
        }
        let wider = was.widths.len() == count && now.widths.len() == count && was.widths.iter().zip(&now.widths).any(|(a, b)| a.abs_diff(*b) > 40);
        if list != rows || wider {
            let o = self.objects.get_mut(&id)?;
            o.set(prop::ROW_COUNT, Value::U32(list.len() as u32));
            o.set(prop::ELEMENT_CHILD_NODES, Value::Objects(list));
            if wider {
                o.set(prop::COLUMN_WIDTHS, width_bytes(&widths));
            }
            self.edited(id);
        }
        Some(())
    }
}

impl Object {
    fn tags(&self) -> &[Vec<(u32, Value)>] {
        match self.get(prop::NOTE_TAGS) {
            Some(Value::Sets(_, l)) => l,
            _ => &[],
        }
    }
}

/// Replaces the tags of the objects that get a number by one that says the
/// number and their symbols, for `onenote::import_marked`.
fn label(objects: &mut Objects, number: impl Fn(&ExGuid) -> Option<usize>) {
    let mut w = PageWriter { ids: Ids::new(), objects: vec![], files: vec![], author: ExGuid::NIL, styles: HashMap::new(), now: 0 };
    let mut found = vec![];
    for o in objects.values() {
        let Some(n) = number(&o.oid) else { continue };
        let symbols: String = o.tags().iter().filter_map(|t| symbol_of(objects, t)).collect();
        let definition = w.definition(0, &format!("{}{n} {symbols}", crate::onenote::MARK), 0);
        found.push((o.oid, vec![(prop::TAG_DEFINITION, Value::Object(definition)), (prop::TAG_CREATED, Value::U32(0)), (prop::ITEM_STATUS, Value::U16(0))]));
    }
    for (id, tag) in found {
        if let Some(o) = objects.get_mut(&id) {
            o.set(prop::NOTE_TAGS, Value::Sets(prop::NOTE_TAG, vec![tag]));
        }
    }
    objects.extend(w.objects.into_iter().map(|o| (o.oid, o)));
}
/// The symbol a tag shows as.
fn symbol_of(objects: &Objects, tag: &[(u32, Value)]) -> Option<char> {
    let value = |id: u32| tag.iter().find(|p| p.0 == id).map(|p| &p.1);
    let Value::Object(definition) = value(prop::TAG_DEFINITION)? else { return None };
    let Value::U16(shape) = objects.get(definition)?.get(prop::TAG_SHAPE)? else { return None };
    let done = matches!(value(prop::ITEM_STATUS), Some(Value::U16(s)) if s & 1 == 1);
    note_tags::symbol(*shape, done)
}

/// Every object reached from these, them included.
fn reachable(objects: &Objects, from: impl IntoIterator<Item = ExGuid>) -> Vec<ExGuid> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    let mut next: Vec<ExGuid> = from.into_iter().collect();
    while let Some(id) = next.pop() {
        let Some(o) = objects.get(&id).filter(|_| seen.insert(id)) else { continue };
        out.push(id);
        each_object(&o.props, &mut |e| next.push(*e));
    }
    out
}
/// The objects a property set refers to, not object spaces or contexts.
fn each_object(props: &[(u32, Value)], f: &mut impl FnMut(&ExGuid)) {
    for (_, v) in props {
        match v {
            Value::Object(e) => f(e),
            Value::Objects(l) => l.iter().for_each(&mut *f),
            Value::Sets(_, l) => l.iter().for_each(|p| each_object(p, f)),
            Value::Set(p) => each_object(p, f),
            _ => {}
        }
    }
}
fn ordered(objects: &Objects, roots: &HashMap<u32, ExGuid>) -> Vec<Object> {
    let mut from: Vec<_> = roots.iter().collect();
    from.sort();
    reachable(objects, from.into_iter().map(|r| *r.1)).iter().map(|id| objects[id].clone()).collect()
}
fn root_list(roots: &HashMap<u32, ExGuid>) -> Vec<(ExGuid, u32)> {
    let mut list: Vec<_> = roots.iter().map(|(role, id)| (*id, *role)).collect();
    list.sort_by_key(|r| r.1);
    list
}
impl PartialOrd for ExGuid {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for ExGuid {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.guid, self.n).cmp(&(other.guid, other.n))
    }
}

fn tree(lists: &Lists, src: &[u8], first: (usize, usize), depth: usize) -> Option<Vec<Raw>> {
    if depth > 8 {
        return None;
    }
    lists
        .nodes(first)?
        .into_iter()
        .map(|n| {
            let target = match (n.kind, n.target) {
                (1, t) => Target::Data(t.map(|(at, len)| Blob::At(at..at + len))),
                (2, Some(t)) => Target::List(tree(lists, src, t, depth + 1)?),
                (2, None) => Target::List(vec![]),
                _ => Target::None,
            };
            Some(Raw { id: n.id as u16, target, body: src.get(n.body)?.to_vec() })
        })
        .collect()
}
fn expand(compact: u32, table: &HashMap<u32, Guid>) -> Option<ExGuid> {
    if compact == 0 {
        return Some(ExGuid::NIL);
    }
    Some(ExGuid { guid: *table.get(&(compact >> 8))?, n: compact & 0xff })
}
fn utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}
fn string_at(b: &[u8], at: usize) -> Option<(String, usize)> {
    let units = crypt::u32_at(b, at)? as usize;
    let end = (at + 4).checked_add(units.checked_mul(2)?)?;
    Some((utf16(b.get(at + 4..end)?), end))
}

/// The ID streams at the start of a stored property set: object, object
/// space and context IDs, and where they end.
fn streams(d: &[u8]) -> Option<([Vec<u32>; 3], usize)> {
    let mut out: [Vec<u32>; 3] = Default::default();
    let mut at = 0;
    for i in 0..3 {
        let head = crypt::u32_at(d, at)?;
        let count = (head & 0xff_ffff) as usize;
        for k in 0..count {
            out[i].push(crypt::u32_at(d, at + 4 + 4 * k)?);
        }
        at += 4 + 4 * count;
        if if i == 0 { head >> 31 == 1 } else { head >> 30 & 1 == 0 } {
            break;
        }
    }
    Some((out, at))
}
/// Where a stored property set's readable start and the set itself end.
fn set_size(d: &[u8]) -> Option<(usize, usize)> {
    let (_, clear) = streams(d)?;
    let mut at = clear;
    let nil = |_: usize| Some(ExGuid::NIL);
    read_set(d, &mut at, &mut { nil }, 0)?;
    Some((clear, at))
}
fn parse_set(d: &[u8], table: &HashMap<u32, Guid>) -> Option<Vec<(u32, Value)>> {
    let (ids, mut at) = streams(d)?;
    let mut lists = ids.map(|l| l.into_iter());
    let mut next = |stream: usize| expand(lists[stream].next()?, table);
    read_set(d, &mut at, &mut next, 0)
}
/// Reads a property set ([MS-ONESTORE] 2.6.7). `next` hands out the IDs of
/// a stream in order.
fn read_set(d: &[u8], at: &mut usize, next: &mut impl FnMut(usize) -> Option<ExGuid>, depth: usize) -> Option<Vec<(u32, Value)>> {
    if depth > 16 {
        return None;
    }
    let mut take = |n: usize| {
        let b = d.get(*at..at.checked_add(n)?)?;
        *at += n;
        Some(b)
    };
    let count = u16::from_le_bytes(take(2)?.try_into().ok()?) as usize;
    let ids: Vec<u32> = take(4 * count)?.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    let mut out = vec![];
    for id in ids {
        let mut take = |n: usize| {
            let b = d.get(*at..at.checked_add(n)?)?;
            *at += n;
            Some(b)
        };
        let kind = id >> 26 & 0x1f;
        let value = match kind {
            1 => Value::Nothing,
            2 => Value::Bool(id >> 31 == 1),
            3 => Value::U8(take(1)?[0]),
            4 => Value::U16(u16::from_le_bytes(take(2)?.try_into().ok()?)),
            5 => Value::U32(u32::from_le_bytes(take(4)?.try_into().ok()?)),
            6 => Value::U64(u64::from_le_bytes(take(8)?.try_into().ok()?)),
            7 => {
                let n = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
                Value::Bytes(take(n)?.to_vec())
            }
            8 => Value::Object(next(0)?),
            10 => Value::Space(next(1)?),
            12 => Value::Context(next(2)?),
            9 | 11 | 13 => {
                let n = u32::from_le_bytes(take(4)?.try_into().ok()?);
                let stream = (kind as usize - 9) / 2;
                let list = (0..n).map(|_| next(stream)).collect::<Option<Vec<_>>>()?;
                [Value::Objects, Value::Spaces, Value::Contexts][stream](list)
            }
            16 => {
                let n = u32::from_le_bytes(take(4)?.try_into().ok()?);
                let item = if n > 0 { u32::from_le_bytes(take(4)?.try_into().ok()?) } else { 0 };
                Value::Sets(item, (0..n).map(|_| read_set(d, at, next, depth + 1)).collect::<Option<_>>()?)
            }
            17 => Value::Set(read_set(d, at, next, depth + 1)?),
            _ => return None,
        };
        // The top bit of a true or false property is its value.
        out.push((if kind == 2 { id & 0x7fff_ffff } else { id }, value));
    }
    Some(out)
}
