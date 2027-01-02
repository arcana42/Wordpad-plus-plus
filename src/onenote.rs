//! OneNote section (.one) import.
//!
//! A section holds pages. Each page becomes its own document, shown on a tab
//! in place of the ruler. The page title and date come first, then the
//! page's outlines, pictures, drawings and attached files in reading order.
//! Text formatting, lists, indents, links and tables are kept. Ink drawings
//! and handwriting become pictures.

use std::{
    cell::{Cell, RefCell},
    io::{self, Read},
};

#[path = "cabinet.rs"]
pub(crate) mod cabinet;
use std::sync::Arc;

use onenote_parser::contents::{Content, EmbeddedFile, Image, Ink, NoteTag, OutlineElement, OutlineItem, RichText};
use onenote_parser::page::{Page as OnePage, PageContent};
use onenote_parser::property::common::ColorRef;
use onenote_parser::fs::{
    file_source::BytesSource,
    native_fs::NativeFs,
    FileSource,
};
use onenote_parser::{FileSystem, Parser};
use typed_path::{TypedPath, TypedPathBuf};

use crate::crypt::{self, Password};
use crate::files::Result;
use crate::note_tags;
use crate::layout::{self, Extra};
use crate::edit::{BOLD, ITALIC, STRIKE, SUBSCRIPT, SUPERSCRIPT, UNDERLINE};
use crate::odt::{Attachment, Block, Font, Layout, Paragraph, Table};
#[cfg(not(windows))]
use crate::linux::package;
#[cfg(windows)]
use crate::package;

/// One OneNote page.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub title: String,
    /// Subpage level: 0 for a page, 1 or 2 for subpages.
    pub level: i32,
    pub blocks: Vec<Block>,
    pub origin: Origin,
}
/// Which page of a section file a page is. Not part of what it says, so two
/// pages with the same contents are equal.
#[derive(Debug, Clone, Copy, Default)]
pub struct Origin {
    /// The GUID OneNote gives each page.
    pub id: Option<[u8; 16]>,
    /// It is as its file has it, so saving leaves it alone.
    pub clean: bool,
    /// What the file has becomes a version of the page even if one was just
    /// kept: an older version took its place.
    pub replaced: bool,
    /// What the file held for the page when it was read or last saved, to
    /// tell whether another window or program has changed it since.
    pub seen: Option<Seen>,
}
/// Stands for what a page in a file says (see `onenote_write::Pages`).
pub type Seen = [u8; 16];
impl PartialEq for Origin {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Origin {
    pub fn new() -> Self {
        Self { id: Some(uuid::Uuid::new_v4().to_bytes_le()), ..Self::default() }
    }
}

/// A text area is kept as real paragraphs so exports to linear formats
/// still contain its text. Consecutive paragraphs share one outline.
pub type TextArea = ((i32, i32), Vec<Block>);

pub fn area_origin(b: &Block) -> Option<(i32, i32)> {
    match b {
        Block::Para(p) => p.extra.note_at,
        Block::Table(_) => None,
    }
}

pub fn take_areas(doc: &mut Vec<Block>) -> Vec<TextArea> {
    let mut areas: Vec<TextArea> = Vec::new();
    let Some(start) = doc.iter().position(|b| area_origin(b).is_some()) else { return areas };
    for mut block in doc.split_off(start) {
        let at = match &mut block {
            Block::Para(p) => p.extra.note_at.take(),
            _ => None,
        };
        if let Some(at) = at {
            if areas.last().map(|a| a.0) != Some(at) {
                areas.push((at, Vec::new()));
            }
            areas.last_mut().unwrap().1.push(block);
        } else {
            doc.push(block);
        }
    }
    areas
}

pub fn append_area(doc: &mut Vec<Block>, at: (i32, i32), mut blocks: Vec<Block>) {
    for block in &mut blocks {
        if let Block::Para(p) = block {
            p.extra.note_at = Some(at);
        }
    }
    doc.extend(blocks);
}

/// The attached files of a page, by the names shown for them.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn attached(blocks: &[Block]) -> Vec<(String, Arc<Attachment>)> {
    let mut out = vec![];
    let _ = layout::each(&mut blocks.to_vec(), |p, _| {
        out.extend(p.runs.iter().filter_map(|(f, s)| Some((s.clone(), f.attachment.clone()?))));
        Ok(())
    });
    out
}
/// The names of attached files in the text of a page, and for each which of
/// the files (see `attached`) it is; None for words that only say the same.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn label_files(blocks: &[Block]) -> Vec<Option<usize>> {
    let files = attached(blocks);
    let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    let (mut out, mut next) = (vec![], 0);
    let _ = layout::each(&mut blocks.to_vec(), |p, _| {
        // The byte each file's name starts at.
        let (mut text, mut own) = (String::new(), vec![]);
        for (f, s) in &p.runs {
            if f.attachment.is_some() {
                own.push((text.len(), next));
                next += 1;
            }
            text.push_str(s);
        }
        out.extend(labels(&text, &names).into_iter().map(|(at, _)| own.iter().find(|o| o.0 == at).map(|o| o.1)));
        Ok(())
    });
    out
}
/// Where the names of attached files are in a text: the byte each starts at,
/// and which name it is.
pub fn labels(text: &str, names: &[&str]) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut from = 0;
    // The first name from here, the longest of those that start there.
    while let Some((at, i)) = names
        .iter()
        .enumerate()
        .filter(|(_, n)| !n.is_empty())
        .filter_map(|(i, n)| Some((text[from..].find(n)? + from, i)))
        .min_by_key(|&(at, i)| (at, std::cmp::Reverse(names[i].len())))
    {
        out.push((at, i));
        from = at + names[i].len();
    }
    out
}
/// Rich Edit shows an attached file by its name alone: gives each name in
/// the text its file again, however the name is formatted now. A file whose
/// name was deleted is gone. Files with the same name go in the order they
/// had.
#[allow(dead_code)]
pub fn give_attached(doc: &mut Vec<Block>, files: &[(String, Arc<Attachment>)]) {
    give_attached_in(doc, files, None)
}
/// The same, where `order` says which file each name in the text is for;
/// None leaves it as the words it is.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn give_attached_in(doc: &mut Vec<Block>, files: &[(String, Arc<Attachment>)], order: Option<&[Option<usize>]>) {
    if files.is_empty() {
        return;
    }
    let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    // A file the editor holds as an object stands between texts.
    let text_of = |p: &Paragraph| p.runs.iter().map(|(f, s)| if f.attachment.is_some() { "\0" } else { s.as_str() }).collect::<String>();
    let mut count = 0;
    let _ = layout::each(doc, |p, _| {
        count += labels(&text_of(p), &names).len();
        Ok(())
    });
    let mut order = order.filter(|o| o.len() == count).map(|o| o.iter().copied());
    let mut left: Vec<_> = files.iter().collect();
    let _ = layout::each(doc, |p, _| {
        let text = text_of(p);
        // Each name with its file, but for those that are only words.
        let found: Vec<(usize, usize, Option<usize>)> = labels(&text, &names)
            .into_iter()
            .filter_map(|(at, i)| match order.as_mut().and_then(|o| o.next()) {
                Some(None) => None,
                Some(file) => Some((at, i, file)),
                None => Some((at, i, None)),
            })
            .collect();
        if found.is_empty() {
            return Ok(());
        }
        let mut runs: Vec<(Font, String)> = vec![];
        let mut found = found.into_iter().peekable();
        // How far the text is done, and where the run ends in it.
        let (mut at, mut end) = (0, 0);
        for (font, s) in p.runs.drain(..) {
            if font.attachment.is_some() {
                runs.push((font, s));
                end += 1;
                at = end;
                continue;
            }
            end += s.len();
            // What is outside of names stays; each name is one run, in the
            // font it starts with.
            while at < end {
                match found.peek() {
                    Some(&(start, i, file)) if start < end => {
                        if start > at {
                            runs.push((font.clone(), text[at..start].to_owned()));
                        }
                        let name = names[i];
                        // Copies of a name share its file.
                        let file = match file {
                            Some(i) => &files[i],
                            None => match left.iter().position(|f| f.0 == name) {
                                Some(i) => left.remove(i),
                                None => files.iter().rfind(|f| f.0 == name).unwrap(),
                            },
                        };
                        runs.push((Font { attachment: Some(file.1.clone()), ..font.clone() }, name.to_owned()));
                        found.next();
                        at = start + name.len();
                    }
                    _ => {
                        runs.push((font.clone(), text[at..end].to_owned()));
                        at = end;
                    }
                }
            }
            if s.is_empty() {
                runs.push((font, s));
            }
        }
        p.runs = runs;
        Ok(())
    });
}

/// A page as it is `now`, with what wasn't changed as the page was `read`.
/// The editor gives some things back a little differently than it got them;
/// `shown` is what it gave right after it was made, to tell that from edits.
/// With `inside`, that goes for the rest of an edited paragraph too.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn unedited(now: Vec<Block>, shown: &[Block], read: &[Block], inside: bool) -> Vec<Block> {
    use crate::onenote_write::merge::align;
    let words = |b: &Block| match b {
        Block::Para(p) => p.runs.iter().map(|r| r.1.as_str()).collect::<String>().replace(['\r', '\n', '\u{b}'], " "),
        Block::Table(_) => "\u{0}".into(),
    };
    // Which blocks shown came from which read: one to one where they say
    // the same, and what is between those together.
    let (a, b): (Vec<String>, Vec<String>) = (read.iter().map(words).collect(), shown.iter().map(words).collect());
    let from = if a.len() == b.len() { (0..a.len()).map(Some).collect() } else { align(a.len(), b.len(), |i, j| (a[i] == b[j]) as u8 as f32) };
    let mut groups: Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> = vec![];
    let (mut s, mut r) = (0, 0);
    for (j, i) in from.iter().enumerate().filter_map(|(j, i)| Some((j, (*i)?))).chain([(b.len(), a.len())]) {
        if j > s || i > r {
            groups.push((s..j, r..i));
        }
        if j < b.len() {
            groups.push((j..j + 1, i..i + 1));
        }
        (s, r) = (j + 1, i + 1);
    }
    let mut kept = align(shown.len(), now.len(), |i, j| {
        if shown[i] == now[j] {
            1.
        } else {
            // An edited paragraph, by its text.
            matches!((&shown[i], &now[j]), (Block::Para(_), Block::Para(_))) as u8 as f32 * crate::onenote_write::merge::alike(&b[i], &words(&now[j])) * 0.5
        }
    });
    // A paragraph with other words altogether is still the one that was there
    // when as many are between two that are known.
    let (mut i, mut j) = (0, 0);
    while inside && j < now.len() {
        let next = (j..now.len()).find(|&k| kept[k].is_some()).unwrap_or(now.len());
        let last = kept.get(next).copied().flatten().unwrap_or(shown.len());
        if next - j == last - i {
            for n in 0..next - j {
                kept[j + n] = matches!((&shown[i + n], &now[j + n]), (Block::Para(_), Block::Para(_))).then_some(i + n);
            }
        }
        (i, j) = (last + 1, next + 1);
    }
    let at: std::collections::HashMap<usize, usize> = kept.iter().enumerate().filter_map(|(j, i)| Some(((*i)?, j))).collect();
    let mut now: Vec<Option<Block>> = now.into_iter().map(Some).collect();
    // What goes in at each place instead of the editor's own.
    let mut instead: std::collections::HashMap<usize, Vec<Block>> = Default::default();
    // What goes in before each place as well.
    let mut unseen: std::collections::HashMap<usize, Vec<Block>> = Default::default();
    for (s, r) in groups {
        let places: Vec<Option<usize>> = s.clone().map(|i| at.get(&i).copied()).collect();
        let same = s.clone().zip(&places).all(|(i, j)| j.is_some_and(|j| now[j].as_ref() == Some(&shown[i])));
        let together = places.windows(2).all(|w| w[0].zip(w[1]).is_some_and(|(a, b)| b == a + 1));
        if s.is_empty() {
            // Not shown at all: it stays with what it follows.
            let above = s.start.checked_sub(1).and_then(|i| at.get(&i)).map(|j| j + 1);
            if let Some(j) = above.or((s.start == 0).then_some(0)) {
                unseen.entry(j).or_insert_with(Vec::new).extend_from_slice(&read[r]);
            }
        } else if same && together {
            let first = places[0].unwrap();
            places.iter().flatten().for_each(|j| now[*j] = None);
            instead.insert(first, read[r].to_vec());
        } else if let ((1, 1), Some(j)) = ((s.len(), r.len()), places.first().copied().flatten()) {
            // An edited paragraph keeps the layout or text left as it was.
            if let (Some(Block::Para(n)), Block::Para(s), Block::Para(r)) = (&mut now[j], &shown[s.start], &read[r.start]) {
                if n.layout == s.layout {
                    n.layout = r.layout.clone();
                }
                if n.runs == s.runs {
                    n.runs = r.runs.clone();
                } else if inside {
                    n.runs = edited_runs(&n.runs, &s.runs, &r.runs);
                }
                if n.extra == s.extra {
                    n.extra = r.extra.clone();
                }
            }
        }
    }
    now.push(None);
    let mut out = vec![];
    for (j, b) in now.into_iter().enumerate() {
        for list in [&mut unseen, &mut instead] {
            out.extend(list.remove(&j).unwrap_or_default());
        }
        out.extend(b);
    }
    out
}

/// The runs of an edited paragraph, with those read around the part that
/// changed between `shown` and `now`.
fn edited_runs(now: &[(Font, String)], shown: &[(Font, String)], read: &[(Font, String)]) -> Vec<(Font, String)> {
    fn chars(runs: &[(Font, String)]) -> Vec<(char, &Font)> {
        runs.iter().flat_map(|(f, t)| t.chars().map(move |c| (c, f))).collect()
    }
    let (n, s, r) = (chars(now), chars(shown), chars(read));
    if s.len().saturating_mul(r.len()) > 4_000_000 {
        return now.to_vec();
    }
    let start = n.iter().zip(&s).take_while(|(a, b)| a == b).count();
    let most = n.len().min(s.len()) - start;
    let end = n.iter().rev().zip(s.iter().rev()).take(most).take_while(|(a, b)| a == b).count();
    // Where each character shown is in what was read, which can have more.
    let from = crate::onenote_write::merge::align(r.len(), s.len(), |i, j| (r[i].0 == s[j].0) as u8 as f32);
    let last = s.len() - end;
    // What was taken out goes, and nothing beside it that wasn't shown.
    let gone = || from[start..last].iter().flatten().copied();
    let after = || from[..start].iter().rev().find_map(|i| *i).map_or(0, |i| i + 1);
    let a = gone().next().unwrap_or_else(after);
    let b = gone().last().map_or(a, |i| i + 1);
    // New text that looks like what it replaces, or is beside, looks like
    // that as it was read.
    let near = (start..last).chain(start.checked_sub(1)).chain([last]).filter(|&j| j < s.len());
    let looks: Vec<(&Font, &Font)> = near.filter_map(|j| Some((s[j].1, r[from[j]?].1))).collect();
    let new: Vec<(char, &Font)> = n[start..n.len() - end].iter().map(|(c, f)| (*c, looks.iter().find(|l| l.0 == *f).map_or(*f, |l| l.1))).collect();
    let mut out: Vec<(Font, String)> = vec![];
    for (c, f) in r[..a].iter().chain(&new).chain(&r[b..]) {
        match out.last_mut() {
            Some((font, t)) if font == *f => t.push(*c),
            _ => out.push(((*f).clone(), c.to_string())),
        }
    }
    out
}

/// Indent per outline level, in twips (a quarter inch).
const INDENT: i32 = 360;
/// OneNote's default text: Calibri 11 pt.
const BODY: i32 = 220;

/// OneNote section files start with this GUID ({7B5C52E4-D88C-4DA7-AEB1-5378D02996D3}).
pub const SECTION: [u8; 16] = [
    0xe4, 0x52, 0x5c, 0x7b, 0x8c, 0xd8, 0xa7, 0x4d, 0xae, 0xb1, 0x53, 0x78, 0xd0, 0x29, 0x96, 0xd3,
];
/// Table of contents files ({43FF2FA1-EFD9-4C76-9EE2-10EA5722765F}).
pub const TOC: [u8; 16] = [
    0xa1, 0x2f, 0xff, 0x43, 0xd9, 0xef, 0x76, 0x4c, 0x9e, 0xe2, 0x10, 0xea, 0x57, 0x22, 0x76, 0x5f,
];

/// A OneNote section: a top tab, holding its pages.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub name: String,
    /// The section's tab colour, 0xRRGGBB.
    pub color: Option<u32>,
    pub pages: Vec<Page>,
}

/// Packages are read into memory; refuse very large ones.
const PACKAGE_LIMIT: u64 = 1 << 30;

/// Runs the parser, turning a panic on a damaged file into an error.
fn guarded<T>(what: &str, f: impl FnOnce() -> std::result::Result<T, onenote_parser::errors::Error> + std::panic::UnwindSafe) -> Result<T> {
    std::panic::catch_unwind(f)
        .map_err(|_| format!("This {what} is damaged and could not be read."))?
        .map_err(|e| format!("This {what} could not be read. {e}"))
}

/// Reads a notebook, and again from sections prepared for it when a
/// paragraph has several tags.
fn with_tags<T>(read: impl Fn(bool) -> Result<T>) -> Result<T> {
    SEVERAL_TAGS.set(false);
    let first = read(false)?;
    if SEVERAL_TAGS.replace(false) {
        if let Ok(again) = read(true) {
            return Ok(again);
        }
    }
    Ok(first)
}

/// Runs the parser over files that protected sections are decrypted from in
/// memory. The errors are `crypt::LOCKED` and `crypt::WRONG` when none of
/// them opened; one with a password of its own becomes a page saying so.
fn unlocking<T>(
    what: &str,
    password: Option<&Password>,
    tags: bool,
    f: impl FnOnce(Files) -> std::result::Result<T, onenote_parser::errors::Error>,
) -> Result<T> {
    let state = Unlocking { password: password.cloned(), tags, opened: Cell::new(0), failed: RefCell::default() };
    let state = std::sync::Mutex::new(state);
    let result = guarded(what, std::panic::AssertUnwindSafe(|| f(Files(&state))));
    let state = state.into_inner().unwrap_or_else(|e| e.into_inner());
    match state.failed.into_inner() {
        Some(err) if state.opened.get() == 0 || err != crypt::WRONG => Err(err),
        _ => result,
    }
}
const CLOSED: &str = "This section has a different password, so it wasn't opened. Saving the notebook leaves the section as it is; Save as leaves it out.";
/// Whether a section stands in for one that has another password.
pub fn is_closed(section: &Section) -> bool {
    section.pages.len() == 1
        && section.pages[0].blocks.iter().any(|b| matches!(b, Block::Para(p) if p.runs.iter().any(|r| r.1 == CLOSED)))
}
struct Unlocking {
    password: Option<Password>,
    /// Whether to put several tags of a paragraph into one.
    tags: bool,
    opened: Cell<usize>,
    failed: RefCell<Option<String>>,
}
/// The disk, with protected sections decrypted as they are opened.
#[derive(Clone, Copy)]
struct Files<'a>(&'a std::sync::Mutex<Unlocking>);
impl Files<'_> {
    fn unlocked(&self, path: TypedPath) -> io::Result<Option<Vec<u8>>> {
        let host = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let host = std::path::Path::new(host);
        if crate::files::extension(host) == "onetoc2" {
            return Ok(None);
        }
        let locked = std::fs::File::open(host).is_ok_and(crypt::is_note_locked);
        let state = self.0.lock().map_err(|_| io::ErrorKind::Other)?;
        if state.tags {
            if let Some(data) = crate::onenote_write::SectionFile::single_tags(std::fs::read(host)?, state.password.as_ref()) {
                state.opened.set(state.opened.get() + locked as usize);
                return Ok(Some(data));
            }
        }
        if !locked {
            return Ok(None);
        }
        let data = std::fs::read(host)?;
        let closed_as = crate::onenote_write::fingerprint(&data);
        match crypt::note_unlock(data, state.password.as_ref()) {
            Ok(plain) => {
                state.opened.set(state.opened.get() + 1);
                Ok(Some(plain))
            }
            Err(err) => {
                let closed = err == crypt::WRONG;
                state.failed.replace(Some(err));
                if !closed {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                let mut page = one_page("", "Protected section", vec![typing_line()]).remove(0);
                // Its number tells later whether that is still the same file.
                page.pages[0].origin.id = Some(closed_as);
                if let Some(Block::Para(p)) = page.pages[0].blocks.last_mut() {
                    p.runs = vec![(Font::default(), CLOSED.into())];
                }
                crate::onenote_write::section_file(&page, None).map(|f| Some(f.0)).map_err(io::Error::other)
            }
        }
    }
}
impl FileSystem for Files<'_> {
    fn open_file(&self, path: TypedPath) -> io::Result<Arc<dyn FileSource>> {
        match self.unlocked(path)? {
            Some(data) => Ok(Arc::new(BytesSource::new(data.into()))),
            None => NativeFs {}.open_file(path),
        }
    }
    fn read_file(&self, path: TypedPath) -> io::Result<Vec<u8>> {
        NativeFs {}.read_file(path)
    }
    fn is_directory(&self, path: TypedPath) -> io::Result<bool> {
        NativeFs {}.is_directory(path)
    }
    fn read_dir(&self, path: TypedPath) -> io::Result<Vec<TypedPathBuf>> {
        NativeFs {}.read_dir(path)
    }
    fn write_file(&self, path: TypedPath, data: &[u8]) -> io::Result<()> {
        NativeFs {}.write_file(path, data)
    }
    fn stream_to_file(&self, path: TypedPath, reader: &mut dyn Read) -> io::Result<()> {
        NativeFs {}.stream_to_file(path, reader)
    }
    fn make_dir(&self, path: TypedPath) -> io::Result<()> {
        NativeFs {}.make_dir(path)
    }
    fn canonicalize(&self, path: TypedPath) -> io::Result<TypedPathBuf> {
        NativeFs {}.canonicalize(path)
    }
    fn exists(&self, path: TypedPath) -> io::Result<bool> {
        NativeFs {}.exists(path)
    }
}

/// OneNote files: sections, notebook tables of contents and packages.
pub fn is_path(path: &std::path::Path) -> bool {
    matches!(crate::files::extension(path).as_str(), "one" | "onetoc2" | "onepkg")
}

/// Which kind of OneNote file it is, by its extension or, when it has
/// another, by its first bytes as `open` does: saving it keeps to that.
pub fn format(path: &std::path::Path) -> Option<&'static str> {
    match crate::files::extension(path).as_str() {
        "one" => return Some("one"),
        "onetoc2" => return Some("onetoc2"),
        "onepkg" => return Some("onepkg"),
        _ => {}
    }
    let mut head = [0; 16];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).ok()?;
    match head {
        SECTION => Some("one"),
        TOC => Some("onetoc2"),
        _ => None,
    }
}

/// The name to show for a file. Tables of contents have generic names
/// ("Open Notebook.onetoc2"), so a notebook shows its folder's name.
pub fn display_name(path: &std::path::Path) -> Option<&std::ffi::OsStr> {
    if crate::files::extension(path) == "onetoc2" {
        path.parent().and_then(std::path::Path::file_name)
    } else {
        path.file_name()
    }
}

/// The name to save `path` under again, without its extension: a
/// notebook's table of contents gives the notebook's name.
pub fn save_name(path: &std::path::Path) -> Option<&std::ffi::OsStr> {
    if crate::files::extension(path) == "onetoc2" {
        display_name(path)
    } else {
        path.file_stem()
    }
}

/// Reads `path` if it is a OneNote file, by its extension or its first
/// bytes. Returns None for other files.
pub fn open(path: &std::path::Path, password: Option<&Password>) -> Option<Result<Vec<Section>>> {
    let ext = crate::files::extension(path);
    let mut head = [0; 16];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let head = &head[..n];
    let read = if ext == "onetoc2" || ext == "onepkg" || head.starts_with(&TOC) {
        import_notebook
    } else if ext == "one" || head.starts_with(&SECTION) {
        import_section
    } else {
        return None;
    };
    let (seen, read) = crate::onenote_write::SeenPages::while_reading(path, password, || read(path, password));
    Some(read.map(|mut sections| {
        seen.give(&mut sections);
        sections
    }))
}

/// Reads a notebook from the bytes of a OneNote package, unpacking it into
/// a temporary folder in `dir`.
pub fn import_package_bytes(bytes: &[u8], dir: &std::path::Path, password: Option<&Password>) -> Result<Vec<Section>> {
    if let Some(unpacked) = unpack(bytes, dir)? {
        return notebook_sections(&unpacked.1, true, password);
    }
    // A cabinet the one-pass reader leaves alone: let the parser read it.
    let mut file = tempfile::Builder::new()
        .suffix(".onepkg")
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut file, bytes).map_err(|e| e.to_string())?;
    import_notebook(file.path(), password)
}

/// The section files in a OneNote package.
pub fn package_sections(path: &std::path::Path) -> Option<Vec<Vec<u8>>> {
    if std::fs::metadata(path).ok()?.len() > PACKAGE_LIMIT {
        return None;
    }
    sections_in(&std::fs::read(path).ok()?)
}
/// The section files in the bytes of a package.
pub fn sections_in(package: &[u8]) -> Option<Vec<Vec<u8>>> {
    let files = cabinet::unpack(package).ok()??;
    let section = |name: &str| crate::files::extension(std::path::Path::new(&name.replace('\\', "/"))) == "one" && !name.contains("OneNote_RecycleBin");
    Some(files.into_iter().filter(|f| section(&f.0)).map(|f| f.1.to_vec()).collect())
}

/// Unpacks a OneNote package into a new temporary folder in `dir`, in one
/// pass (see `cabinet`). Returns the folder, which is removed when dropped,
/// and the notebook's table of contents in it; None for cabinets the parser
/// must read itself.
fn unpack(bytes: &[u8], dir: &std::path::Path) -> Result<Option<(tempfile::TempDir, std::path::PathBuf)>> {
    let Some(files) = cabinet::unpack(bytes).map_err(|e| format!("This OneNote package could not be read. {e}"))? else {
        return Ok(None);
    };
    let folder = tempfile::Builder::new()
        .prefix("wordpad-notebook")
        .tempdir_in(dir)
        .map_err(|e| e.to_string())?;
    // The shallowest table of contents is the notebook's own; deeper ones
    // belong to section groups.
    let mut toc: Option<(usize, std::path::PathBuf)> = None;
    for (name, data) in files {
        let parts: Vec<String> = name
            .split(['\\', '/'])
            .filter(|p| !p.is_empty())
            .map(|p| p.replace(|c: char| c.is_control() || "<>:\"|?*".contains(c), "_"))
            .collect();
        // Never write outside the folder.
        if parts.is_empty() || parts.iter().any(|p| p == "." || p == "..") {
            continue;
        }
        let target = parts.iter().fold(folder.path().to_path_buf(), |p, c| p.join(c));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        crate::files::write_bytes(&target, &data)?;
        if crate::files::extension(&target) == "onetoc2" && toc.as_ref().is_none_or(|t| parts.len() < t.0) {
            toc = Some((parts.len(), target));
        }
    }
    let toc = toc.ok_or("This OneNote package contains no notebook.")?.1;
    Ok(Some((folder, toc)))
}

/// Reads a section file (.one) from disk. The parser reads it as needed, so
/// large sections with many pictures open too.
pub fn import_section(path: &std::path::Path, password: Option<&Password>) -> Result<Vec<Section>> {
    let text = path
        .to_str()
        .ok_or("The section's path contains characters that cannot be read.")?
        .to_owned();
    with_tags(|tags| {
        let section = unlocking("OneNote section", password, tags, |fs| Parser::new_with_fs(fs).parse_section(text.as_str().into()))?;
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| section.display_name().to_owned());
        Ok(vec![convert_section(&section, name)])
    })
}

/// Reads a notebook: its table of contents (.onetoc2) with the section files
/// beside it, or a OneNote package (.onepkg), which holds both.
pub fn import_notebook(path: &std::path::Path, password: Option<&Password>) -> Result<Vec<Section>> {
    let package = crate::files::extension(path) == "onepkg"
        || std::fs::File::open(path)
            .and_then(|mut f| {
                let mut magic = [0; 4];
                f.read_exact(&mut magic).map(|_| magic == *b"MSCF")
            })
            .unwrap_or(false);
    if !package {
        return notebook_sections(path, false, password);
    }
    if std::fs::metadata(path).map_or(0, |m| m.len()) > PACKAGE_LIMIT {
        return Err("This OneNote package is larger than 1 GiB and cannot be opened.".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    // Unpacked in one pass; the folder is removed once the sections are read.
    if let Some(unpacked) = unpack(&bytes, &std::env::temp_dir())? {
        return notebook_sections(&unpacked.1, true, password);
    }
    let text = path
        .to_str()
        .ok_or("The notebook's path contains characters that cannot be read.")?
        .to_owned();
    let notebook = guarded("OneNote package", move || Parser::new().parse_package(text.as_str().into()))?;
    finish_notebook(&notebook, path, true, password)
}

/// Reads the notebook whose table of contents is `toc`. `package` says it
/// was unpacked from a OneNote package, for the messages.
fn notebook_sections(toc: &std::path::Path, package: bool, password: Option<&Password>) -> Result<Vec<Section>> {
    let text = toc
        .to_str()
        .ok_or("The notebook's path contains characters that cannot be read.")?
        .to_owned();
    with_tags(|tags| {
        let notebook = unlocking(if package { "OneNote package" } else { "OneNote notebook" }, password, tags, |fs| {
            Parser::new_with_fs(fs).parse_notebook(text.as_str().into())
        })?;
        finish_notebook(&notebook, toc, package, password)
    })
}

fn finish_notebook(notebook: &onenote_parser::notebook::Notebook, toc: &std::path::Path, package: bool, password: Option<&Password>) -> Result<Vec<Section>> {
    let mut sections = Vec::new();
    flatten(notebook.entries(), "", &mut sections);
    if sections.is_empty() && !package {
        // The table of contents names no section that is here, as happens
        // with partly synced notebooks: read the section files in its folder.
        if let Some(dir) = toc.parent() {
            let mut budget = 500;
            folder(dir, "", 0, &mut budget, password, &mut sections)?;
        }
    }
    if sections.is_empty() {
        return Err(if package {
            "This OneNote package contains no sections.".into()
        } else {
            "None of this notebook's sections are stored on this computer. Its section files (.one) must be in the same folder as the table of contents (.onetoc2).".into()
        });
    }
    Ok(sections)
}

/// Reads the section files in a notebook folder, with subfolders as groups.
fn folder(dir: &std::path::Path, group: &str, depth: usize, budget: &mut usize, password: Option<&Password>, out: &mut Vec<Section>) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(()) };
    // Sections first, then section groups, as OneNote lists them.
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort_by_key(|p| (p.is_dir(), p.clone()));
    for p in paths {
        if *budget == 0 {
            return Ok(());
        }
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let label = |n: &str| if group.is_empty() { n.to_owned() } else { format!("{group} › {n}") };
        if p.is_dir() {
            if depth < 8 && !crate::watch::left_out(&name) {
                folder(&p, &label(&name), depth + 1, budget, password, out)?;
            }
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("one")) {
            *budget -= 1;
            match import_section(&p, password) {
                Ok(list) => out.extend(list.into_iter().map(|mut section| {
                    section.name = label(&section.name);
                    section
                })),
                Err(e) if e == crypt::LOCKED || e == crypt::WRONG => return Err(e),
                Err(_) => {}
            }
        }
    }
    Ok(())
}

/// Section groups become tabs named "Group › Section", in notebook order.
fn flatten(entries: &[onenote_parser::section::SectionEntry], group: &str, out: &mut Vec<Section>) {
    use onenote_parser::section::SectionEntry;
    for entry in entries {
        match entry {
            SectionEntry::Section(s) => {
                let name = s.display_name().trim_end_matches(".one").to_owned();
                let name = if group.is_empty() { name } else { format!("{group} › {name}") };
                out.push(convert_section(s, name));
            }
            SectionEntry::SectionGroup(g) => {
                let name = if group.is_empty() {
                    g.display_name().to_owned()
                } else {
                    format!("{group} › {}", g.display_name())
                };
                flatten(g.entries(), &name, out);
            }
        }
    }
}

/// Reads one page of a section in memory.
pub fn import_page(data: Vec<u8>, id: [u8; 16]) -> Result<Page> {
    let data = crate::onenote_write::SectionFile::single_tags(data.clone(), None).unwrap_or(data);
    let section = guarded("OneNote section", move || Parser::new().parse_section_buffer(&data, "page.one".into()))?;
    let pages = section.page_series().iter().flat_map(|s| s.pages()).map(convert_page);
    pages.into_iter().find(|p| p.origin.id == Some(id)).ok_or_else(|| "That version of the page can't be read.".into())
}
/// Reads a section whose objects are marked with tags (see `mark_of`), so
/// that each paragraph says what it is made from.
pub fn import_marked(data: &[u8]) -> Result<Vec<Page>> {
    let data = data.to_vec();
    let section = guarded("OneNote section", move || Parser::new().parse_section_buffer(&data, "marked.one".into()))?;
    Ok(section.page_series().iter().flat_map(|s| s.pages()).map(|p| convert(p, true)).collect())
}
/// A tag with this name and a number marks an object while its section is
/// being changed.
pub const MARK: &str = "\u{1}Wordpad++ ";
/// A mark's number and the symbols of the object's own tags.
fn mark(tags: &[NoteTag]) -> Option<(u32, &str)> {
    let (n, symbols) = tags.first()?.definition()?.label().strip_prefix(MARK)?.split_once(' ')?;
    Some((n.parse().ok()?, symbols))
}
fn mark_of(tags: &[NoteTag]) -> u32 {
    mark(tags).map_or(0, |m| m.0)
}
/// Set in `Extra::note_ids` for an item of the page by its position.
pub const PAGE_ITEM: u32 = 1 << 31;

fn convert_section(section: &onenote_parser::section::Section, name: String) -> Section {
    let mut pages = Vec::new();
    for series in section.page_series() {
        for page in series.pages() {
            pages.push(convert_page(page));
        }
    }
    if pages.is_empty() {
        pages.push(Page {
            title: "Untitled page".into(),
            level: 1,
            blocks: vec![Block::Para(Paragraph::default())],
            origin: Origin::default(),
        });
    }
    Section {
        name,
        color: section
            .color()
            .map(|c| (c.r() as u32) << 16 | (c.g() as u32) << 8 | c.b() as u32),
        pages,
    }
}

/// A page's title, then the date and time it was made, as OneNote shows them.
fn page_head(title: &str, created: i64) -> Vec<Block> {
    let mut out = Vec::new();
    let mut heading = Paragraph::default();
    heading.extra.note_created = Some(created);
    heading.runs.push((
        Font {
            face: "Calibri Light".into(),
            size: 400,
            ..Default::default()
        },
        title.to_owned(),
    ));
    out.push(Block::Para(heading));
    if let Some(date) = local(created).map(date_line) {
        let mut p = Paragraph::default();
        p.layout.after = 240;
        p.runs.push((
            Font {
                size: 180,
                color: Some(0x767676),
                ..Default::default()
            },
            date.to_string(),
        ));
        out.push(Block::Para(p));
    }
    out
}

/// A new notebook: one section with one empty page, made now.
pub fn new_notebook() -> Vec<Section> {
    one_page("New section", "Untitled page", vec![typing_line()])
}

/// An empty page made now: its title and date, and a line to type on.
pub fn blank_page(title: &str) -> Page {
    let mut s = one_page("", title, vec![typing_line()]);
    s.remove(0).pages.remove(0)
}

/// The empty line a new page starts on. Its empty run gives the line the
/// remembered font, so typing there starts in it.
fn typing_line() -> Block {
    let p = crate::prefs::get();
    let mut line = Paragraph::default();
    line.runs.push((
        Font {
            face: p.face,
            size: p.size,
            ..Font::default()
        },
        String::new(),
    ));
    Block::Para(line)
}

/// A notebook with one section holding one page, made now: `body` under the
/// page's title and date. Ordinary documents are saved as OneNote this way.
pub fn one_page(section: &str, title: &str, body: Vec<Block>) -> Vec<Section> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut blocks = page_head(title, now);
    blocks.extend(body);
    vec![Section {
        name: section.into(),
        color: None,
        pages: vec![Page { title: title.into(), level: 1, blocks, origin: Origin::new() }],
    }]
}

fn convert_page(page: &OnePage) -> Page {
    convert(page, false)
}
fn convert(page: &OnePage, marked: bool) -> Page {
    let title = page
        .title_text()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Untitled page".into())
        .replace('\0', "");
    let mut out = page_head(&title, page.created_time().unix_timestamp());
    // OneNote places blocks freely on the page; read them top to bottom.
    // Drawings close together, such as the strokes of handwritten words,
    // become one picture.
    enum Item<'a> {
        Content(&'a PageContent),
        Drawing(Vec<(u32, &'a Ink)>),
    }
    let mut items: Vec<(f32, Item)> = Vec::new();
    let mut inks: Vec<(f32, f32, (u32, &Ink))> = Vec::new();
    for (place, c) in page.contents().iter().enumerate() {
        match c {
            PageContent::Ink(ink) => {
                let mut v = Vec::new();
                strokes(ink, 0., 0., &mut v);
                let ys = v.iter().flat_map(|s| s.points.iter().map(|p| p.1));
                let (top, bottom) = ys.fold((f32::MAX, f32::MIN), |(a, b), y| (a.min(y), b.max(y)));
                if top <= bottom {
                    inks.push((top, bottom, (place as u32 | PAGE_ITEM, ink)));
                }
            }
            _ => items.push((position(c), Item::Content(c))),
        }
    }
    inks.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut group: Option<(f32, f32, Vec<(u32, &Ink)>)> = None;
    for (top, bottom, ink) in inks {
        match &mut group {
            Some((_, end, list)) if top <= *end + INK_PER_INCH / 2. => {
                *end = end.max(bottom);
                list.push(ink);
            }
            _ => {
                if let Some((start, _, list)) = group.take() {
                    items.push((start, Item::Drawing(list)));
                }
                group = Some((top, bottom, vec![ink]));
            }
        }
    }
    if let Some((start, _, list)) = group {
        items.push((start, Item::Drawing(list)));
    }
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut areas = vec![];
    // The first outline in storage order is the main flow. A separate
    // outline may be above it, even on a page with no body text yet.
    let main = page.contents().iter().find_map(|item| match item {
        PageContent::Outline(o) => Some(o),
        _ => None,
    });
    for (_, item) in items {
        match item {
            Item::Drawing(list) => {
                if let Some(mut p) = drawing(&list.iter().map(|i| i.1).collect::<Vec<_>>()) {
                    if marked {
                        p.extra.note_ids = list.iter().map(|i| i.0).collect();
                    }
                    out.push(Block::Para(p));
                }
            }
            Item::Content(PageContent::Outline(o)) => {
                let mut blocks = Vec::new();
                outline(o.items(), 0, &mut blocks);
                // Keep tables, attachments and pictures in the main editor.
                let positioned = main.is_some_and(|first| !std::ptr::eq(first, o));
                let origin = o.offset_horizontal().zip(o.offset_vertical())
                    .filter(|(x,y)| x.is_finite() && y.is_finite() && *x >= 0. && *y >= 0.);
                if let Some((x, y)) = origin.filter(|_| positioned && blocks.iter().all(|b| {
                    matches!(b, Block::Para(p) if p.extra.images.is_empty() && p.extra.nested.is_none()
                        && p.runs.iter().all(|(f,_)| f.attachment.is_none()))
                })) {
                    let at = (((x * 720.).round() as i32 - crate::onenote_write::TEXT_LEFT).max(0),
                              (y * 720.).round() as i32);
                    append_area(&mut areas, at, blocks);
                } else {
                    out.extend(blocks);
                }
            }
            Item::Content(PageContent::Image(i)) => {
                if let Some(mut p) = picture(i) {
                    // A picture on the page itself, not in an outline, keeps
                    // its place: it goes with the paragraph above it.
                    if let (Some(x), Some(y), Some(pic)) =
                        (i.offset_horizontal(), i.offset_vertical(), p.extra.images.first_mut())
                    {
                        pic.at = Some((
                            ((x * 720.).round() as i32 - crate::onenote_write::TEXT_LEFT).max(0),
                            ((y * 720.).round() as i32).max(0),
                        ));
                        pic.right = false;
                        let pic = pic.clone();
                        match out.iter_mut().rev().find_map(|b| match b {
                            Block::Para(p) => Some(p),
                            _ => None,
                        }) {
                            Some(above) => {
                                above.extra.images.push(pic);
                                above.extra.note_placed.append(&mut p.extra.note_ids);
                            }
                            None => out.push(Block::Para(p)),
                        }
                        continue;
                    }
                    out.push(Block::Para(p));
                }
            }
            Item::Content(PageContent::EmbeddedFile(f)) => out.push(Block::Para(attachment(f))),
            Item::Content(_) => {}
        }
    }
    if out.len() == 1 {
        out.push(Block::Para(Paragraph::default()));
    }
    out.extend(areas);
    Page {
        title,
        level: page.level(),
        blocks: out,
        origin: Origin {
            id: uuid::Uuid::parse_str(page.link_target_id()).ok().map(|u| u.to_bytes_le()),
            clean: true,
            replaced: false,
            seen: None,
        },
    }
}

/// Vertical position in ink units, from offsets in half inches.
fn position(c: &PageContent) -> f32 {
    match c {
        PageContent::Outline(o) => o.offset_vertical(),
        PageContent::Image(i) => i.offset_vertical(),
        _ => None,
    }
    .map_or(f32::MAX, |v| v * INK_PER_INCH / 2.)
}

fn outline(items: &[OutlineItem], depth: i32, out: &mut Vec<Block>) {
    for item in items {
        match item {
            OutlineItem::Group(g) => outline(g.outlines(), depth + 1, out),
            OutlineItem::Element(e) => element(e, depth, out),
        }
    }
}

fn element(e: &OutlineElement, depth: i32, out: &mut Vec<Block>) {
    let list = e.list_contents().first().map(list_style).unwrap_or(0);
    for (i, content) in e.contents().iter().enumerate() {
        match content {
            Content::RichText(t) => {
                let mut p = paragraph(t);
                p.layout.left += depth * INDENT;
                if i == 0 && list > 0 {
                    p.layout.list = list;
                    if let Some(n) = e.list_contents().first().and_then(|l| l.list_restart()) {
                        p.layout.list_start = n.clamp(1, u16::MAX as i32) as u16;
                    }
                    p.layout.left += INDENT;
                    p.layout.first = -INDENT;
                }
                out.push(Block::Para(p));
            }
            Content::Table(t) => {
                let id = mark_of(t.note_tags());
                out.push(if id > 0 {
                    let mut p = layout::nested(table(t));
                    p.extra.note_ids.push(id);
                    Block::Para(p)
                } else {
                    Block::Table(table(t))
                });
            }
            Content::Image(img) => {
                if let Some(mut p) = picture(img) {
                    p.layout.left += depth * INDENT;
                    out.push(Block::Para(p));
                }
            }
            Content::EmbeddedFile(f) => {
                let mut p = attachment(f);
                p.layout.left += depth * INDENT;
                out.push(Block::Para(p));
            }
            Content::Ink(ink) => {
                if let Some(mut p) = drawing(&[ink]) {
                    p.layout.left += depth * INDENT;
                    out.push(Block::Para(p));
                }
            }
            _ => {}
        }
    }
    outline(e.children(), depth + 1, out);
}

/// Wordpad list styles: 1 bullet, 2 1., 3 a., 4 A., 5 i., 6 I.
fn list_style(l: &onenote_parser::contents::List) -> u16 {
    let format = l.list_format();
    // A numbered list holds U+FFFD followed by the number format.
    match format.iter().position(|&c| c == '\u{fffd}') {
        Some(i) => match format.get(i + 1).map(|&c| c as u32) {
            Some(1) => 6,
            Some(2) => 5,
            Some(3) => 4,
            Some(4) => 3,
            _ => 2,
        },
        None => 1,
    }
}

fn color(c: Option<ColorRef>) -> Option<u32> {
    match c? {
        ColorRef::Manual { r, g, b } => Some((r as u32) << 16 | (g as u32) << 8 | b as u32),
        ColorRef::Auto => None,
    }
}

fn paragraph(t: &RichText) -> Paragraph {
    let base = t.paragraph_style();
    let heading = base.style_id().and_then(|s| {
        let level = s.strip_prefix('h')?.parse::<usize>().ok()?;
        (1..=6).contains(&level).then_some(level)
    });
    use onenote_parser::property::rich_text::ParagraphAlignment as Align;
    // The text's own value counts; without one, its style's.
    let align = match t.paragraph_alignment() {
        Align::Left | Align::Unknown => base.paragraph_alignment().unwrap_or(Align::Left),
        own => own,
    };
    let space = |own: f32, style: Option<f32>| if own != 0. { own } else { style.unwrap_or(0.) };
    let mut layout = Layout { align: match align { Align::Center => 3, Align::Right => 2, _ => 1 }, ..Default::default() };
    // Spacing is in half-inch units: 720 twips.
    layout.before = (space(t.paragraph_space_before(), base.paragraph_space_before()) * 720.).round().clamp(0., 7200.) as i32;
    layout.after = (space(t.paragraph_space_after(), base.paragraph_space_after()) * 720.).round().clamp(0., 7200.) as i32;
    let font_for = |s: &onenote_parser::contents::ParagraphStyling| {
        let mut f = Font {
            face: s
                .font()
                .or(base.font())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if base.style_id() == Some("code") {
                        "Consolas".into()
                    } else {
                        "Calibri".into()
                    }
                }),
            size: s
                .font_size()
                .or(base.font_size())
                .map(|h| h as i32 * 10)
                .unwrap_or_else(|| match heading {
                    Some(1) => 320,
                    Some(2) => 280,
                    Some(3 | 4) => 240,
                    Some(_) => 220,
                    None => BODY,
                })
                .clamp(80, 1600),
            color: color(s.font_color()).or(color(base.font_color())),
            back: color(s.highlight()),
            ..Default::default()
        };
        let flags = [
            (s.bold() || base.bold() || heading.is_some_and(|h| h >= 3), BOLD),
            (s.italic() || base.italic(), ITALIC),
            (s.underline(), UNDERLINE),
            (s.strikethrough(), STRIKE),
            (s.superscript(), SUPERSCRIPT),
            (s.subscript(), SUBSCRIPT),
        ];
        for (on, flag) in flags {
            if on {
                f.effects |= flag;
            }
        }
        f
    };
    let text = t.text();
    let units: Vec<u16> = text.encode_utf16().collect();
    let total = units.len() as u32;
    let links = t.hyperlinks();
    let styles = t.text_run_formatting();
    let indices = t.text_run_indices();
    let mut runs: Vec<(Font, String)> = Vec::new();
    let mut push = |font: Font, start: u32, end: u32| {
        if start >= end {
            return;
        }
        // Split the run at link boundaries.
        let mut cuts = vec![start, end];
        for l in &links {
            for v in [l.start(), l.end()] {
                if v > start && v < end {
                    cuts.push(v);
                }
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for w in cuts.windows(2) {
            let piece = String::from_utf16_lossy(&units[w[0] as usize..w[1] as usize])
                .replace(['\r', '\n'], "\u{000b}")
                // Damaged files only; no editor takes one.
                .replace('\0', "");
            let mut f = font.clone();
            if let Some(l) = links.iter().find(|l| l.start() <= w[0] && w[1] <= l.end()) {
                f.link = Some(l.target().to_owned());
            }
            match runs.last_mut() {
                Some((last, s)) if *last == f => s.push_str(&piece),
                _ => runs.push((f, piece)),
            }
        }
    };
    if styles.is_empty() {
        push(font_for(base), 0, total);
    } else {
        let mut start = 0;
        for (i, s) in styles.iter().enumerate() {
            let end = indices.get(i).copied().unwrap_or(total).min(total).max(start);
            // Hidden runs carry link targets and other markers.
            if !s.hidden() {
                push(font_for(s), start, end);
            }
            start = end;
        }
    }
    // Tags show as symbols in front of the text.
    let tags = match mark(t.note_tags()) {
        Some((_, symbols)) => note_tags::prefix(symbols.chars()),
        None => {
            if t.note_tags().len() > 1 {
                SEVERAL_TAGS.set(true);
            }
            note_tags::prefix(t.note_tags().iter().filter_map(|t| note_tags::symbol(t.definition()?.shape() as u16, t.item_status().completed())))
        }
    };
    if !tags.is_empty() {
        let mut font = runs.first().map_or_else(|| font_for(base), |r| r.0.clone());
        (font.link, font.effects, font.back) = (None, 0, None);
        match runs.first_mut() {
            Some((first, s)) if *first == font => s.insert_str(0, &tags),
            _ => runs.insert(0, (font, tags)),
        }
    }
    let mut extra = Extra::default();
    extra.note_ids.extend(marked(t.note_tags()));
    Paragraph { extra, layout, runs }
}
fn marked(tags: &[NoteTag]) -> Option<u32> {
    Some(mark_of(tags)).filter(|id| *id > 0)
}
thread_local! {
    /// Set when a paragraph has more tags than one, which `with_tags` sees to.
    static SEVERAL_TAGS: Cell<bool> = const { Cell::new(false) };
}

fn table(t: &onenote_parser::contents::Table) -> Table {
    let mut rows = Vec::new();
    for row in t.contents() {
        let mut cells = Vec::new();
        for cell in row.contents() {
            let mut blocks = Vec::new();
            for e in cell.contents() {
                element(e, 0, &mut blocks);
            }
            let mut paragraphs: Vec<Paragraph> = blocks
                .into_iter()
                .map(|b| match b {
                    Block::Para(p) => p,
                    Block::Table(t) => layout::nested(t),
                })
                .collect();
            if paragraphs.is_empty() {
                paragraphs.push(Paragraph::default());
            }
            if let Some(fill) = cell.background_color() {
                let (r, g, b) = (fill.r(), fill.g(), fill.b());
                paragraphs[0].layout.cell_fill = Some((r as u32) << 16 | (g as u32) << 8 | b as u32);
            }
            cells.push(paragraphs);
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1);
    for row in &mut rows {
        row.resize_with(columns, || vec![Paragraph::default()]);
    }
    if rows.is_empty() {
        rows.push(vec![vec![Paragraph::default()]]);
    }
    // The number of columns, and then a bit for each.
    rows[0][0][0].extra.placement.fixed = t.cols_locked().iter().skip(1).any(|&b| b != 0);
    // Column widths are in half-inch units.
    let widths: Vec<usize> = t
        .col_widths()
        .iter()
        .map(|w| (w * 720.).round().clamp(1., 30000.) as usize)
        .collect();
    Table {
        widths: if widths.len() == columns { widths } else { vec![] },
        rows,
    }
}

fn picture(i: &Image) -> Option<Paragraph> {
    let mut data = Vec::new();
    i.read()?.take(32 << 20).read_to_end(&mut data).ok()?;
    if !layout::supported(&data) {
        return None;
    }
    let mut pic = crate::pages::picture(data, false).ok()?;
    // Displayed size, in half-inch units.
    if let (Some(w), Some(h)) = (i.layout_max_width(), i.layout_max_height()) {
        if w > 0. && h > 0. {
            pic.width = (w * 720.).round().clamp(60., 31000.) as i32;
            pic.height = (h * 720.).round().clamp(60., 31000.) as i32;
        }
    }
    // A picture aligned right in its outline sits on the right.
    pic.right = [i.layout_alignment_in_parent(), i.layout_alignment_self()]
        .into_iter()
        .flatten()
        .any(|a| format!("{:?}", a.alignment_horizontal()) == "Right");
    let mut p = Paragraph::default();
    p.extra.images.push(pic);
    p.extra.note_ids.extend(marked(i.note_tags()));
    Some(p)
}

/// Ink units are 0.01 mm; page offsets are half inches.
const INK_PER_INCH: f32 = 2540.;

struct Stroke {
    points: Vec<(f32, f32)>,
    width: f32,
    color: u32,
}

fn strokes(ink: &Ink, ox: f32, oy: f32, out: &mut Vec<Stroke>) {
    let ox = ox + ink.offset_horizontal().unwrap_or(0.) * INK_PER_INCH / 2.;
    let oy = oy + ink.offset_vertical().unwrap_or(0.) * INK_PER_INCH / 2.;
    for s in ink.ink_strokes() {
        let points: Vec<(f32, f32)> = s
            .absolute_path()
            .iter()
            .map(|p| (p.x() + ox, p.y() + oy))
            .filter(|p| p.0.is_finite() && p.1.is_finite())
            .collect();
        if !points.is_empty() {
            out.push(Stroke {
                points,
                width: s.width().max(s.height()),
                color: s.color().unwrap_or(0),
            });
        }
    }
    for child in ink.child_groups() {
        strokes(child, ox, oy, out);
    }
}

/// Draws ink strokes into a picture, on white so that it reads in dark mode.
fn drawing(inks: &[&Ink]) -> Option<Paragraph> {
    let mut all = Vec::new();
    for ink in inks {
        strokes(ink, 0., 0., &mut all);
    }
    if all.is_empty() {
        return None;
    }
    let pen = |s: &Stroke| if s.width > 0. && s.width < 2000. { s.width } else { 35. };
    let pad = all.iter().map(pen).fold(0., f32::max) + 50.;
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in all.iter().flat_map(|s| &s.points) {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    let (x0, y0) = (x0 - pad, y0 - pad);
    let (w, h) = ((x1 + pad - x0).max(100.), (y1 + pad - y0).max(100.));
    // 150 dpi, at most 2400 pixels on a side.
    let mut scale = 150. / INK_PER_INCH;
    scale = scale.min(2400. / w).min(2400. / h);
    let (pw, ph) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
    let mut pixmap = tiny_skia::Pixmap::new(pw.max(1), ph.max(1))?;
    pixmap.fill(tiny_skia::Color::WHITE);
    for s in &all {
        // COLORREF: 0x00BBGGRR.
        let c = s.color;
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(c as u8, (c >> 8) as u8, (c >> 16) as u8, 255);
        paint.anti_alias = true;
        let width = (pen(s) * scale).max(1.);
        let at = |p: &(f32, f32)| ((p.0 - x0) * scale, (p.1 - y0) * scale);
        let (sx, sy) = at(&s.points[0]);
        if s.points.len() == 1 {
            // A dot.
            if let Some(path) = tiny_skia::PathBuilder::from_circle(sx, sy, width / 2.) {
                pixmap.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
            }
            continue;
        }
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(sx, sy);
        for p in &s.points[1..] {
            let (x, y) = at(p);
            pb.line_to(x, y);
        }
        if let Some(path) = pb.finish() {
            let stroke = tiny_skia::Stroke {
                width,
                line_cap: tiny_skia::LineCap::Round,
                line_join: tiny_skia::LineJoin::Round,
                ..Default::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, tiny_skia::Transform::identity(), None);
        }
    }
    let png = pixmap.encode_png().ok()?;
    let mut pic = crate::pages::picture(png, false).ok()?;
    // The drawing's real size, at most the width of a page.
    let tw = w / INK_PER_INCH * 1440.;
    let th = h / INK_PER_INCH * 1440.;
    let fit = (9360. / tw).min(1.);
    pic.width = (tw * fit).round().clamp(60., 31000.) as i32;
    pic.height = (th * fit).round().clamp(60., 31000.) as i32;
    let mut p = Paragraph::default();
    p.extra.images.push(pic);
    Some(p)
}

/// Over two hours of OneNote's audio.
const ATTACHMENT_LIMIT: u64 = 60 << 20;
fn attachment(f: &EmbeddedFile) -> Paragraph {
    let name = f.filename().to_owned();
    let mut raw = Vec::new();
    // A larger file stays in its section, but can't be opened from here: a
    // part of it would be worse than none.
    let whole = f.read().take(ATTACHMENT_LIMIT + 1).read_to_end(&mut raw).is_ok_and(|n| n as u64 <= ATTACHMENT_LIMIT);
    let mut p = Paragraph::default();
    let mut font = Font::default();
    if let Some(data) = whole.then(|| package::compound(&package::native(&name, &raw)).ok()).flatten() {
        font.attachment = Some(Arc::new(Attachment {
            class: "Package".into(),
            data,
        }));
    }
    p.runs.push((font, format!("[{name}]")));
    p.extra.note_ids.extend(marked(f.note_tags()));
    p
}

/// Local time: year, month, day, weekday (0 = Sunday), hour, minute.
#[cfg(not(windows))]
fn local(unix: i64) -> Option<(i32, u32, u32, u32, u32, u32)> {
    let d = gtk::glib::DateTime::from_unix_utc(unix).ok()?.to_local().ok()?;
    Some((
        d.year(),
        d.month() as u32,
        d.day_of_month() as u32,
        d.day_of_week() as u32 % 7,
        d.hour() as u32,
        d.minute() as u32,
    ))
}

/// Local time: year, month, day, weekday (0 = Sunday), hour, minute.
#[cfg(windows)]
fn local(unix: i64) -> Option<(i32, u32, u32, u32, u32, u32)> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    // 100 ns intervals since 1601.
    let ticks = u64::try_from(unix.checked_add(11_644_473_600)?.checked_mul(10_000_000)?).ok()?;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    // SAFETY: plain conversions between stack structures.
    unsafe {
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        let mut here: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&file, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut here) == 0
        {
            return None;
        }
        Some((
            here.wYear as i32,
            here.wMonth as u32,
            here.wDay as u32,
            here.wDayOfWeek as u32,
            here.wHour as u32,
            here.wMinute as u32,
        ))
    }
}

/// "Tuesday, October 27, 2020   6:47 AM", as OneNote shows a page's date.
fn date_line((year, month, day, weekday, hour, minute): (i32, u32, u32, u32, u32, u32)) -> String {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September",
        "October", "November", "December",
    ];
    let clock = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!(
        "{}, {} {day}, {year}   {clock}:{minute:02} {}",
        DAYS[weekday as usize % 7],
        MONTHS[(month as usize).clamp(1, 12) - 1],
        if hour < 12 { "AM" } else { "PM" }
    )
}

/// All pages as one document, each page starting on a new page.
pub fn combine(pages: &[Vec<Block>]) -> Vec<Block> {
    let mut out = Vec::new();
    for (i, blocks) in pages.iter().enumerate() {
        for (j, b) in blocks.iter().enumerate() {
            let mut b = b.clone();
            if i > 0 && j == 0 {
                match &mut b {
                    Block::Para(p) => p.extra.page_before = true,
                    Block::Table(_) => {
                        let mut p = Paragraph::default();
                        p.extra.page_before = true;
                        out.push(Block::Para(p));
                    }
                }
            }
            out.push(b);
        }
    }
    out
}
