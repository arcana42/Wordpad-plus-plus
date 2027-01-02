//! Writing OneNote 2016 files: sections (.one), notebooks (a folder with a
//! table of contents, .onetoc2, beside the section files) and notebook
//! packages (.onepkg).
//!
//! The files follow [MS-ONESTORE] (the revision store) and [MS-ONE] (the
//! objects in it) in the form desktop OneNote writes: one object space for
//! the section and one per page, each with a single revision whose objects
//! sit in an object group with its own global ID table. Pictures go in the
//! file data store. Pages keep their text, formatting, links, lists,
//! indents, tables and pictures.
use std::collections::HashMap;
use std::path::Path;

use md5::Digest;

use crate::crypt::{Note, Password};
use crate::files::Result;
use crate::note_tags;
use crate::odt::{Block, Font, Paragraph, Table};
use crate::onenote::{Page, Section, Seen};
use crate::swap::Holds;
pub use merge::{History, SectionFile, SeenPages, Sources};

// ----- Revision store ---------------------------------------------------------

const SECTION_FILE: &str = "7B5C52E4-D88C-4DA7-AEB1-5378D02996D3";
const TOC_FILE: &str = "43FF2FA1-EFD9-4C76-9EE2-10EA5722765F";
const FILE_FORMAT: &str = "109ADD3F-911B-49F5-A5D0-1791EDC8AED8";
const STORE_HEADER: &str = "BDE316E7-2665-4511-A4C4-8D4D0B7A9EAC";
const STORE_FOOTER: &str = "71FBA722-0F79-4A0B-BB13-899256426B24";

pub type Guid = [u8; 16];

fn guid(text: &str) -> Guid {
    uuid::Uuid::parse_str(text).unwrap().to_bytes_le()
}
fn new_guid() -> Guid {
    uuid::Uuid::new_v4().to_bytes_le()
}
fn guid_text(g: &Guid) -> String {
    format!("{{{}}}", uuid::Uuid::from_bytes_le(*g).hyphenated().to_string().to_uppercase())
}

/// An extended GUID: a GUID and a number.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct ExGuid {
    guid: Guid,
    n: u32,
}
impl ExGuid {
    const NIL: ExGuid = ExGuid { guid: [0; 16], n: 0 };
    fn bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.guid);
        out.extend_from_slice(&self.n.to_le_bytes());
    }
}

/// Hands out object IDs: a GUID with numbers 1 to 200, then a new GUID.
struct Ids {
    guid: Guid,
    n: u32,
}
impl Ids {
    fn new() -> Self {
        Self { guid: new_guid(), n: 0 }
    }
    fn next(&mut self) -> ExGuid {
        if self.n >= 200 {
            self.guid = new_guid();
            self.n = 0;
        }
        self.n += 1;
        ExGuid { guid: self.guid, n: self.n }
    }
}

#[derive(Clone, Copy)]
struct Ref {
    stp: u64,
    cb: u32,
}
const NIL_REF: Ref = Ref { stp: u64::MAX, cb: 0 };
const ZERO_REF: Ref = Ref { stp: 0, cb: 0 };

/// A file node. `list` marks a reference to a file node list.
struct Node {
    id: u16,
    target: Option<Ref>,
    list: bool,
    body: Vec<u8>,
}
fn node(id: u16, body: Vec<u8>) -> Node {
    Node { id, target: None, list: false, body }
}
fn data_node(id: u16, target: Ref, body: Vec<u8>) -> Node {
    Node { id, target: Some(target), list: false, body }
}
fn list_node(id: u16, target: Ref, body: Vec<u8>) -> Node {
    Node { id, target: Some(target), list: true, body }
}

/// Who a file is: its own GUID and, for a file in a notebook, the table of
/// contents beside it (its ancestor) and the CRC of its file name. OneNote
/// gives notebook sections without them new identities, and then rebuilds
/// the table of contents from the folder, losing its order.
struct FileId {
    file: Guid,
    ancestor: Guid,
    name_crc: u32,
}
impl FileId {
    /// Gives a file this identity.
    fn put(&self, data: &mut [u8]) {
        data[FILE_GUID].copy_from_slice(&self.file);
        data[ANCESTOR].copy_from_slice(&self.ancestor);
        data[NAME_CRC].copy_from_slice(&self.name_crc.to_le_bytes());
    }
    fn new(file: Guid) -> Self {
        Self { file, ancestor: [0; 16], name_crc: 0 }
    }
    /// A section named `name` (with its extension) in the folder of the
    /// table of contents `toc`.
    fn in_notebook(file: Guid, toc: Guid, name: &str) -> Self {
        Self { file, ancestor: toc, name_crc: name_crc(name) }
    }
}
fn name_crc(name: &str) -> u32 {
    let mut bytes: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    bytes.extend_from_slice(&[0, 0]);
    crc32fast::hash(&bytes)
}

/// The bytes of a revision store file, written front to back. Lists are
/// written after the data they point to; the header goes in last.
struct Store {
    /// Encrypts the property sets and files of a protected section.
    note: Option<Note>,
    buf: Vec<u8>,
    next_list: u32,
    transactions: Vec<(u32, u32)>,
    /// A table of contents, which has checksums of its own.
    toc: bool,
}
impl Store {
    fn new() -> Self {
        Self {
            note: None,
            buf: vec![0; 1024],
            next_list: 0x10,
            transactions: vec![],
            toc: false,
        }
    }
    fn align(&mut self) {
        while !self.buf.len().is_multiple_of(8) {
            self.buf.push(0);
        }
    }
    fn blob(&mut self, data: &[u8]) -> Ref {
        self.align();
        let stp = self.buf.len() as u64;
        self.buf.extend_from_slice(data);
        Ref { stp, cb: data.len() as u32 }
    }
    /// A file node list in one fragment.
    fn list(&mut self, nodes: &[Node]) -> Ref {
        let id = self.next_list;
        self.next_list += 1;
        self.align();
        let start = self.buf.len();
        let b = &mut self.buf;
        b.extend_from_slice(&0xA4567AB1F5F7F4C4u64.to_le_bytes());
        b.extend_from_slice(&id.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        for n in nodes {
            let base: u32 = match (n.target, n.list) {
                (None, _) => 0,
                (Some(_), false) => 1,
                (Some(_), true) => 2,
            };
            let size = 4 + if base > 0 { 12 } else { 0 } + n.body.len() as u32;
            debug_assert!(size < 0x2000);
            // Uncompressed references: an 8-byte offset and a 4-byte size.
            // The last bit means nothing. OneNote always sets it.
            let header = (n.id as u32 & 0x3FF) | (size << 10) | (base << 27) | (self.toc as u32) << 31;
            b.extend_from_slice(&header.to_le_bytes());
            if let Some(r) = n.target {
                b.extend_from_slice(&r.stp.to_le_bytes());
                b.extend_from_slice(&r.cb.to_le_bytes());
            }
            b.extend_from_slice(&n.body);
        }
        b.extend_from_slice(&NIL_REF.stp.to_le_bytes());
        b.extend_from_slice(&NIL_REF.cb.to_le_bytes());
        b.extend_from_slice(&0x8BC215C38233BA4Bu64.to_le_bytes());
        self.transactions.push((id, nodes.len() as u32));
        Ref {
            stp: start as u64,
            cb: (self.buf.len() - start) as u32,
        }
    }
    /// The transaction log: every list with its node count.
    fn log(&mut self) -> (Ref, u64) {
        // One transaction: every list with its node count, then a sentinel
        // holding the CRC of the log up to it.
        let mut log = vec![];
        for (id, count) in &self.transactions {
            log.extend_from_slice(&id.to_le_bytes());
            log.extend_from_slice(&count.to_le_bytes());
        }
        // With the wrong one OneNote takes a table of contents for damaged:
        // it doesn't find the notebook, and removes the file.
        let crc = if self.toc { mso_crc32(&log) } else { crc32fast::hash(&log) };
        log.extend_from_slice(&1u32.to_le_bytes());
        log.extend_from_slice(&crc.to_le_bytes());
        log.extend_from_slice(&NIL_REF.stp.to_le_bytes());
        log.extend_from_slice(&NIL_REF.cb.to_le_bytes());
        let tlog = self.blob(&log);
        self.align();
        let length = self.buf.len() as u64;
        (tlog, length)
    }
    /// Writes the transaction log and the header.
    fn finish(mut self, file_type: &str, version: u32, root: Ref, id: &FileId) -> Vec<u8> {
        let (tlog, length) = self.log();
        let mut h = Vec::with_capacity(1024);
        let fcr = |h: &mut Vec<u8>, r: Ref| {
            h.extend_from_slice(&r.stp.to_le_bytes());
            h.extend_from_slice(&r.cb.to_le_bytes());
        };
        h.extend_from_slice(&guid(file_type));
        h.extend_from_slice(&id.file);
        h.extend_from_slice(&[0; 16]);
        h.extend_from_slice(&guid(FILE_FORMAT));
        for _ in 0..4 {
            h.extend_from_slice(&version.to_le_bytes());
        }
        h.extend_from_slice(&[0; 8]); // legacy free chunk list: zero
        h.extend_from_slice(&u32::MAX.to_le_bytes()); // legacy transaction log: nil
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&1u32.to_le_bytes()); // transactions in the log
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&0u64.to_le_bytes());
        h.extend_from_slice(&u32::MAX.to_le_bytes()); // legacy root list: nil
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&[0; 4]); // flags
        h.extend_from_slice(&id.ancestor);
        h.extend_from_slice(&id.name_crc.to_le_bytes());
        fcr(&mut h, NIL_REF); // hashed chunk list
        fcr(&mut h, tlog);
        fcr(&mut h, root);
        fcr(&mut h, NIL_REF); // free chunk list
        h.extend_from_slice(&length.to_le_bytes());
        h.extend_from_slice(&0u64.to_le_bytes());
        h.extend_from_slice(&new_guid());
        h.extend_from_slice(&1u64.to_le_bytes());
        h.extend_from_slice(&new_guid());
        h.extend_from_slice(&0u32.to_le_bytes());
        fcr(&mut h, ZERO_REF); // debug log
        fcr(&mut h, ZERO_REF); // allocation verification
        for _ in 0..4 {
            h.extend_from_slice(&988852726u32.to_le_bytes());
        }
        debug_assert_eq!(h.len(), 296);
        h.resize(1024, 0);
        self.buf[..1024].copy_from_slice(&h);
        self.buf
    }
}

#[path = "onenote_merge.rs"]
pub mod merge;

// ----- Objects and properties --------------------------------------------

/// Property IDs, with their type in the top bits ([MS-ONE] 2.1.12).
mod prop {
    pub const ELEMENT_CHILD_NODES: u32 = 0x24001C20;
    pub const CONTENT_CHILD_NODES: u32 = 0x24001C1F;
    pub const STRUCTURE_ELEMENT_CHILD_NODES: u32 = 0x24001D5F;
    pub const CHILD_GRAPH_SPACE_ELEMENT_NODES: u32 = 0x2C001D63;
    pub const META_DATA_OBJECTS_ABOVE_GRAPH_SPACE: u32 = 0x24003442;
    pub const NOTEBOOK_MANAGEMENT_ENTITY_GUID: u32 = 0x1C001C30;
    pub const TOPOLOGY_CREATION_TIME_STAMP: u32 = 0x18001C65;
    pub const CACHED_TITLE_STRING: u32 = 0x1C001CF3;
    pub const PAGE_LEVEL: u32 = 0x14001DFF;
    pub const SCHEMA_READ: u32 = 0x14001D82;
    pub const SCHEMA_WRITE: u32 = 0x1400348B;
    pub const SECTION_COLOR: u32 = 0x14001CBE;
    pub const LAST_MODIFIED_TIME: u32 = 0x14001D7A;
    pub const LAST_MODIFIED_TIME_STAMP: u32 = 0x18001D77;
    pub const VERSION_HISTORY_CONTEXTS: u32 = 0x3400347B;
    pub const CREATION_TIME_STAMP: u32 = 0x14001D09;
    pub const OFFSET_HORIZ: u32 = 0x14001C14;
    pub const OFFSET_VERT: u32 = 0x14001C15;
    pub const LAYOUT_ALIGNMENT_IN_PARENT: u32 = 0x14001C3E;
    pub const LAYOUT_ALIGNMENT_SELF: u32 = 0x14001C84;
    pub const LAYOUT_MAX_WIDTH: u32 = 0x14001C1B;
    pub const LAYOUT_MAX_HEIGHT: u32 = 0x14001C1C;
    pub const LAYOUT_SIZE_SET_BY_USER: u32 = 0x08001CBD;
    pub const INDENT_DISTANCE: u32 = 0x1C001C12;
    pub const CHILD_LEVEL: u32 = 0x0C001C03;
    pub const IS_TITLE_TEXT: u32 = 0x08001CB4;
    pub const AUTHOR_MOST_RECENT: u32 = 0x20001D79;
    pub const AUTHOR_ORIGINAL: u32 = 0x20001D78;
    pub const AUTHOR: u32 = 0x1C001D75;
    pub const AUTHOR_INITIALS: u32 = 0x1C001DF8;
    pub const PARAGRAPH_STYLE: u32 = 0x2000342C;
    pub const PARAGRAPH_STYLE_ID: u32 = 0x1C00345A;
    pub const PARAGRAPH_ALIGNMENT: u32 = 0x0C003477;
    pub const SPACE_BEFORE: u32 = 0x1400342E;
    pub const SPACE_AFTER: u32 = 0x1400342F;
    pub const RICH_TEXT_UNICODE: u32 = 0x1C001C22;
    pub const TEXT_EXTENDED_ASCII: u32 = 0x1C003498;
    pub const TEXT_IS_ASCII: u32 = 0x080034DD;
    pub const TEXT_LANG: u32 = 0x10001CFE;
    pub const TEXT_RUN_FORMATTING: u32 = 0x24001E13;
    pub const TEXT_RUN_INDEX: u32 = 0x1C001E12;
    pub const FONT: u32 = 0x1C001C0A;
    pub const FONT_SIZE: u32 = 0x10001C0B;
    pub const FONT_COLOR: u32 = 0x14001C0C;
    pub const HIGHLIGHT: u32 = 0x14001C0D;
    pub const BOLD: u32 = 0x08001C04;
    pub const ITALIC: u32 = 0x08001C05;
    pub const UNDERLINE: u32 = 0x08001C06;
    pub const STRIKETHROUGH: u32 = 0x08001C07;
    pub const SUPERSCRIPT: u32 = 0x08001C08;
    pub const SUBSCRIPT: u32 = 0x08001C09;
    pub const HIDDEN: u32 = 0x08001E16;
    pub const HYPERLINK: u32 = 0x08001E14;
    pub const LANGUAGE_ID: u32 = 0x14001C3B;
    /// Tags, their definitions and what an attached recording is.
    pub const NOTE_TAGS: u32 = 0x40003489;
    pub const NOTE_TAG: u32 = 0x44000811;
    pub const TAG_DEFINITION: u32 = 0x20003488;
    pub const TAG_CREATED: u32 = 0x1400346E;
    pub const TAG_COMPLETED: u32 = 0x1400346F;
    pub const TAG_LABEL: u32 = 0x1C003468;
    pub const TAG_SHAPE: u32 = 0x10003464;
    pub const TAG_TYPE: u32 = 0x10003463;
    pub const TAG_STATUS: u32 = 0x14003467;
    pub const TAG_HIGHLIGHT: u32 = 0x14003465;
    pub const TAG_TEXT_COLOR: u32 = 0x14003466;
    pub const ITEM_STATUS: u32 = 0x10003470;
    pub const RECORDING: u32 = 0x14001D24;
    pub const LIST_NODES: u32 = 0x24001C26;
    pub const NUMBER_LIST_FORMAT: u32 = 0x1C001C1A;
    pub const LIST_RESTART: u32 = 0x14001CB7;
    pub const LIST_FONT: u32 = 0x1C001C52;
    pub const ROW_COUNT: u32 = 0x14001D57;
    pub const COLUMN_COUNT: u32 = 0x14001D58;
    pub const COLUMN_WIDTHS: u32 = 0x1C001D66;
    pub const COLUMNS_LOCKED: u32 = 0x1C001D7D;
    pub const BORDERS_VISIBLE: u32 = 0x08001D5E;
    pub const CELL_BACKGROUND: u32 = 0x14001E26;
    pub const PICTURE_CONTAINER: u32 = 0x20001C3F;
    pub const PICTURE_WIDTH: u32 = 0x140034CD;
    pub const PICTURE_HEIGHT: u32 = 0x140034CE;
    pub const EMBEDDED_FILE_CONTAINER: u32 = 0x20001D9B;
    pub const EMBEDDED_FILE_NAME: u32 = 0x1C001D9C;
    pub const SOURCE_FILEPATH: u32 = 0x1C001D9D;
    pub const TOC_CHILDREN: u32 = 0x24001CF6;
    pub const FOLDER_CHILD_FILENAME: u32 = 0x1C001D6B;
    pub const FILE_IDENTITY_GUID: u32 = 0x1C001D94;
    pub const ORDERING_ID: u32 = 0x14001CB9;
}

/// Object types ([MS-ONE] 2.1.13).
mod jcid {
    pub const SECTION: u32 = 0x00060007;
    pub const PAGE_SERIES: u32 = 0x00060008;
    pub const PAGE: u32 = 0x0006000B;
    pub const OUTLINE: u32 = 0x0006000C;
    pub const OUTLINE_ELEMENT: u32 = 0x0006000D;
    pub const RICH_TEXT: u32 = 0x0006000E;
    pub const IMAGE: u32 = 0x00060011;
    pub const NUMBER_LIST: u32 = 0x00060012;
    pub const TABLE: u32 = 0x00060022;
    pub const TABLE_ROW: u32 = 0x00060023;
    pub const TABLE_CELL: u32 = 0x00060024;
    pub const TITLE: u32 = 0x0006002C;
    pub const EMBEDDED_FILE: u32 = 0x00060035;
    pub const PAGE_MANIFEST: u32 = 0x00060037;
    pub const PAGE_METADATA: u32 = 0x00020030;
    pub const SECTION_METADATA: u32 = 0x00020031;
    pub const TOC_CONTAINER: u32 = 0x00020001;
    pub const AUTHOR: u32 = 0x00120001;
    pub const PARAGRAPH_STYLE: u32 = 0x0012004D;
    pub const EMBEDDED_FILE_CONTAINER: u32 = 0x00080036;
    pub const PICTURE_CONTAINER: u32 = 0x00080039;
    pub const OUTLINE_GROUP: u32 = 0x00060019;
    pub const TAG_DEFINITION: u32 = 0x00120043;
    /// The revision metadata OneNote keeps with each page revision.
    pub const REVISION_METADATA: u32 = 0x00020044;
    /// The page's version history context: its node and its metadata.
    pub const VERSION_HISTORY: u32 = 0x0006003C;
    pub const VERSION_HISTORY_METADATA: u32 = 0x00020046;
    pub const READ_ONLY: u32 = 0x00100000;
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Bool(bool),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    Bytes(Vec<u8>),
    Object(ExGuid),
    Objects(Vec<ExGuid>),
    Spaces(Vec<ExGuid>),
    /// An array of context IDs (revisions of the same object space kept in
    /// their own context, such as a page's version history).
    Contexts(Vec<ExGuid>),
    /// A property without a value.
    Nothing,
    Space(ExGuid),
    Context(ExGuid),
    /// Property sets inside this one: an array with the ID its items have,
    /// or a single one.
    Sets(u32, Vec<Vec<(u32, Value)>>),
    Set(Vec<(u32, Value)>),
}
fn text(s: &str) -> Value {
    let mut v: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
    v.extend_from_slice(&[0, 0]);
    Value::Bytes(v)
}
fn float(v: f32) -> Value {
    Value::U32(v.to_bits())
}

#[derive(Clone, Debug, PartialEq)]
struct Object {
    oid: ExGuid,
    jcid: u32,
    props: Vec<(u32, Value)>,
    /// For file data objects: the data store entry and the extension.
    file: Option<(String, String)>,
}

/// The global ID table of one object group.
#[derive(Default)]
struct Table_ {
    guids: Vec<Guid>,
    index: HashMap<Guid, u32>,
}
impl Table_ {
    fn add(&mut self, g: Guid) {
        if !self.index.contains_key(&g) {
            self.index.insert(g, self.guids.len() as u32);
            self.guids.push(g);
        }
    }
    fn compact(&self, e: ExGuid) -> u32 {
        if e == ExGuid::NIL {
            return 0;
        }
        debug_assert!(e.n < 256);
        (e.n & 0xFF) | (self.index[&e.guid] << 8)
    }
}

/// An object's property set, as stored ([MS-ONESTORE] 2.6.1).
/// The object IDs at its start come first; returns where they end.
fn prop_set(o: &Object, ids: &Table_) -> (Vec<u8>, usize, bool, bool) {
    #[derive(Default)]
    struct Streams {
        oids: Vec<u32>,
        osids: Vec<u32>,
        contexts: Vec<u32>,
    }
    /// The properties' count, IDs and data; the IDs they refer to go to the
    /// object's own streams, those of property sets inside included.
    fn set(props: &[(u32, Value)], ids: &Table_, st: &mut Streams) -> Vec<u8> {
        let mut prids = (props.len() as u16).to_le_bytes().to_vec();
        let mut data = vec![];
        let count = |data: &mut Vec<u8>, n: usize| data.extend_from_slice(&(n as u32).to_le_bytes());
        for (id, v) in props {
            let mut prid = *id;
            match v {
                Value::Nothing => {}
                Value::Bool(b) => {
                    if *b {
                        prid |= 0x8000_0000;
                    }
                }
                Value::U8(x) => data.push(*x),
                Value::U16(x) => data.extend_from_slice(&x.to_le_bytes()),
                Value::U32(x) => data.extend_from_slice(&x.to_le_bytes()),
                Value::U64(x) => data.extend_from_slice(&x.to_le_bytes()),
                Value::Bytes(b) => {
                    count(&mut data, b.len());
                    data.extend_from_slice(b);
                }
                Value::Object(e) => st.oids.push(ids.compact(*e)),
                Value::Space(e) => st.osids.push(ids.compact(*e)),
                Value::Context(e) => st.contexts.push(ids.compact(*e)),
                Value::Objects(list) => {
                    count(&mut data, list.len());
                    st.oids.extend(list.iter().map(|e| ids.compact(*e)));
                }
                Value::Spaces(list) => {
                    count(&mut data, list.len());
                    st.osids.extend(list.iter().map(|e| ids.compact(*e)));
                }
                Value::Contexts(list) => {
                    count(&mut data, list.len());
                    st.contexts.extend(list.iter().map(|e| ids.compact(*e)));
                }
                Value::Sets(item, list) => {
                    count(&mut data, list.len());
                    if !list.is_empty() {
                        data.extend_from_slice(&item.to_le_bytes());
                    }
                    for l in list {
                        let bytes = set(l, ids, st);
                        data.extend(bytes);
                    }
                }
                Value::Set(l) => {
                    let bytes = set(l, ids, st);
                    data.extend(bytes);
                }
            }
            prids.extend_from_slice(&prid.to_le_bytes());
        }
        prids.extend(data);
        prids
    }
    let mut st = Streams::default();
    let body = set(&o.props, ids, &mut st);
    let Streams { oids, osids, contexts } = st;
    let mut out = vec![];
    // The object space ID stream is there if there are object space or
    // context IDs; the context ID stream follows it ([MS-ONESTORE] 2.6.5).
    let no_osids = osids.is_empty() && contexts.is_empty();
    out.extend_from_slice(&((oids.len() as u32) | if no_osids { 1 << 31 } else { 0 }).to_le_bytes());
    for c in &oids {
        out.extend_from_slice(&c.to_le_bytes());
    }
    if !no_osids {
        let extended = if contexts.is_empty() { 0 } else { 1 << 30 };
        out.extend_from_slice(&((osids.len() as u32) | extended).to_le_bytes());
        for c in &osids {
            out.extend_from_slice(&c.to_le_bytes());
        }
        if !contexts.is_empty() {
            out.extend_from_slice(&(contexts.len() as u32).to_le_bytes());
            for c in &contexts {
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    let clear = out.len();
    out.extend_from_slice(&body);
    while out.len() % 8 != 0 {
        out.push(0);
    }
    (out, clear, !oids.is_empty(), !no_osids)
}

/// How a file data object names its file in the section's file store.
fn stored(g: &Guid) -> String {
    format!("<ifndf>{}", guid_text(g))
}
fn string_buffer(s: &str, out: &mut Vec<u8>) {
    let units: Vec<u16> = s.encode_utf16().collect();
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

/// A revision: its objects and which of them are roots. A revision in a
/// context other than the default one (a page's version history) names it.
struct Revision {
    objects: Vec<Object>,
    roots: Vec<(ExGuid, u32)>,
    context: Option<ExGuid>,
}
impl Revision {
    fn new(objects: Vec<Object>, roots: Vec<(ExGuid, u32)>) -> Self {
        Self { objects, roots, context: None }
    }
}
struct Space {
    gosid: ExGuid,
    revisions: Vec<Revision>,
}

/// The IDs a property set refers to.
fn each_id(props: &[(u32, Value)], f: &mut impl FnMut(&ExGuid)) {
    for (_, v) in props {
        match v {
            Value::Object(e) | Value::Space(e) | Value::Context(e) => f(e),
            Value::Objects(l) | Value::Spaces(l) | Value::Contexts(l) => l.iter().for_each(&mut *f),
            Value::Sets(_, l) => l.iter().for_each(|p| each_id(p, f)),
            Value::Set(p) => each_id(p, f),
            _ => {}
        }
    }
}
/// The GUIDs a revision's objects use.
fn id_table(rev: &Revision) -> Table_ {
    let mut t = Table_::default();
    for o in &rev.objects {
        t.add(o.oid.guid);
        each_id(&o.props, &mut |e| {
            if *e != ExGuid::NIL {
                t.add(e.guid)
            }
        });
    }
    t
}

/// The nodes of a revision in the current format: its objects in an object
/// group, then its roots.
fn revision_nodes(store: &mut Store, rev: &Revision, first: bool) -> Result<Vec<Node>> {
    let ids = id_table(rev);
    let group = ExGuid { guid: new_guid(), n: 0 };
    let mut nodes = vec![];
    let mut b = vec![];
    group.bytes(&mut b);
    nodes.push(node(0x0B4, b));
    nodes.push(node(0x022, vec![]));
    for (i, g) in ids.guids.iter().enumerate() {
        let mut b = (i as u32).to_le_bytes().to_vec();
        b.extend_from_slice(g);
        nodes.push(node(0x024, b));
    }
    nodes.push(node(0x028, vec![]));
    // OneNote opens each object group with a data signature group.
    let mut b = vec![];
    ExGuid { guid: new_guid(), n: 1 }.bytes(&mut b);
    nodes.push(node(0x08C, b));
    for o in &rev.objects {
        if let Some((data, ext)) = &o.file {
            let mut b = ids.compact(o.oid).to_le_bytes().to_vec();
            b.extend_from_slice(&o.jcid.to_le_bytes());
            b.push(1);
            string_buffer(data, &mut b);
            string_buffer(ext, &mut b);
            nodes.push(node(0x072, b));
            continue;
        }
        let (set, clear, has_oids, has_osids) = prop_set(o, &ids);
        let sealed = store.note.as_ref().map(|n| n.seal_set(&set, clear)).transpose()?;
        let at = store.blob(sealed.as_ref().unwrap_or(&set));
        let mut b = ids.compact(o.oid).to_le_bytes().to_vec();
        b.extend_from_slice(&o.jcid.to_le_bytes());
        b.push(has_oids as u8 | (has_osids as u8) << 1);
        b.push(1);
        if o.jcid & jcid::READ_ONLY != 0 {
            // OneNote's own checksums don't match the contents either; a
            // protected section's say nothing about them.
            match &sealed {
                Some(_) => b.extend_from_slice(&new_guid()),
                None => b.extend_from_slice(&md5::Md5::digest(&set)),
            }
            nodes.push(data_node(0x0C4, at, b));
        } else {
            nodes.push(data_node(0x0A4, at, b));
        }
    }
    nodes.push(node(0x0B8, vec![]));
    let group_list = store.list(&nodes);
    let mut out = vec![];
    let mut b = vec![];
    ExGuid { guid: new_guid(), n: 1 }.bytes(&mut b);
    ExGuid::NIL.bytes(&mut b);
    b.extend_from_slice(&1u32.to_le_bytes()); // default content
    // 2: the property sets are encrypted.
    b.extend_from_slice(&if store.note.is_some() { 2u16 } else { 0 }.to_le_bytes());
    match rev.context {
        Some(ctx) => {
            ctx.bytes(&mut b);
            out.push(node(0x01F, b));
        }
        None => out.push(node(0x01E, b)),
    }
    // The key comes second in an object space's first revision.
    if let Some(block) = store.note.as_ref().filter(|_| first).map(|n| n.block.clone()) {
        let at = store.blob(&block);
        out.push(data_node(0x07C, at, vec![]));
    }
    let mut b = vec![];
    group.bytes(&mut b);
    out.push(list_node(0x0B0, group_list, b));
    // No reference counts change, so no overrides: only the CRC of the
    // group's reference counts (all 1), in declaration order (2.6.10).
    let mut crc = crc32fast::Hasher::new();
    for _ in &rev.objects {
        crc.update(&1u32.to_le_bytes());
    }
    let mut b = vec![0; 8];
    b.extend_from_slice(&crc.finalize().to_le_bytes());
    out.push(data_node(0x084, NIL_REF, b));
    for (oid, role) in &rev.roots {
        let mut b = vec![];
        oid.bytes(&mut b);
        b.extend_from_slice(&role.to_le_bytes());
        out.push(node(0x05A, b));
    }
    out.push(node(0x01C, vec![]));
    Ok(out)
}

/// The nodes of a revision in the older format tables of contents use.
fn legacy_revision_nodes(store: &mut Store, rev: &Revision) -> Vec<Node> {
    let ids = id_table(rev);
    let mut out = vec![];
    let mut b = vec![];
    ExGuid { guid: new_guid(), n: 1 }.bytes(&mut b);
    ExGuid::NIL.bytes(&mut b);
    // OneNote ignores a table of contents whose revision has no creation
    // time, and rebuilds it from the section files it finds.
    b.extend_from_slice(&filetime().to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&0u16.to_le_bytes());
    out.push(node(0x01B, b));
    out.push(node(0x021, vec![0]));
    for (i, g) in ids.guids.iter().enumerate() {
        let mut b = (i as u32).to_le_bytes().to_vec();
        b.extend_from_slice(g);
        out.push(node(0x024, b));
    }
    out.push(node(0x028, vec![]));
    let mut b = vec![];
    ExGuid { guid: new_guid(), n: 1 }.bytes(&mut b);
    out.push(node(0x08C, b));
    for o in &rev.objects {
        let (set, _, has_oids, has_osids) = prop_set(o, &ids);
        let at = store.blob(&set);
        let mut b = ids.compact(o.oid).to_le_bytes().to_vec();
        // jci 1 (property set), odcs 0, then the reference flags.
        let word = 1u32 | (has_oids as u32) << 16 | (has_osids as u32) << 17;
        b.extend_from_slice(&word.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.push(1);
        out.push(data_node(0x02D, at, b));
    }
    // No overrides: only the CRC of the reference counts (all 1), which a
    // table of contents takes with MsoCrc32 (as OneNote writes it).
    let counts: Vec<u8> = rev.objects.iter().flat_map(|_| 1u32.to_le_bytes()).collect();
    let mut b = vec![0; 8];
    b.extend_from_slice(&mso_crc32(&counts).to_le_bytes());
    out.push(data_node(0x084, NIL_REF, b));
    for (oid, role) in &rev.roots {
        let mut b = ids.compact(*oid).to_le_bytes().to_vec();
        b.extend_from_slice(&role.to_le_bytes());
        out.push(node(0x059, b));
    }
    out.push(node(0x01C, vec![]));
    out
}

/// MsoCrc32 ([MS-OSHARED] 2.4.3.2): polynomial 0xAF, most significant bit
/// first, starting from zero. Tables of contents use it.
fn mso_crc32(data: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &byte in data {
        let mut v = ((crc >> 24) ^ byte as u32) << 24;
        for _ in 0..8 {
            v = if v & 0x8000_0000 != 0 { (v << 1) ^ 0xAF } else { v << 1 };
        }
        crc = (crc << 8) ^ v;
    }
    crc
}

/// Writes a picture or attached file to the store, protected if the section
/// is.
fn stored_file(store: &mut Store, data: &[u8]) -> Result<Ref> {
    let sealed = store.note.as_ref().map(|n| n.seal_file(data)).transpose()?;
    let data = sealed.as_deref().unwrap_or(data);
    let mut blob = guid(STORE_HEADER).to_vec();
    blob.extend_from_slice(&(data.len() as u64).to_le_bytes());
    blob.extend_from_slice(&0u32.to_le_bytes());
    blob.extend_from_slice(&0u64.to_le_bytes());
    blob.extend_from_slice(data);
    while !blob.len().is_multiple_of(8) {
        blob.push(0);
    }
    blob.extend_from_slice(&guid(STORE_FOOTER));
    Ok(store.blob(&blob))
}

/// Writes object spaces and stored files into a complete file.
fn write_store(
    file_type: &str,
    version: u32,
    spaces: &[Space],
    files: &[(Guid, Vec<u8>)],
    legacy: bool,
    id: &FileId,
    password: Option<&Password>,
) -> Result<Vec<u8>> {
    let mut store = Store::new();
    store.note = password.map(Note::new).transpose()?;
    store.toc = legacy;
    let mut root = vec![];
    let mut b = vec![];
    spaces[0].gosid.bytes(&mut b);
    root.push(node(0x004, b));
    for s in spaces {
        let mut revisions = vec![];
        let mut b = vec![];
        s.gosid.bytes(&mut b);
        b.extend_from_slice(&0u32.to_le_bytes());
        revisions.push(node(0x014, b));
        for (i, r) in s.revisions.iter().enumerate() {
            let rev = if legacy {
                legacy_revision_nodes(&mut store, r)
            } else {
                revision_nodes(&mut store, r, i == 0)?
            };
            revisions.extend(rev);
        }
        let rml = store.list(&revisions);
        let mut b = vec![];
        s.gosid.bytes(&mut b);
        let osml = store.list(&[node(0x00C, b.clone()), list_node(0x010, rml, vec![])]);
        root.push(list_node(0x008, osml, b));
    }
    if !files.is_empty() {
        let mut entries = vec![];
        for (id, data) in files {
            let at = stored_file(&mut store, data)?;
            entries.push(data_node(0x094, at, id.to_vec()));
        }
        let list = store.list(&entries);
        root.push(list_node(0x090, list, vec![]));
    }
    let root = store.list(&root);
    Ok(store.finish(file_type, version, root, id))
}

// ----- Pages as OneNote objects --------------------------------------------

const AUTHOR_NAME: &str = "Wordpad++";

/// Seconds since 1980, OneNote's Time32.
fn time32() -> u32 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    now.saturating_sub(315_532_800).min(u32::MAX as u64) as u32
}
/// 100 ns intervals since 1601.
fn filetime() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64 / 100);
    now + 116_444_736_000_000_000
}
/// 0xRRGGBB to a COLORREF; none is automatic.
fn colorref(c: Option<u32>) -> u32 {
    match c {
        Some(c) => (c & 0xFF) << 16 | (c & 0xFF00) | (c >> 16 & 0xFF),
        None => 0xFF00_0000,
    }
}
fn indents() -> Value {
    let mut b = vec![4, 0, 0, 0];
    for v in [0.5f32, 0., 0.75, 0.75] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    Value::Bytes(b)
}

/// A paragraph's alignment and spacing, which is in half inches.
fn paragraph_props(l: &crate::odt::Layout) -> [(u32, Value); 3] {
    [
        // OneNote: 1 center, 2 right. Here, as in Rich Edit: 2 right, 3 center.
        (prop::PARAGRAPH_ALIGNMENT, Value::U8(match l.align { 2 => 2, 3 => 1, _ => 0 })),
        (prop::SPACE_BEFORE, float(l.before as f32 / 720.)),
        (prop::SPACE_AFTER, float(l.after as f32 / 720.)),
    ]
}
/// Microsoft OneNote refuses a page whose Unicode text does not end in a
/// null; like OneNote, plain ASCII text is stored as 8-bit text.
fn text_props(t: &str) -> Vec<(u32, Value)> {
    if t.is_ascii() {
        vec![(prop::TEXT_EXTENDED_ASCII, Value::Bytes(t.as_bytes().to_vec())), (prop::TEXT_IS_ASCII, Value::Bool(true))]
    } else {
        vec![(prop::RICH_TEXT_UNICODE, text(t))]
    }
}
/// A picture's size as it is shown, in half inches.
fn picture_size(pic: &crate::layout::Picture) -> [(u32, Value); 5] {
    let (w, h) = (pic.width.max(60) as f32 / 720., pic.height.max(60) as f32 / 720.);
    [
        (prop::PICTURE_WIDTH, float(w)),
        (prop::PICTURE_HEIGHT, float(h)),
        (prop::LAYOUT_MAX_WIDTH, float(w)),
        (prop::LAYOUT_MAX_HEIGHT, float(h)),
        (prop::LAYOUT_SIZE_SET_BY_USER, Value::Bool(true)),
    ]
}
/// Against the right margin of the outline ([MS-ONE] 2.3.2).
const AT_RIGHT: [(u32, Value); 2] = [(prop::LAYOUT_ALIGNMENT_IN_PARENT, Value::U32(3)), (prop::LAYOUT_ALIGNMENT_SELF, Value::U32(3))];
/// A place on the page, measured like the title, which is at the top left of
/// the page's text.
fn offsets((x, y): (i32, i32)) -> [(u32, Value); 2] {
    [(prop::OFFSET_HORIZ, float((x + TEXT_LEFT) as f32 / 720.)), (prop::OFFSET_VERT, float(y.max(0) as f32 / 720.))]
}

/// Builds one page's objects.
struct PageWriter {
    ids: Ids,
    objects: Vec<Object>,
    files: Vec<(Guid, Vec<u8>)>,
    author: ExGuid,
    styles: HashMap<String, ExGuid>,
    now: u32,
}
/// What a paragraph is made of in OneNote, each in an outline element.
#[derive(Clone, Copy)]
enum Part<'a> {
    Text(&'a Paragraph),
    Picture(&'a crate::layout::Picture),
    File(&'a Font),
    Table(&'a Table),
}
/// A paragraph's parts: pictures and attached files, then its text, then
/// pictures placed after the text.
fn parts(p: &Paragraph) -> Vec<Part<'_>> {
    let pictures = |trailing: bool| {
        let shown = move |(i, pic): &(usize, &crate::layout::Picture)| crate::layout::trails(p, *i) == trailing && pic.at.is_none();
        p.extra.images.iter().enumerate().filter(shown).map(|i| Part::Picture(i.1))
    };
    let mut out: Vec<Part> = pictures(false).collect();
    out.extend(p.extra.nested.as_deref().map(Part::Table));
    out.extend(p.runs.iter().filter(|r| r.0.attachment.is_some()).map(|r| Part::File(&r.0)));
    let has_text = p.runs.iter().any(|(f, t)| f.attachment.is_none() && !t.is_empty());
    // A paragraph that only held placed pictures adds no empty line: they
    // are on the page itself.
    let only_placed = !p.extra.images.is_empty() && p.extra.images.iter().all(|p| p.at.is_some());
    if has_text || (out.is_empty() && !only_placed) {
        out.push(Part::Text(p));
    }
    out.extend(pictures(true));
    out
}
/// How deep a paragraph is in its outline.
fn depth(p: &Paragraph) -> i32 {
    let list_indent = if p.layout.list > 0 { 360 } else { 0 };
    ((p.layout.left - list_indent).max(0) / 360).min(8)
}
impl PageWriter {
    fn new() -> Self {
        let mut w = Self {
            ids: Ids::new(),
            objects: vec![],
            files: vec![],
            author: ExGuid::NIL,
            styles: HashMap::new(),
            now: time32(),
        };
        w.author = w.add(
            jcid::AUTHOR,
            vec![
                (prop::AUTHOR, text(AUTHOR_NAME)),
                (prop::AUTHOR_INITIALS, text("W")),
            ],
        );
        w
    }
    fn add(&mut self, jcid: u32, props: Vec<(u32, Value)>) -> ExGuid {
        let oid = self.ids.next();
        self.objects.push(Object { oid, jcid, props, file: None });
        oid
    }
    /// A shared paragraph or character style.
    fn style(&mut self, props: Vec<(u32, Value)>, key: String) -> ExGuid {
        if let Some(id) = self.styles.get(&key) {
            return *id;
        }
        let id = self.add(jcid::PARAGRAPH_STYLE, props);
        self.styles.insert(key, id);
        id
    }
    fn paragraph_style(&mut self, name: &str, p: Option<&Paragraph>) -> ExGuid {
        let (align, before, after) = p.map_or((1, 0, 0), |p| (p.layout.align, p.layout.before, p.layout.after));
        let layout = p.map(|p| p.layout.clone()).unwrap_or_default();
        let mut props = vec![(prop::PARAGRAPH_STYLE_ID, text(name))];
        props.extend(paragraph_props(&layout));
        if name == "PageTitle" {
            props.push((prop::FONT, text("Calibri Light")));
            props.push((prop::FONT_SIZE, Value::U16(40)));
        } else {
            props.push((prop::FONT, text("Calibri")));
            props.push((prop::FONT_SIZE, Value::U16(22)));
        }
        self.style(props, format!("p:{name}:{align}:{before}:{after}"))
    }
    fn run_style(&mut self, f: &Font, hidden: bool) -> ExGuid {
        use crate::edit::{BOLD, ITALIC, STRIKE, SUBSCRIPT, SUPERSCRIPT, UNDERLINE};
        let face = if f.face.is_empty() { "Calibri" } else { f.face.as_str() };
        let size = if f.size > 0 { f.size } else { 220 };
        let mut props = vec![
            (prop::FONT, text(face)),
            (prop::FONT_SIZE, Value::U16((size / 10).clamp(2, 3200) as u16)),
            (prop::FONT_COLOR, Value::U32(colorref(f.color))),
            (prop::HIGHLIGHT, Value::U32(colorref(f.back))),
            (prop::BOLD, Value::Bool(f.effects & BOLD != 0)),
            (prop::ITALIC, Value::Bool(f.effects & ITALIC != 0)),
            (prop::UNDERLINE, Value::Bool(f.effects & UNDERLINE != 0 || f.link.is_some() && !hidden)),
            (prop::STRIKETHROUGH, Value::Bool(f.effects & STRIKE != 0)),
            (prop::SUPERSCRIPT, Value::Bool(f.effects & SUPERSCRIPT != 0)),
            (prop::SUBSCRIPT, Value::Bool(f.effects & SUBSCRIPT != 0)),
            (prop::LANGUAGE_ID, Value::U32(1033)),
        ];
        if f.link.is_some() {
            props.push((prop::HYPERLINK, Value::Bool(true)));
        }
        if hidden {
            props.push((prop::HIDDEN, Value::Bool(true)));
        }
        let key = format!(
            "r:{face}:{size}:{:?}:{:?}:{}:{}:{hidden}",
            f.color, f.back, f.effects, f.link.is_some()
        );
        self.style(props, key)
    }
    /// A rich text object for a run list. Links become OneNote's hidden
    /// HYPERLINK field followed by the visible text.
    fn rich_text(&mut self, runs: &[(Font, String)], style: ExGuid, title: bool) -> ExGuid {
        // Symbols in front of the text are OneNote's tags.
        let (tags, runs) = if title { (vec![], runs.to_vec()) } else { note_tags::take(runs, &[]) };
        let id = self.plain_text(&runs, style, title);
        if !tags.is_empty() {
            let tags = tags.into_iter().filter_map(|t| self.tag(t)).collect();
            // The definitions come after the text they are on.
            if let Some(o) = self.objects.iter_mut().rev().find(|o| o.oid == id) {
                o.props.push((prop::NOTE_TAGS, Value::Sets(prop::NOTE_TAG, tags)));
            }
        }
        id
    }
    /// A tag for a symbol, with its definition.
    fn tag(&mut self, symbol: char) -> Option<Vec<(u32, Value)>> {
        let (shape, label, number) = note_tags::new_tag(symbol)?;
        let definition = self.definition(shape, label, number);
        let done = symbol == note_tags::DONE;
        let mut set = vec![(prop::TAG_DEFINITION, Value::Object(definition)), (prop::TAG_CREATED, Value::U32(self.now))];
        if done {
            set.push((prop::TAG_COMPLETED, Value::U32(self.now)));
        }
        set.push((prop::ITEM_STATUS, Value::U16(done as u16)));
        Some(set)
    }
    fn definition(&mut self, shape: u16, label: &str, number: u16) -> ExGuid {
        let key = format!("t:{shape}:{label}");
        if let Some(id) = self.styles.get(&key) {
            return *id;
        }
        let id = self.add(
            jcid::TAG_DEFINITION,
            vec![
                (prop::TAG_TYPE, Value::U16(number)),
                (prop::TAG_SHAPE, Value::U16(shape)),
                (prop::TAG_HIGHLIGHT, Value::U32(colorref(None))),
                (prop::TAG_TEXT_COLOR, Value::U32(colorref(None))),
                // It has a name and an icon.
                (prop::TAG_STATUS, Value::U32(9)),
                (prop::TAG_LABEL, text(label)),
            ],
        );
        self.styles.insert(key, id);
        id
    }
    fn plain_text(&mut self, runs: &[(Font, String)], style: ExGuid, title: bool) -> ExGuid {
        let mut text_all = String::new();
        let mut bounds = vec![];
        let mut formats = vec![];
        let mut last_link: Option<&str> = None;
        // Run offsets are UTF-16 units, including hidden hyperlink fields.
        let mut units = 0usize;
        for (f, t) in runs {
            if f.attachment.is_some() || t.is_empty() {
                continue;
            }
            if let Some(url) = &f.link {
                if last_link != Some(url.as_str()) {
                    let field = format!("\u{fddf}HYPERLINK \"{}\"", url.replace('"', "%22"));
                    if !text_all.is_empty() {
                        bounds.push(units as u32);
                    }
                    units += field.encode_utf16().count();
                    text_all.push_str(&field);
                    formats.push(self.run_style(f, true));
                }
            }
            last_link = f.link.as_deref();
            if !text_all.is_empty() {
                bounds.push(units as u32);
            }
            // CR and LF each become one vertical tab, also one UTF-16 unit.
            for ch in t.chars() {
                units += ch.len_utf16();
                text_all.push(if matches!(ch, '\r' | '\n') { '\u{000b}' } else { ch });
            }
            formats.push(self.run_style(f, false));
        }
        let mut props = vec![
            (prop::LAST_MODIFIED_TIME, Value::U32(self.now)),
            (prop::PARAGRAPH_STYLE, Value::Object(style)),
            (prop::TEXT_LANG, Value::U16(1033)),
        ];
        props.extend(text_props(&text_all));
        if title {
            props.push((prop::IS_TITLE_TEXT, Value::Bool(true)));
        }
        if !formats.is_empty() {
            props.push((prop::TEXT_RUN_FORMATTING, Value::Objects(formats)));
            // A single run has no run index, as OneNote writes it.
            if !bounds.is_empty() {
                props.push((
                    prop::TEXT_RUN_INDEX,
                    Value::Bytes(bounds.iter().flat_map(|b| b.to_le_bytes()).collect()),
                ));
            }
        }
        self.add(jcid::RICH_TEXT, props)
    }
    fn element(&mut self, content: Vec<ExGuid>, children: Vec<ExGuid>, list: Option<ExGuid>) -> ExGuid {
        let mut props = vec![
            (prop::LAST_MODIFIED_TIME, Value::U32(self.now)),
            (prop::AUTHOR_MOST_RECENT, Value::Object(self.author)),
            (prop::AUTHOR_ORIGINAL, Value::Object(self.author)),
            (prop::CREATION_TIME_STAMP, Value::U32(self.now)),
            (prop::CHILD_LEVEL, Value::U8(1)),
            (prop::CONTENT_CHILD_NODES, Value::Objects(content)),
        ];
        if !children.is_empty() {
            props.push((prop::ELEMENT_CHILD_NODES, Value::Objects(children)));
        }
        if let Some(l) = list {
            props.push((prop::LIST_NODES, Value::Objects(vec![l])));
        }
        self.add(jcid::OUTLINE_ELEMENT, props)
    }
    fn list(&mut self, kind: u16, start: u16) -> ExGuid {
        // A numbered format is U+FFFD followed by its number style.
        let format = match kind {
            1 => "\u{2022}".to_owned(),
            k => format!(
                "\u{fffd}{}.",
                char::from_u32(match k {
                    6 => 1,
                    5 => 2,
                    4 => 3,
                    3 => 4,
                    _ => 0,
                })
                .unwrap()
            ),
        };
        // The format's characters follow their count.
        let units: Vec<u16> = format.encode_utf16().collect();
        let mut raw = (units.len() as u16).to_le_bytes().to_vec();
        raw.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        let mut props = vec![
            (prop::LAST_MODIFIED_TIME, Value::U32(self.now)),
            (prop::NUMBER_LIST_FORMAT, Value::Bytes(raw)),
            // OneNote draws its own bullet, U+2022, in Calibri: the Symbol
            // font has no character there, so it showed as a box.
            (prop::LIST_FONT, text("Calibri")),
        ];
        if kind > 1 && start > 1 {
            props.push((prop::LIST_RESTART, Value::U32(start as u32)));
        }
        self.add(jcid::NUMBER_LIST, props)
    }
    fn picture(&mut self, pic: &crate::layout::Picture) -> Option<ExGuid> {
        let ext = image_extension(&pic.data)?;
        let store = new_guid();
        self.files.push((store, pic.data.to_vec()));
        let container = self.ids.next();
        self.objects.push(Object {
            oid: container,
            jcid: jcid::PICTURE_CONTAINER,
            props: vec![],
            file: Some((stored(&store), ext.to_owned())),
        });
        let mut props = vec![(prop::LAST_MODIFIED_TIME, Value::U32(self.now)), (prop::PICTURE_CONTAINER, Value::Object(container))];
        props.extend(picture_size(pic));
        // A picture moved to the right is aligned right in its outline
        // ([MS-ONE] 2.3.2: horizontal alignment 3, against the right margin).
        if pic.right && pic.at.is_none() {
            props.extend(AT_RIGHT);
        }
        // A picture placed freely sits on the page at its offset, measured
        // like the title, which is at the top left of the page's text.
        props.extend(pic.at.into_iter().flat_map(offsets));
        Some(self.add(jcid::IMAGE, props))
    }
    fn attachment(&mut self, f: &Font) -> Option<ExGuid> {
        let a = f.attachment.as_ref()?;
        let native = package_native(&a.data)?;
        let (name, data) = package_parts(&native)?;
        let store = new_guid();
        self.files.push((store, data));
        let container = self.ids.next();
        let ext = Path::new(&name)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        self.objects.push(Object {
            oid: container,
            jcid: jcid::EMBEDDED_FILE_CONTAINER,
            props: vec![],
            file: Some((stored(&store), ext)),
        });
        // OneNote draws an attached file with the icon stored with it, and
        // shows a broken one when there is none: give it a document icon.
        let icon_store = new_guid();
        self.files.push((icon_store, file_icon()));
        let icon = self.ids.next();
        self.objects.push(Object {
            oid: icon,
            jcid: jcid::PICTURE_CONTAINER,
            props: vec![],
            file: Some((stored(&icon_store), ".png".into())),
        });
        // 32 pixels, in half inches.
        let size = 32.0 / 48.0;
        let mut props = vec![
            (prop::LAST_MODIFIED_TIME, Value::U32(self.now)),
            (prop::EMBEDDED_FILE_CONTAINER, Value::Object(container)),
            (prop::PICTURE_WIDTH, float(size)),
            (prop::PICTURE_HEIGHT, float(size)),
            (prop::PICTURE_CONTAINER, Value::Object(icon)),
            (prop::EMBEDDED_FILE_NAME, text(&name)),
            (prop::SOURCE_FILEPATH, text(&name)),
        ];
        // Sound and video are recordings to OneNote, which plays them.
        if let Some(video) = crate::files::recording(&name) {
            props.push((prop::RECORDING, Value::U32(1 + video as u32)));
        }
        Some(self.add(jcid::EMBEDDED_FILE, props))
    }
    /// The outline elements for a paragraph's parts.
    fn paragraph(&mut self, p: &Paragraph) -> Vec<(ExGuid, Option<(u16, u16)>)> {
        parts(p).into_iter().filter_map(|part| self.part(part)).collect()
    }
    /// The outline element for a part; for text, the text itself and its
    /// list, for `wrap`.
    fn part(&mut self, part: Part) -> Option<(ExGuid, Option<(u16, u16)>)> {
        let id = match part {
            Part::Text(p) => {
                let style = self.paragraph_style("p", Some(p));
                let list = (p.layout.list > 0).then_some((p.layout.list, p.layout.list_start));
                return Some((self.rich_text(&p.runs, style, false), list));
            }
            Part::Picture(pic) => self.picture(pic)?,
            Part::File(f) => self.attachment(f)?,
            Part::Table(t) => self.table(t),
        };
        Some((self.element(vec![id], vec![], None), None))
    }
    /// The page's title, an outline of its own.
    fn title(&mut self, title: &str) -> ExGuid {
        let style = self.paragraph_style("PageTitle", None);
        let font = Font { face: "Calibri Light".into(), size: 400, ..Default::default() };
        let text = self.rich_text(&[(font, title.to_owned())], style, true);
        let element = self.element(vec![text], vec![], None);
        let outline = self.outline(vec![element], true, None);
        self.add(
            jcid::TITLE,
            vec![
                (prop::LAST_MODIFIED_TIME, Value::U32(self.now)),
                (prop::OFFSET_HORIZ, float(0.0)),
                (prop::OFFSET_VERT, float(0.0)),
                (prop::LAYOUT_ALIGNMENT_IN_PARENT, Value::U32(589836)),
                (prop::LAYOUT_ALIGNMENT_SELF, Value::U32(0)),
                (0x14001CF1, Value::U32(0)),
                (prop::ELEMENT_CHILD_NODES, Value::Objects(vec![outline])),
            ],
        )
    }
    fn row(&mut self, row: &[Vec<Paragraph>], widths: &[f32]) -> ExGuid {
        let mut cells = vec![];
        for (i, width) in widths.iter().enumerate() {
            let blank = vec![Paragraph::default()];
            let cell = row.get(i).filter(|c| !c.is_empty()).unwrap_or(&blank);
            let mut elements = vec![];
            for p in cell {
                for (id, list) in self.paragraph(p) {
                    elements.push(self.wrap(id, list, vec![]));
                }
            }
            let mut props = vec![
                (prop::LAST_MODIFIED_TIME, Value::U32(self.now)),
                (prop::ELEMENT_CHILD_NODES, Value::Objects(elements)),
                (prop::INDENT_DISTANCE, indents()),
                (prop::LAYOUT_MAX_WIDTH, float(*width)),
            ];
            if let Some(fill) = cell.first().and_then(|p| p.layout.cell_fill) {
                props.push((prop::CELL_BACKGROUND, Value::U32(colorref(Some(fill)))));
            }
            cells.push(self.add(jcid::TABLE_CELL, props));
        }
        self.add(
            jcid::TABLE_ROW,
            vec![
                (prop::LAST_MODIFIED_TIME, Value::U32(self.now)),
                (prop::ELEMENT_CHILD_NODES, Value::Objects(cells)),
            ],
        )
    }
    fn table(&mut self, t: &Table) -> ExGuid {
        let columns = t.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let widths = column_widths(t, columns);
        let rows: Vec<ExGuid> = t.rows.iter().map(|row| self.row(row, &widths)).collect();
        let fixed = t.rows.first().and_then(|r| r.first()?.first()).is_some_and(|p| p.extra.placement.fixed);
        let mut locked = vec![columns as u8];
        locked.extend((0..columns.div_ceil(8)).map(|i| if fixed { (0xff_u16 >> (8 - (columns - i * 8).min(8))) as u8 } else { 0 }));
        self.add(
            jcid::TABLE,
            vec![
                (prop::LAST_MODIFIED_TIME, Value::U32(self.now)),
                (prop::ROW_COUNT, Value::U32(rows.len() as u32)),
                (prop::COLUMN_COUNT, Value::U32(columns as u32)),
                (prop::ELEMENT_CHILD_NODES, Value::Objects(rows)),
                (prop::COLUMN_WIDTHS, width_bytes(&widths)),
                (prop::COLUMNS_LOCKED, Value::Bytes(locked)),
                (prop::BORDERS_VISIBLE, Value::Bool(true)),
            ],
        )
    }
    /// An outline element for content made by `paragraph`: rich text gets
    /// wrapped; pictures and tables already are.
    fn wrap(&mut self, id: ExGuid, list: Option<(u16, u16)>, children: Vec<ExGuid>) -> ExGuid {
        let is_rich_text = self
            .objects
            .iter()
            .rev()
            .find(|o| o.oid == id)
            .is_some_and(|o| o.jcid == jcid::RICH_TEXT);
        if !is_rich_text {
            if children.is_empty() {
                return id;
            }
            // Add the children to the existing element.
            if let Some(o) = self.objects.iter_mut().rev().find(|o| o.oid == id) {
                o.props.push((prop::ELEMENT_CHILD_NODES, Value::Objects(children)));
            }
            return id;
        }
        let list = list.map(|(kind, start)| self.list(kind, start));
        self.element(vec![id], children, list)
    }
    /// An outline, laid out the way OneNote lays out its own.
    fn outline(&mut self, elements: Vec<ExGuid>, title: bool, at: Option<(i32, i32)>) -> ExGuid {
        let mut props = vec![
            (prop::LAST_MODIFIED_TIME, Value::U32(self.now)),
            (prop::ELEMENT_CHILD_NODES, Value::Objects(elements)),
            (prop::INDENT_DISTANCE, indents()),
            (prop::CHILD_LEVEL, Value::U8(1)),
            (prop::LAYOUT_MAX_HEIGHT, Value::U32(1058642330)),
        ];
        if title {
            props.extend([
                (0x88001CF9, Value::Bool(true)),
                (0x88001CB2, Value::Bool(true)),
                (prop::IS_TITLE_TEXT, Value::Bool(true)),
                (0x88001C91, Value::Bool(true)),
                (0x14001CEC, Value::U32(1083179008)),
                (0x88001CFF, Value::Bool(true)),
                (prop::LAYOUT_ALIGNMENT_IN_PARENT, Value::U32(0)),
                (prop::LAYOUT_ALIGNMENT_SELF, Value::U32(12)),
                (prop::LAYOUT_MAX_WIDTH, float(12.0)),
            ]);
        } else {
            props.push((prop::LAYOUT_MAX_WIDTH, float(if at.is_some() { AREA_WIDTH } else { 13.0 })));
            props.extend(offsets(at.unwrap_or((0, 1800))));
            props.push((prop::LAYOUT_ALIGNMENT_SELF, Value::U32(9)));
        }
        self.add(jcid::OUTLINE, props)
    }
}

/// Turns the body's paragraphs into nested outline elements, by indent.
fn body_elements<'a>(w: &mut PageWriter, blocks: impl IntoIterator<Item = &'a Block>) -> Vec<ExGuid> {
    // Each item: its depth, the element or rich text, its list, and children.
    struct Item {
        depth: i32,
        id: ExGuid,
        list: Option<(u16, u16)>,
        children: Vec<ExGuid>,
    }
    let mut stack: Vec<Item> = vec![];
    let mut top = vec![];
    let close = |w: &mut PageWriter, item: Item, stack: &mut Vec<Item>, top: &mut Vec<ExGuid>| {
        let id = w.wrap(item.id, item.list, item.children);
        match stack.last_mut() {
            Some(parent) => parent.children.push(id),
            None => top.push(id),
        }
    };
    for b in blocks {
        let (depth, parts) = match b {
            Block::Para(p) => (depth(p), w.paragraph(p)),
            Block::Table(t) => {
                let table = w.table(t);
                (0, vec![(w.element(vec![table], vec![], None), None)])
            }
        };
        for (id, list) in parts {
            while stack.last().is_some_and(|s| s.depth >= depth) {
                let item = stack.pop().unwrap();
                close(w, item, &mut stack, &mut top);
            }
            stack.push(Item { depth, id, list, children: vec![] });
        }
    }
    while let Some(item) = stack.pop() {
        close(w, item, &mut stack, &mut top);
    }
    top
}

/// A table's column widths in half inches.
fn column_widths(t: &Table, columns: usize) -> Vec<f32> {
    (0..columns).map(|i| t.widths.get(i).map_or(1.5, |w| *w as f32 / 720.).max(0.3)).collect()
}
fn width_bytes(widths: &[f32]) -> Value {
    let mut out = vec![widths.len() as u8];
    out.extend(widths.iter().flat_map(|w| w.to_le_bytes()));
    Value::Bytes(out)
}
fn plain(p: &Paragraph) -> String {
    p.runs.iter().map(|r| r.1.as_str()).collect()
}

/// Splits off the title and date lines the importer puts at the top of a
/// page. The title follows the first line if it was edited.
fn page_body(page: &Page) -> (String, &[Block]) {
    let mut blocks = page.blocks.as_slice();
    let mut title = page.title.clone();
    if let Some(Block::Para(p)) = blocks.first() {
        if p.runs.first().is_some_and(|(f, _)| f.size == 400 && f.face == "Calibri Light") {
            let t = plain(p).trim().to_owned();
            if !t.is_empty() {
                title = t;
            }
            blocks = &blocks[1..];
            if let Some(Block::Para(p)) = blocks.first() {
                if p.runs.first().is_some_and(|(f, _)| f.size == 180 && f.color == Some(0x767676)) {
                    blocks = &blocks[1..];
                }
            }
        }
    }
    (title, blocks)
}

fn page_metadata(w: &mut PageWriter, title: &str, level: i32, guid: Guid, created: u64) -> ExGuid {
    w.add(
        jcid::PAGE_METADATA,
        vec![
            (prop::CACHED_TITLE_STRING, text(title)),
            (prop::NOTEBOOK_MANAGEMENT_ENTITY_GUID, Value::Bytes(guid.to_vec())),
            (prop::PAGE_LEVEL, Value::U32(level.clamp(1, 3) as u32)),
            (prop::SCHEMA_READ, Value::U32(40)),
            (prop::SCHEMA_WRITE, Value::U32(40)),
            (prop::TOPOLOGY_CREATION_TIME_STAMP, Value::U64(created)),
        ],
    )
}

/// A 32-pixel document icon (a page with a folded corner) for attached
/// files.
fn file_icon() -> Vec<u8> {
    use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
    let Some(mut pixmap) = Pixmap::new(32, 32) else { return vec![] };
    let mut page = PathBuilder::new();
    page.move_to(7.5, 2.5);
    page.line_to(19.5, 2.5);
    page.line_to(25.5, 8.5);
    page.line_to(25.5, 29.5);
    page.line_to(7.5, 29.5);
    page.close();
    let mut corner = PathBuilder::new();
    corner.move_to(19.5, 2.5);
    corner.line_to(19.5, 8.5);
    corner.line_to(25.5, 8.5);
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color(Color::WHITE);
    if let (Some(page), Some(corner)) = (page.finish(), corner.finish()) {
        pixmap.fill_path(&page, &paint, FillRule::Winding, Transform::identity(), None);
        paint.set_color(Color::from_rgba8(110, 110, 110, 255));
        let stroke = Stroke { width: 1.0, ..Default::default() };
        pixmap.stroke_path(&page, &paint, &stroke, Transform::identity(), None);
        pixmap.stroke_path(&corner, &paint, &stroke, Transform::identity(), None);
    }
    pixmap.encode_png().unwrap_or_default()
}

/// The revision holding a page's (empty) version history, in its own
/// context, as OneNote writes it.
fn version_history(context: Guid) -> Revision {
    let node = ExGuid { guid: context, n: 2 };
    let metadata = ExGuid { guid: context, n: 3 };
    let object = |oid, jcid, props| Object { oid, jcid, props, file: None };
    Revision {
        objects: vec![
            object(metadata, jcid::VERSION_HISTORY_METADATA, vec![
                (prop::SCHEMA_READ, Value::U32(40)),
                (prop::SCHEMA_WRITE, Value::U32(40)),
            ]),
            object(node, jcid::VERSION_HISTORY, vec![]),
        ],
        roots: vec![(node, 1), (metadata, 2)],
        context: Some(ExGuid { guid: context, n: 1 }),
    }
}

/// A page's object space, and what the section needs to list it.
struct WrittenPage {
    space: Space,
    files: Vec<(Guid, Vec<u8>)>,
    title: String,
    level: i32,
    guid: Guid,
    created: u64,
}

/// How far the page's text is from the left of the page, in twips: the
/// title's outline offset.
pub const TEXT_LEFT: i32 = 720;
/// Four inches in OneNote's half-inch units.
const AREA_WIDTH: f32 = 8.0;

fn write_page(page: &Page) -> WrittenPage {
    let mut w = PageWriter::new();
    let (title, body) = page_body(page);
    let title_node = w.title(&title);
    use crate::onenote::area_origin;
    let mut elements = body_elements(&mut w, body.iter().filter(|b| area_origin(b).is_none()));
    // Always keep the body first, even when all text is in separate outlines.
    if elements.is_empty() && body.iter().any(|b| area_origin(b).is_some()) {
        elements = body_elements(&mut w, &[Block::Para(Paragraph::default())]);
    }
    let mut page_children = vec![];
    if !elements.is_empty() {
        page_children.push(w.outline(elements, false, None));
    }
    for blocks in body.chunk_by(|a, b| area_origin(a) == area_origin(b)) {
        let Some(at) = area_origin(&blocks[0]) else { continue };
        let elements = body_elements(&mut w, blocks);
        if !elements.is_empty() {
            page_children.push(w.outline(elements, false, Some(at)));
        }
    }
    // Pictures placed freely are on the page itself, wherever their
    // paragraph is (the title's included).
    for b in &page.blocks {
        if let Block::Para(p) = b {
            for pic in p.extra.images.iter().filter(|p| p.at.is_some()) {
                if let Some(img) = w.picture(pic) {
                    page_children.push(img);
                }
            }
        }
    }
    let mut page_props = vec![
        (prop::LAST_MODIFIED_TIME, Value::U32(w.now)),
        (prop::ELEMENT_CHILD_NODES, Value::Objects(page_children)),
        (prop::STRUCTURE_ELEMENT_CHILD_NODES, Value::Objects(vec![title_node])),
    ];
    {
        // The page size, margins and author OneNote gives its own pages.
        let f = Value::U32;
        page_props.extend([
            (0x08001CDC, Value::Bool(true)),
            (0x08001C8E, Value::Bool(true)),
            (0x14001C4C, f(1065353216)),
            (0x14001C4D, f(1065353216)),
            (0x14001C4E, f(1073741824)),
            (0x14001C4F, f(1073741824)),
            (0x14001C01, f(1101499728)),
            (0x14001C02, f(1101922304)),
            (0x14001C9E, f(1056964608)),
            (0x14001C9F, f(1056964608)),
            (0x14001CA0, f(1048576000)),
            (0x14001CA1, f(1048576000)),
            (prop::AUTHOR, text("Wordpad++")),
            (prop::AUTHOR_INITIALS, text("W")),
            (prop::AUTHOR_ORIGINAL, Value::Object(w.author)),
            (prop::AUTHOR_MOST_RECENT, Value::Object(w.author)),
            (0x08001C92, Value::Bool(false)),
            (0x14001D0F, f(1065353216)),
            (0x14001D10, f(1053609165)),
        ]);
    }
    let page_node = w.add(jcid::PAGE, page_props);
    // OneNote keeps each page's version history in a context of its own,
    // which the page manifest names.
    let history = new_guid();
    let manifest = w.add(
        jcid::PAGE_MANIFEST,
        vec![
            (prop::CONTENT_CHILD_NODES, Value::Objects(vec![page_node])),
            (prop::VERSION_HISTORY_CONTEXTS, Value::Contexts(vec![ExGuid { guid: history, n: 1 }])),
        ],
    );
    let revision_metadata = w.add(
        jcid::REVISION_METADATA,
        vec![
            (prop::AUTHOR_MOST_RECENT, Value::Object(w.author)),
            (prop::LAST_MODIFIED_TIME_STAMP, Value::U64(filetime())),
        ],
    );
    let guid = page.origin.id.unwrap_or_else(new_guid);
    // Keep the page's original date across Save As. The revision above
    // still records the current modification time.
    let created = page.blocks.first().and_then(|b| match b {
        Block::Para(p) => p.extra.note_created,
        _ => None,
    })
    .and_then(|unix| unix.checked_add(11_644_473_600))
    .and_then(|s| u64::try_from(s).ok())
    .and_then(|s| s.checked_mul(10_000_000))
    .unwrap_or_else(filetime);
    let metadata = page_metadata(&mut w, &title, page.level, guid, created);
    WrittenPage {
        space: Space {
            gosid: ExGuid { guid: new_guid(), n: 1 },
            revisions: vec![
                Revision::new(w.objects, vec![(manifest, 1), (metadata, 2), (revision_metadata, 4)]),
                version_history(history),
            ],
        },
        files: w.files,
        title,
        level: page.level,
        guid,
        created,
    }
}

/// A section file. Returns its bytes and its file GUID, which a notebook's
/// table of contents refers to.
pub fn section_file(section: &Section, password: Option<&Password>) -> Result<(Vec<u8>, Guid)> {
    section_file_in(section, None, password)
}

/// A section file, in a notebook when `notebook` names the table of
/// contents beside it and the section's file name.
fn section_file_in(section: &Section, notebook: Option<(Guid, &str)>, password: Option<&Password>) -> Result<(Vec<u8>, Guid)> {
    let mut pages: Vec<WrittenPage> = section.pages.iter().map(write_page).collect();
    if pages.is_empty() {
        pages.push(write_page(&Page {
            title: "Untitled page".into(),
            level: 1,
            blocks: vec![],
            origin: Default::default(),
        }));
    }
    section_from_pages(section.color, pages, notebook, password)
}

/// A section file holding pages already written.
fn section_from_pages(color: Option<u32>, pages: Vec<WrittenPage>, notebook: Option<(Guid, &str)>, password: Option<&Password>) -> Result<(Vec<u8>, Guid)> {
    let mut w = PageWriter::new();
    let metadata: Vec<ExGuid> = pages
        .iter()
        .map(|p| page_metadata(&mut w, &p.title, p.level, p.guid, p.created))
        .collect();
    let created = filetime();
    let series = w.add(
        jcid::PAGE_SERIES,
        vec![
            (
                prop::CHILD_GRAPH_SPACE_ELEMENT_NODES,
                Value::Spaces(pages.iter().map(|p| p.space.gosid).collect()),
            ),
            (prop::META_DATA_OBJECTS_ABOVE_GRAPH_SPACE, Value::Objects(metadata)),
            (prop::NOTEBOOK_MANAGEMENT_ENTITY_GUID, Value::Bytes(new_guid().to_vec())),
            (prop::TOPOLOGY_CREATION_TIME_STAMP, Value::U64(created)),
        ],
    );
    let section_node = w.add(
        jcid::SECTION,
        vec![
            (prop::ELEMENT_CHILD_NODES, Value::Objects(vec![series])),
            (prop::NOTEBOOK_MANAGEMENT_ENTITY_GUID, Value::Bytes(new_guid().to_vec())),
            (prop::TOPOLOGY_CREATION_TIME_STAMP, Value::U64(created)),
        ],
    );
    let mut meta = vec![
        (prop::SCHEMA_READ, Value::U32(40)),
        (prop::SCHEMA_WRITE, Value::U32(40)),
    ];
    if let Some(c) = color {
        meta.push((prop::SECTION_COLOR, Value::U32(colorref(Some(c)))));
    }
    let section_meta = w.add(jcid::SECTION_METADATA, meta);
    // The author object is only for pages.
    w.objects.retain(|o| o.jcid != jcid::AUTHOR);
    let mut spaces = vec![Space {
        gosid: ExGuid { guid: new_guid(), n: 1 },
        revisions: vec![Revision::new(w.objects, vec![(section_node, 1), (section_meta, 2)])],
    }];
    let mut files = vec![];
    for p in pages {
        files.extend(p.files);
        spaces.push(p.space);
    }
    let file_guid = new_guid();
    let id = match notebook {
        Some((toc, name)) => FileId::in_notebook(file_guid, toc, name),
        None => FileId::new(file_guid),
    };
    Ok((write_store(SECTION_FILE, 0x2A, &spaces, &files, false, &id, password)?, file_guid))
}

/// A table of contents listing section files and section group folders.
/// A table of contents entry for the section or group at position `i`.
fn toc_entry(i: usize, name: &str, file: Option<Guid>, color: Option<u32>) -> Vec<(u32, Value)> {
    let mut props = vec![
        // Positions start at 1: OneNote moves a section at 0 to the end.
        (prop::ORDERING_ID, Value::U32(i as u32 + 1)),
        (prop::FOLDER_CHILD_FILENAME, text(name)),
        (prop::SECTION_COLOR, Value::U32(color.map_or(u32::MAX, |c| colorref(Some(c))))),
    ];
    if let Some(g) = file {
        props.insert(0, (prop::FILE_IDENTITY_GUID, Value::Bytes(g.to_vec())));
    }
    props
}

/// A table of contents with the GUID `file`; a section group's names the
/// table of contents of the folder above as its ancestor.
fn toc_file(entries: &[(String, Option<Guid>, Option<u32>)], file: Guid, parent: Option<Guid>) -> Result<Vec<u8>> {
    let mut ids = Ids::new();
    let mut objects = vec![];
    let mut children = vec![];
    for (i, (name, file, color)) in entries.iter().enumerate() {
        let oid = ids.next();
        let props = toc_entry(i, name, *file, *color);
        objects.push(Object { oid, jcid: jcid::TOC_CONTAINER, props, file: None });
        children.push(oid);
    }
    let root = ids.next();
    objects.push(Object {
        oid: root,
        jcid: jcid::TOC_CONTAINER,
        props: vec![(prop::TOC_CHILDREN, Value::Objects(children))],
        file: None,
    });
    let space = Space {
        gosid: ExGuid { guid: new_guid(), n: 1 },
        revisions: vec![Revision::new(objects, vec![(root, 1)])],
    };
    let id = FileId { file, ancestor: parent.unwrap_or([0; 16]), name_crc: 0 };
    // Tables of contents stay readable, in OneNote too.
    write_store(TOC_FILE, 0x1B, &[space], &[], true, &id, None)
}

/// A file name for a section or group, without characters Windows forbids.
fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect();
    let s = s.trim().trim_end_matches('.').to_owned();
    if s.is_empty() { "Section".into() } else { s }
}

/// A section's file name, the first one not in `used`.
fn unused_name(section: &str, used: &mut std::collections::HashSet<String>) -> String {
    let base = safe_name(section);
    let mut name = format!("{base}.one");
    let mut n = 2;
    while !used.insert(name.to_lowercase()) {
        name = format!("{base} ({n}).one");
        n += 1;
    }
    name
}
/// Where `notebook_files` puts sections with these names: their folders and
/// file names.
fn section_paths(names: &[&str]) -> Vec<(Vec<String>, String)> {
    let mut used: HashMap<Vec<String>, std::collections::HashSet<String>> = HashMap::new();
    names
        .iter()
        .map(|name| {
            let mut groups: Vec<String> = name.split(" › ").map(str::to_owned).collect();
            let last = groups.pop().unwrap_or_default();
            let groups: Vec<String> = groups.iter().map(|g| safe_name(g)).collect();
            let file = unused_name(&last, used.entry(groups.clone()).or_default());
            (groups, file)
        })
        .collect()
}

/// Where in a notebook's folder a section is.
fn path_in(dir: &Path, (groups, file): &(Vec<String>, String)) -> std::path::PathBuf {
    groups.iter().fold(dir.to_path_buf(), |d, g| d.join(g)).join(file)
}

/// Why a notebook wasn't saved.
#[derive(Debug)]
pub enum NotSaved {
    /// Another window or program has changed these pages too since they were
    /// read, so writing them would replace what it wrote.
    Changed(Vec<ChangedPage>),
    Failed(String),
}
#[derive(Debug, Clone)]
pub struct ChangedPage {
    pub id: Guid,
    pub title: String,
    /// What the file says for it now; None if it is no longer there.
    pub now: Option<Seen>,
}
/// Asks whether to save these pages anyway: a heading, and what would happen.
pub fn ask_about(pages: &[ChangedPage]) -> (&'static str, &'static str) {
    let deleted = pages.iter().filter(|p| p.now.is_none()).count();
    match deleted {
        0 => ("Replace the other version?", "Replace what it wrote with your version? The other version stays in File > Versions."),
        n if n == pages.len() => ("Put it back?", if n == 1 { "Put your version of it back in the notebook?" } else { "Put your versions of them back in the notebook?" }),
        _ => ("Save your versions?", "Save your versions of all of them? Those that were changed keep the other version in File > Versions, and the deleted ones come back."),
    }
}
impl From<String> for NotSaved {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}
impl From<&str> for NotSaved {
    fn from(why: &str) -> Self {
        Self::Failed(why.into())
    }
}
impl std::fmt::Display for NotSaved {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Failed(why) => f.write_str(why),
            Self::Changed(pages) => {
                let (deleted, changed): (Vec<_>, Vec<_>) = pages.iter().partition(|p| p.now.is_none());
                let names = |pages: &[&ChangedPage]| {
                    let names: Vec<String> = pages.iter().take(5).map(|p| format!("\u{201c}{}\u{201d}", p.title)).collect();
                    names.join(", ") + &if pages.len() > 5 { format!(" and {} more", pages.len() - 5) } else { String::new() }
                };
                if !changed.is_empty() {
                    write!(f, "Another window or program has changed {} since you opened the notebook.", names(&changed))?;
                }
                if !deleted.is_empty() {
                    let gap = if changed.is_empty() { "" } else { " " };
                    write!(f, "{gap}Another window or program has deleted or moved {}, which you have changed.", names(&deleted))?;
                }
                Ok(())
            }
        }
    }
}

/// A section of an open notebook, to save where it is.
pub struct Kept {
    pub section: Section,
    /// Its name in the notebook on disk.
    pub was: String,
    /// The pages it had when it was opened or last saved.
    pub known: Vec<Guid>,
    /// It has another password, so it wasn't opened: its file stays as it is.
    pub closed: bool,
}
/// A package's sections as `list` has them, with those another program added
/// to its file since it was opened, and the pages it had then.
fn with_added(path: &Path, mut list: Vec<Section>, sections: &[Kept], unread: bool, sources: &Sources, password: Option<&Password>) -> Result<(Vec<Section>, Vec<Guid>)> {
    let known: Vec<Guid> = sections.iter().flat_map(|s| s.known.iter().copied()).collect();
    let ours: std::collections::HashSet<Guid> = known.iter().copied().chain(list.iter().flat_map(page_ids)).collect();
    if unread || sources.has_others(&ours) {
        let now = crate::onenote::open(path, password).unwrap_or_else(|| Err("The package can no longer be read.".into()))?;
        for s in now {
            let ids = page_ids(&s);
            let new = if ids.is_empty() { !sections.iter().any(|k| k.was == s.name) } else { !ids.iter().any(|id| ours.contains(id)) };
            if new && crate::onenote::is_closed(&s) {
                return Err("Another program added a section with a different password to this package, so saving would lose it. Use Save as to save a copy.".into());
            }
            if new {
                list.push(s);
            }
        }
    }
    Ok((list, known))
}
/// The pages of a section that have a place in its file.
pub fn page_ids(section: &Section) -> Vec<Guid> {
    section.pages.iter().filter_map(|p| p.origin.id).collect()
}
impl Kept {
    /// Whether it has changes to save.
    fn changed(&self) -> bool {
        self.section.pages.iter().any(|p| !p.origin.clean) || page_ids(&self.section) != self.known
    }
}
/// A section's file with its changes. What Wordpad++ doesn't show stays,
/// and a page that changed keeps what it was as a version. Files that can't
/// be changed that way are written anew.
fn changed_file(sources: &Sources, section: &Section, known: Option<&[Guid]>, password: Option<&Password>) -> std::result::Result<Vec<u8>, NotSaved> {
    let (data, all) = match sources.section(section, known, password) {
        Ok(data) => (data, false),
        Err(NotSaved::Changed(pages)) => return Err(NotSaved::Changed(pages)),
        Err(NotSaved::Failed(_)) => {
            if known.is_some_and(|k| !sources.as_read(section, k)) {
                return Err(format!("The section \u{201c}{}\u{201d} was changed by another program, in a way that Wordpad++ can't add your changes to without losing the others. Nothing was saved. Use Save as to save a copy.", section.name).into());
            }
            (section_file(section, password)?.0, true)
        }
    };
    if known.is_some() {
        sources.wrote(&data, section, all, password);
    }
    Ok(data)
}

/// Saves an open notebook to the files it came from. In a notebook folder
/// only the sections with changes are written, or `all` of them when the
/// password changed. A section keeps its identity in the notebook, and what
/// its file held before goes to the History folder. Returns what the pages
/// written say in their files now.
pub fn write_in_place(path: &Path, sections: &[Kept], password: Option<&Password>, all: bool) -> std::result::Result<Vec<(Guid, Option<Seen>)>, NotSaved> {
    let _turn = crate::drafts::turn(path);
    // A file that another program writes while this is made is merged again.
    for _ in 0..5 {
        if let Some(written) = try_in_place(path, sections, password, all)? {
            return Ok(written);
        }
    }
    Err("Another program keeps changing the notebook, so it wasn't saved. Try again in a moment, or use Save as.".into())
}
/// None when a file was changed in the meantime: nothing was written.
fn try_in_place(path: &Path, sections: &[Kept], password: Option<&Password>, all: bool) -> std::result::Result<Option<Vec<(Guid, Option<Seen>)>>, NotSaved> {
    // Nothing to save: leave the files alone.
    if !all && sections.iter().all(|s| !s.changed() && s.was == s.section.name) && path.exists() {
        return Ok(Some(vec![]));
    }
    // A section that wasn't opened has nothing that could be changed.
    if let Some(s) = sections.iter().find(|s| s.closed && s.changed()) {
        return Err(format!("The section \u{201c}{}\u{201d} has a different password and wasn't opened, so changes to it can't be saved. Nothing was saved.", s.section.name).into());
    }
    // The file's own format, whatever its name ends with.
    let ext = crate::onenote::format(path)
        .ok_or_else(|| format!("{} is no longer a OneNote file, so the notebook can't be saved there. Use Save as to save it.", path.display()))?;
    if ext != "onetoc2" {
        if sections.iter().any(|s| s.closed) {
            return Err("A section of this package has a different password and wasn't opened, so saving would lose it. Use Save as to save the others.".into());
        }
        let list: Vec<Section> = sections.iter().map(|s| s.section.clone()).collect();
        let before = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!("{} is no longer there: it was moved or deleted. Use Save as to save the notebook.", path.display()).into());
            }
            Err(e) => return Err(format!("{} could not be read, so the notebook can't be saved there. Use Save as to save a copy.\n\n{e}", path.display()).into()),
        };
        if ext == "onepkg" {
            let files = crate::onenote::sections_in(&before).unwrap_or_default();
            let count = files.len();
            let sources = Sources::read(files, password);
            let (list, known) = with_added(path, list, sections, sources.len() < count, &sources, password)?;
            let data = cabinet(&list, Some((&sources, Some(&known))), password, cab::CompressionType::MsZip)?;
            return Ok(replace(&[(path.to_path_buf(), before, data)], password)?.then(|| sources.written()));
        }
        let sources = Sources::read(vec![before.clone()], password);
        let known: Vec<Guid> = sections.iter().flat_map(|s| s.known.iter().copied()).collect();
        let mut data = changed_file(&sources, &merged(path, &list), Some(&known), password)?;
        keep_identity(&mut data, &before);
        return Ok(replace(&[(path.to_path_buf(), before, data)], password)?.then(|| sources.written()));
    }
    let dir = path.parent().ok_or("The notebook's folder is missing.")?;
    let at = |p: &(Vec<String>, String)| path_in(dir, p);
    let old = section_paths(&sections.iter().map(|s| s.was.as_str()).collect::<Vec<_>>());
    let new = section_paths(&sections.iter().map(|s| s.section.name.as_str()).collect::<Vec<_>>());
    // Make everything first, so a failure leaves the notebook as it was.
    let mut writes = vec![];
    let mut written = vec![];
    let mut changed = vec![];
    for (i, s) in sections.iter().enumerate() {
        let (from, to) = (at(&old[i]), at(&new[i]));
        let rewrite = !s.closed && (s.changed() || all);
        if !rewrite && from == to {
            continue;
        }
        let before = std::fs::read(&from)
            .map_err(|e| format!("The section \"{}\" could not be read from the notebook's folder, so it can't be saved there. Use Save as to save a copy.\n\n{e}", s.was))?;
        if from != to {
            // Giving it another name changes a part of its first lines, so they
            // have to be those of a section, and of the one that was opened.
            let whole = before.len() >= 1024 && before[..16] == guid(SECTION_FILE);
            // Its pages can't be looked at, so nothing else may have changed.
            if whole && s.closed && s.known != [fingerprint(&before)] {
                return Err(format!("{} has changed since the notebook was opened. It has a different password, so Wordpad++ can't tell whether it is still the section \u{201c}{}\u{201d}. Nothing was renamed or saved. Open the notebook again and look at that section before you rename it.", from.display(), s.was).into());
            }
            let other = || {
                let known: std::collections::HashSet<Guid> = s.known.iter().copied().collect();
                let sources = Sources::read(vec![before.clone()], password);
                // One that had no pages has none still, which takes reading it.
                sources.len() == 0 || if known.is_empty() { sources.has_pages() } else { sources.has_others(&known) }
            };
            if !whole || !s.closed && other() {
                return Err(format!("{} isn't the section \u{201c}{}\u{201d} any more that was opened: another program has replaced or damaged it. Nothing was renamed or saved. Look at that file, or use Save as to save a copy of the notebook.", from.display(), s.was).into());
            }
        }
        let mut data = if rewrite {
            let sources = Sources::read(vec![before.clone()], password);
            match changed_file(&sources, &s.section, Some(&s.known), password) {
                Ok(data) => {
                    written.extend(sources.written());
                    data
                }
                // Tell about those of every section at once.
                Err(NotSaved::Changed(pages)) => {
                    changed.extend(pages);
                    continue;
                }
                Err(e) => return Err(e),
            }
        } else {
            before.clone()
        };
        keep_identity(&mut data, &before);
        if from != to {
            if to.exists() && !old.iter().any(|o| at(o) == to) && !same_file_name(&from, &to) {
                return Err(format!("The notebook already has a file named \"{}\". Choose another name for the section.", new[i].1).into());
            }
            data[NAME_CRC].copy_from_slice(&name_crc(&new[i].1).to_le_bytes());
        }
        writes.push((from, to, before, data));
    }
    if !changed.is_empty() {
        return Err(NotSaved::Changed(changed));
    }
    let (kept, moved): (Vec<_>, Vec<_>) = writes.iter().cloned().partition(|w| w.0 == w.1);
    let renamed = !moved.is_empty();
    for (from, ..) in &moved {
        crate::history::keep_copy(from, password);
    }
    let kept: Vec<_> = kept.into_iter().map(|w| (w.1, w.2, w.3)).collect();
    if moved.iter().any(|w| !is_still(&w.0, &w.2)) || !replace(&kept, password)? {
        return Ok(None);
    }
    if renamed {
        let list: Vec<_> = new.iter().zip(sections).map(|((g, f), s)| (g.as_slice(), f.as_str(), s.section.color)).collect();
        // What each new name holds now: nothing, or a section that gets
        // another name as well.
        let held = |to: &Path| moved.iter().find(|w| w.0 == to || same_file_name(&w.0, to)).map(|w| w.2.as_slice());
        let mut done = Done::default();
        for (path, before, data) in &kept {
            done.wrote(path, Some(before), data);
        }
        let written = moved.iter().try_for_each(|(_, to, _, data)| {
            if let Some(folder) = to.parent().filter(|f| !f.is_dir()) {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
                done.folders.push(folder.to_path_buf());
            }
            if !crate::files::replace(to, data, held(to).map_or(Holds::Nothing, Holds::of))? {
                return Err(format!("Another program has just written {}, so the sections weren't renamed. Save again.", to.display()));
            }
            done.wrote(to, held(to), data);
            Ok(())
        });
        if let Err(e) = written.and_then(|_| write_contents(dir, Some(path), &list, None, &mut done)) {
            // All or nothing: the notebook goes back to its old names.
            return Err(done.undo(e).into());
        }
        // The old names go last, when all else is there.
        let mut stay = vec![];
        for (from, to, before, _) in &moved {
            if same_file_name(from, to) {
                let _ = std::fs::rename(from, to);
            } else if !new.iter().any(|n| at(n) == *from) {
                match crate::swap::remove_known(from, before) {
                    Ok(true) => {}
                    Ok(false) => stay.push(format!("{}: another program changed it", from.display())),
                    Err(e) => stay.push(format!("{}: {e}", from.display())),
                }
                // A section group that is now empty goes with its last section.
                if let Some(folder) = from.parent().filter(|f| *f != dir) {
                    remove_empty_group(folder);
                }
            }
        }
        if !stay.is_empty() {
            return Err(format!("The sections were renamed, but files with the old names were kept:\n\n{}", stay.join("\n")).into());
        }
    } else {
        mend_contents(dir, 0);
    }
    Ok(Some(written))
}
/// What was written so far, to take it back if the rest can't be.
#[derive(Default)]
struct Done {
    /// Each file, what it held, if it was there, and what it got.
    files: Vec<(std::path::PathBuf, Option<Vec<u8>>, Holds)>,
    folders: Vec<std::path::PathBuf>,
}
impl Done {
    fn wrote(&mut self, path: &Path, was: Option<&[u8]>, now: &[u8]) {
        self.files.push((path.to_path_buf(), was.map(<[u8]>::to_vec), Holds::of(now)));
    }
    /// Gives every file back what it held, the last one first. One that holds
    /// something else than what it got is another program's by now, and stays.
    /// Returns why all this, with what couldn't be taken back.
    fn undo(self, why: String) -> String {
        #[cfg(test)]
        if let Some(f) = BEFORE_UNDO.take() {
            f();
        }
        let mut stuck = String::new();
        for (path, was, now) in self.files.iter().rev() {
            let back = match was {
                Some(was) => crate::files::replace(path, was, *now),
                None => crate::swap::remove_holding(path, *now).map_err(|e| e.to_string()),
            };
            match back {
                Ok(true) => {}
                Ok(false) => stuck += &format!("\n{}: another program changed it", path.display()),
                Err(e) => stuck += &format!("\n{}: {e}", path.display()),
            }
        }
        for folder in self.folders.iter().rev() {
            // Only if it is empty.
            let _ = std::fs::remove_dir(folder);
        }
        if stuck.is_empty() { why } else { format!("{why}\n\nThese files couldn't be given back what they held before, so look at them:{stuck}") }
    }
}
#[cfg(test)]
thread_local! {
    /// Happens right before something is taken back, for a test.
    pub static BEFORE_UNDO: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}
/// Removes the folder of a section group if there is nothing in it but its
/// table of contents.
fn remove_empty_group(folder: &Path) {
    let Ok(left) = std::fs::read_dir(folder).and_then(|all| all.map(|f| f.map(|f| f.path())).collect::<std::io::Result<Vec<_>>>()) else { return };
    let contents = |f: &std::path::PathBuf| f.is_file() && crate::files::extension(f) == "onetoc2" && crate::onenote::format(f) == Some("onetoc2");
    if left.iter().all(contents) && left.iter().all(|f| std::fs::remove_file(f).is_ok()) {
        // Only if it is empty.
        let _ = std::fs::remove_dir(folder);
    }
}
/// Whether every one of these sections has its file in the notebook at
/// `path`, so `save_in_place` can save them there.
pub fn fits(path: &Path, sections: &[Section]) -> bool {
    let names: Vec<&str> = sections.iter().map(|s| s.name.as_str()).collect();
    crate::onenote::format(path) != Some("onetoc2")
        || path.parent().is_some_and(|dir| {
            section_paths(&names).iter().all(|p| path_in(dir, p).is_file())
        })
}
/// Names that differ in case only are one file on Windows and macOS.
fn same_file_name(a: &Path, b: &Path) -> bool {
    !cfg!(all(unix, not(target_os = "macos"))) && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}
/// Whether a file still holds this.
fn is_still(path: &Path, data: &[u8]) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == data.len() as u64) && std::fs::read(path).is_ok_and(|b| b == data)
}
/// Writes files, keeping a copy of what each held: its path, that, and its
/// new contents. False, with nothing written, if one holds something else.
fn replace(files: &[(std::path::PathBuf, Vec<u8>, Vec<u8>)], password: Option<&Password>) -> Result<bool> {
    for (path, ..) in files {
        crate::history::keep_copy(path, password);
    }
    if files.iter().any(|(path, before, _)| !is_still(path, before)) {
        return Ok(false);
    }
    let mut done = Done::default();
    for (path, before, data) in files {
        // Looked at again right before writing.
        match crate::files::replace(path, data, Holds::of(before)) {
            Ok(true) => done.wrote(path, Some(before), data),
            Ok(false) if done.files.is_empty() => return Ok(false),
            Ok(false) => return Err(done.undo(format!("Another program changed {} while the notebook was being saved, so nothing was saved. Save again to add your changes.", path.display()))),
            Err(e) => return Err(done.undo(format!("{} could not be saved. If it is open in OneNote, close the notebook there and try again. A read-only file needs Save as.\n\n{e}", path.display()))),
        }
    }
    Ok(true)
}
/// Writes a section with the pages another device added, in place of `was`.
/// False if it holds something else by now.
pub fn replace_section(path: &Path, was: Vec<u8>, mut data: Vec<u8>, password: Option<&Password>) -> Result<bool> {
    keep_identity(&mut data, &was);
    replace(&[(path.to_path_buf(), was, data)], password)
}
/// Lists the sections that the table of contents `other` has beside those in
/// `toc`, if their files are there.
pub fn add_listed(toc: &Path, other: &Path) -> Result<()> {
    let dir = toc.parent().ok_or("The notebook's folder is missing.")?;
    let mut all = crate::onenote::import_notebook(toc, None)?;
    let count = all.len();
    for s in crate::onenote::import_notebook(other, None)? {
        if !all.iter().any(|a| a.name == s.name) {
            all.push(s);
        }
    }
    if all.len() > count {
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        let paths = section_paths(&names);
        let list: Vec<_> = paths.iter().zip(&all).filter(|(p, _)| path_in(dir, p).is_file()).map(|((g, f), s)| (g.as_slice(), f.as_str(), s.color)).collect();
        let mut done = Done::default();
        if let Err(e) = write_contents(dir, Some(toc), &list, None, &mut done) {
            return Err(done.undo(e));
        }
    }
    Ok(())
}
const FILE_GUID: std::ops::Range<usize> = 16..32;
/// The table of contents a section belongs to, then its name's checksum.
const ANCESTOR: std::ops::Range<usize> = 128..144;
const NAME_CRC: std::ops::Range<usize> = 144..148;
/// Gives a rewritten section the identity of the file it replaces, so its
/// notebook still knows it.
fn keep_identity(data: &mut [u8], old: &[u8]) {
    if old.len() >= 1024 && old[..16] == guid(SECTION_FILE) {
        for part in [FILE_GUID, ANCESTOR, NAME_CRC] {
            data[part.clone()].copy_from_slice(&old[part]);
        }
    }
}
/// Stands for all that a section file holds, except what a rename changes.
pub fn fingerprint(data: &[u8]) -> Guid {
    let mut hash = <md5::Md5 as md5::Digest>::new();
    md5::Digest::update(&mut hash, data.get(..NAME_CRC.start).unwrap_or(data));
    md5::Digest::update(&mut hash, data.get(NAME_CRC.end..).unwrap_or_default());
    md5::Digest::finalize(hash).into()
}
fn guid_of(file: &Path) -> Option<Guid> {
    let mut head = [0; 32];
    std::io::Read::read_exact(&mut std::fs::File::open(file).ok()?, &mut head).ok()?;
    head[FILE_GUID].try_into().ok()
}
/// Rewrites the tables of contents after a rename: the folder's own, which
/// keeps its identity, and those of its section groups, which come first.
fn write_contents(dir: &Path, own: Option<&Path>, list: &[(&[String], &str, Option<u32>)], parent: Option<Guid>, done: &mut Done) -> Result<()> {
    let toc = own.map_or_else(|| dir.join("Open Notebook.onetoc2"), Path::to_path_buf);
    let was = match std::fs::read(&toc) {
        Ok(was) => Some(was),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", toc.display())),
    };
    let id = was.as_ref().and_then(|w| w.get(FILE_GUID)?.try_into().ok()).unwrap_or_else(new_guid);
    let mut entries = vec![];
    let mut groups: Vec<&str> = vec![];
    for (path, file, color) in list {
        match path.first() {
            None => entries.push(((*file).to_owned(), guid_of(&dir.join(file)), *color)),
            Some(g) if !groups.contains(&g.as_str()) => {
                groups.push(g);
                entries.push((g.clone(), None, None));
            }
            _ => {}
        }
    }
    for g in groups {
        let inside: Vec<_> = list.iter().filter(|s| s.0.first().is_some_and(|n| n == g)).map(|s| (&s.0[1..], s.1, s.2)).collect();
        write_contents(&dir.join(g), None, &inside, Some(id), done)?;
    }
    let data = toc_file(&entries, id, parent)?;
    if !crate::files::replace(&toc, &data, was.as_deref().map_or(Holds::Nothing, Holds::of))? {
        return Err(format!("Another program has just changed {}, so the sections weren't renamed. Save again.", toc.display()));
    }
    done.wrote(&toc, was.as_deref(), &data);
    Ok(())
}

/// Corrects the checksum in the tables of contents that Wordpad++ made before
/// 0.9, which keeps OneNote from finding the notebook. Others stay as they
/// are, and so does one that can't be written now.
fn mend_contents(dir: &Path, depth: usize) {
    for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.path()) {
        if path.is_dir() && depth < 8 {
            mend_contents(&path, depth + 1);
        } else if crate::files::extension(&path) == "onetoc2" {
            let Ok(data) = std::fs::read(&path) else { continue };
            if let Some(mended) = mended(&data) {
                let _ = crate::files::replace(&path, &mended, Holds::of(&data));
            }
        }
    }
}
/// A table of contents with the right checksum, if it has the wrong one that
/// Wordpad++ gave it.
fn mended(data: &[u8]) -> Option<Vec<u8>> {
    let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().unwrap()));
    // One transaction, in a log that ends with its checksum.
    if data.get(..16)? != guid(TOC_FILE) || word(96)? != 1 || word(164)? != 0 {
        return None;
    }
    let (start, size) = (word(160)? as usize, word(168)? as usize);
    let end = start.checked_add(size.checked_sub(20)?)?;
    let log = data.get(start..end)?;
    if word(end)? != 1 || word(end + 4)? != crc32fast::hash(log) {
        return None;
    }
    let mut out = data.to_vec();
    out[end + 4..end + 8].copy_from_slice(&mso_crc32(log).to_le_bytes());
    Some(out)
}

type Basis<'a> = (&'a Sources, Option<&'a [Guid]>);
/// The files of a notebook: relative path and contents. Sections named
/// "Group › Section" go in group folders, each with its own table of
/// contents, as OneNote keeps them. `sources` are the files the sections come
/// from, with the pages they had when they were opened to keep others.
fn notebook_files(sections: &[Section], sources: Option<Basis>, password: Option<&Password>) -> std::result::Result<Vec<(String, Vec<u8>)>, NotSaved> {
    fn add(prefix: &str, sections: Vec<(Vec<String>, &Section)>, parent: Option<Guid>, sources: Option<Basis>, password: Option<&Password>, changed: &mut Vec<ChangedPage>, out: &mut Vec<(String, Vec<u8>)>) -> std::result::Result<(), NotSaved> {
        let toc = new_guid();
        let mut entries = vec![];
        let mut groups: Vec<(String, Vec<(Vec<String>, &Section)>)> = vec![];
        let mut used = std::collections::HashSet::new();
        for (mut path, s) in sections {
            if path.len() > 1 {
                let group = safe_name(&path.remove(0));
                match groups.iter_mut().find(|g| g.0 == group) {
                    Some(g) => g.1.push((path, s)),
                    None => {
                        entries.push((group.clone(), None, None));
                        groups.push((group, vec![(path, s)]));
                    }
                }
                continue;
            }
            if sources.is_some_and(|(from, known)| known.is_some_and(|k| from.lacks(s, k))) {
                // Another program deleted the section, and nothing was
                // changed in it here.
                continue;
            }
            let name = unused_name(path.first().map_or(&s.name, |n| n), &mut used);
            let (data, guid) = match sources {
                Some((from, known)) => {
                    let mut data = match changed_file(from, s, known, password) {
                        // Tell about those of every section at once.
                        Err(NotSaved::Changed(pages)) => {
                            changed.extend(pages);
                            continue;
                        }
                        data => data?,
                    };
                    let id = FileId::in_notebook(new_guid(), toc, &name);
                    id.put(&mut data);
                    (data, id.file)
                }
                None => section_file_in(s, Some((toc, &name)), password)?,
            };
            entries.push((name.clone(), Some(guid), s.color));
            out.push((format!("{prefix}{name}"), data));
        }
        for (group, list) in groups {
            add(&format!("{prefix}{group}/"), list, Some(toc), sources, password, changed, out)?;
        }
        out.push((format!("{prefix}Open Notebook.onetoc2"), toc_file(&entries, toc, parent)?));
        Ok(())
    }
    let list = sections
        .iter()
        .map(|s| (s.name.split(" › ").map(str::to_owned).collect(), s))
        .collect();
    let mut out = vec![];
    let mut changed = vec![];
    add("", list, None, sources, password, &mut changed, &mut out)?;
    if changed.is_empty() { Ok(out) } else { Err(NotSaved::Changed(changed)) }
}

/// The formats a notebook can be saved in, besides documents: extension and
/// the name the save dialog shows. "vault" saves a folder.
pub const NOTEBOOK_FORMATS: [(&str, &str); 4] = [
    ("one", "OneNote section (*.one)"),
    ("onetoc2", "OneNote notebook (*.onetoc2)"),
    ("onepkg", "OneNote package (*.onepkg)"),
    ("vault", "Obsidian vault (folder)"),
];

pub fn is_notebook_format(ext: &str) -> bool {
    NOTEBOOK_FORMATS.iter().any(|f| f.0 == ext)
}

/// The same for a notebook that was opened from the file `from`: what its
/// sections hold that Wordpad++ doesn't show goes along.
pub fn save_copy(path: &Path, ext: &str, sections: &[Section], from: Option<&Path>, password: Option<&Password>) -> Result<std::path::PathBuf> {
    let sources = from.filter(|f| crate::onenote::format(f).is_some() && ext != "vault").map(|f| Sources::of(f, password));
    let sources = sources.as_ref();
    match ext {
        "one" => {
            let section = merged(path, sections);
            let data = match sources {
                Some(from) => {
                    let mut data = changed_file(from, &section, None, password).map_err(|e| e.to_string())?;
                    let id = FileId::new(new_guid());
                    id.put(&mut data);
                    data
                }
                None => section_file(&section, password)?.0,
            };
            crate::files::write_bytes(path, &data).map(|_| path.to_path_buf())
        }
        "onetoc2" => write_notebook(path, notebook_files(sections, sources.map(|s| (s, None)), password).map_err(|e| e.to_string())?),
        "onepkg" => {
            let data = cabinet(sections, sources.map(|s| (s, None)), password, cab::CompressionType::MsZip).map_err(|e| e.to_string())?;
            crate::files::write_bytes(path, &data).map(|_| path.to_path_buf())
        }
        "vault" if password.is_some() => Err(crate::crypt::refusal(ext)),
        "vault" => crate::obsidian::save_vault(path, sections),
        _ => Err(format!("Wordpad++ cannot save notebooks as .{ext}.")),
    }
}

/// Every page in one section, named after its file.
fn merged(path: &Path, sections: &[Section]) -> Section {
    Section {
        name: path.file_stem().map_or_else(|| "Section".into(), |s| s.to_string_lossy().into_owned()),
        color: sections.first().and_then(|s| s.color),
        pages: sections.iter().flat_map(|s| s.pages.clone()).collect(),
    }
}

fn write_notebook(path: &Path, files: Vec<(String, Vec<u8>)>) -> Result<std::path::PathBuf> {
    let dir = notebook_folder(path)?;
    for (name, data) in files {
        let target = dir.join(&name);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        crate::files::write_new(&target, &data)?;
    }
    Ok(dir.join("Open Notebook.onetoc2"))
}

/// The folder for a new notebook saved as `path` (…/Name.onetoc2 →
/// …/Name/).
pub fn notebook_folder(path: &Path) -> Result<std::path::PathBuf> {
    let parent = path.parent().ok_or("Choose a folder for the notebook.")?;
    let stem = path.file_stem().ok_or("Choose a name for the notebook.")?;
    new_folder(parent.join(stem))
}
/// `dir`, if a notebook or vault can be made there.
pub fn new_folder(dir: std::path::PathBuf) -> Result<std::path::PathBuf> {
    if dir.exists()
        && std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err(format!(
            "The folder \"{}\" already exists and is not empty. Choose another name for the notebook.",
            dir.display()
        ));
    }
    Ok(dir)
}

/// A notebook package without compression, for crash-recovery drafts. The
/// cab crate compresses at the slowest level, so this writes about 30 times
/// and reads about 4 times faster, at the cost of a larger file.
pub fn draft_package_bytes(sections: &[Section], password: Option<&Password>) -> Result<Vec<u8>> {
    cabinet(sections, None, password, cab::CompressionType::None).map_err(|e| e.to_string())
}

fn cabinet(sections: &[Section], sources: Option<Basis>, password: Option<&Password>, compression: cab::CompressionType) -> std::result::Result<Vec<u8>, NotSaved> {
    let files = notebook_files(sections, sources, password)?;
    let mut builder = cab::CabinetBuilder::new();
    {
        let folder = builder.add_folder(compression);
        for (name, _) in &files {
            folder.add_file(name.replace('/', "\\"));
        }
    }
    let mut writer = builder
        .build(std::io::Cursor::new(Vec::new()))
        .map_err(|e| e.to_string())?;
    let mut i = 0;
    while let Some(mut file) = writer.next_file().map_err(|e| e.to_string())? {
        std::io::Write::write_all(&mut file, &files[i].1).map_err(|e| e.to_string())?;
        i += 1;
    }
    Ok(writer.finish().map_err(|e| e.to_string())?.into_inner())
}

/// The image type from a picture's first bytes, with OneNote's extension.
fn image_extension(data: &[u8]) -> Option<&'static str> {
    Some(if data.starts_with(b"\x89PNG") {
        ".png"
    } else if data.starts_with(&[0xFF, 0xD8]) {
        ".jpg"
    } else if data.starts_with(b"GIF8") {
        ".gif"
    } else if data.starts_with(b"BM") {
        ".bmp"
    } else {
        return None;
    })
}

/// The name and contents of an attached file; None for an object of another
/// program.
pub fn attached_file(a: &crate::odt::Attachment) -> Option<(String, Vec<u8>)> {
    package_parts(&package_native(&a.data)?)
}
/// The name and contents of an attached recording, to play it.
pub fn recording(a: &crate::odt::Attachment) -> Option<(String, Vec<u8>)> {
    attached_file(a).filter(|f| crate::files::recording(&f.0).is_some())
}
/// The recordings being played, in a folder only this user can read.
static PLAYED: std::sync::Mutex<Option<tempfile::TempDir>> = std::sync::Mutex::new(None);
/// Puts a recording in a temporary file for another program to play. It is
/// there until `forget_played`, since the notebook can be encrypted.
pub fn play_file(name: &str, data: &[u8]) -> Result<std::path::PathBuf> {
    let mut played = PLAYED.lock().unwrap_or_else(|e| e.into_inner());
    if played.is_none() {
        *played = Some(tempfile::Builder::new().prefix("Wordpad++ ").tempdir().map_err(|e| e.to_string())?);
    }
    let digest: String = md5::Md5::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    let dir = played.as_ref().unwrap().path().join(digest);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(safe_name(name));
    if !file.exists() {
        crate::files::write_bytes(&file, data)?;
    }
    Ok(file)
}
/// Removes the recordings that were played, when Wordpad++ closes.
pub fn forget_played() {
    PLAYED.lock().unwrap_or_else(|e| e.into_inner()).take();
}
/// The OLE 1 native data in a package attachment.
fn package_native(data: &[u8]) -> Option<Vec<u8>> {
    #[cfg(not(windows))]
    use crate::linux::package;
    #[cfg(windows)]
    use crate::package;
    package::native_of(data)
}
/// The file name and contents in OLE 1 package native data: a signature,
/// the label, the source path, a reserved word, the temporary path with its
/// length, then the file's size and bytes.
fn package_parts(native: &[u8]) -> Option<(String, Vec<u8>)> {
    let mut at = 2usize;
    let mut c_str = || -> Option<String> {
        let end = native.get(at..)?.iter().position(|&b| b == 0)? + at;
        let s = String::from_utf8_lossy(&native[at..end]).into_owned();
        at = end + 1;
        Some(s)
    };
    let label = c_str()?;
    let _source = c_str()?;
    let word = |at: usize| Some(u32::from_le_bytes(native.get(at..at + 4)?.try_into().ok()?) as usize);
    at += 4;
    at += 4 + word(at)?;
    let size = word(at)?;
    at += 4;
    let data = native.get(at..at.checked_add(size)?)?.to_vec();
    let name = Path::new(&label.replace('\\', "/"))
        .file_name()
        .map_or(label.clone(), |n| n.to_string_lossy().into_owned());
    Some((name, data))
}
