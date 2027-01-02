//! Obsidian vaults: a folder of Markdown notes with an .obsidian folder.
//!
//! A vault opens like a OneNote notebook. Its top folder and each subfolder
//! with notes become section tabs ("Folder › Subfolder"), and the notes in
//! them become page tabs. Markdown is read with pulldown-cmark, including
//! Obsidian's [[wiki links]] and ![[embedded pictures]]. Saving writes back
//! only the notes that changed, keeping each note's front matter, and reuses
//! the vault's picture files for pictures that were already there.
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use md5::Digest;
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};

use crate::edit::{BOLD, ITALIC, STRIKE, SUBSCRIPT, SUPERSCRIPT};
use crate::drafts::Stamp;
use crate::files::Result;
use crate::odt::{Attachment, Block, Font, Paragraph, Table};
use crate::onenote::{Page, Section};

/// Where a page came from in its vault, to save it back.
#[derive(Debug, Clone, Default)]
pub struct Note {
    pub path: PathBuf,
    /// The file's text: what the page doesn't change stays as it is there.
    pub text: String,
    /// Pictures already in the vault: their hash, and how the note names
    /// them, in the order they are in.
    pub pictures: Vec<([u8; 16], String)>,
    /// The page's title when the file got its name: only another title
    /// renames the file.
    pub title: String,
    /// The file as it was when it was read or last written.
    pub stamp: Stamp,
    /// The note has no file yet.
    pub new: bool,
}

impl Note {
    /// The note's file now holds `text`.
    /// `index` is the vault's `file_index` after that.
    pub fn written(&mut self, text: &str, root: &Path, index: &HashMap<String, PathBuf>) {
        let (_, now) = read_note(text, &self.path, root, index);
        // A picture that was taken out can come back with Undo.
        let gone = std::mem::replace(&mut self.pictures, now.pictures);
        let new = gone.into_iter().filter(|g| !self.pictures.iter().any(|p| p.0 == g.0)).collect::<Vec<_>>();
        self.pictures.extend(new);
        self.text = text.to_owned();
        // Of what was written: another program can have changed it since.
        self.stamp = crate::drafts::stamp_of(&self.path, text.as_bytes());
        self.new = false;
    }
}

/// How a task list item's box shows in the editor.
pub const TASK_DONE: &str = "\u{2611} ";
pub const TASK_OPEN: &str = "\u{2610} ";

/// The note file for a new page in `folder`, named after its title; it is
/// written when the vault is saved.
pub fn new_note(folder: &Path, title: &str) -> Note {
    let stem = safe_name(title);
    let mut path = folder.join(format!("{stem}.md"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{stem} {n}.md"));
        n += 1;
    }
    Note { path, title: title.to_owned(), new: true, ..Note::default() }
}

/// The vault holding `path`: the folder itself or the nearest folder above
/// a note that has an .obsidian folder.
pub fn vault_of(path: &Path) -> Option<PathBuf> {
    let start = if path.is_dir() { Some(path) } else { path.parent() };
    start?
        .ancestors()
        .find(|d| d.join(".obsidian").is_dir())
        .map(Path::to_path_buf)
}

pub fn is_vault_path(path: &Path) -> bool {
    path.is_dir() && path.join(".obsidian").is_dir()
}

/// "vault" for the folder of a vault, "md" for a Markdown file. No other
/// document can be saved as one.
pub fn own_format(path: &Path) -> Option<&'static str> {
    if is_vault_path(path) {
        Some("vault")
    } else {
        is_markdown(path).then_some("md")
    }
}
pub const NOT_MARKDOWN: &str = "Only Markdown files can be saved as Markdown (.md). Choose another format.";
pub const NOT_VAULT: &str = "Documents can't be saved as an Obsidian vault. Choose another format.";
/// Why a document whose own format is `own` can't be saved in format `ext`.
/// An open vault is given as None: it goes to other formats only, since its
/// notes hold more than another vault made from their pages would.
pub fn not_saved_as(ext: &str, own: Option<&str>) -> Option<&'static str> {
    match ext {
        "vault" if own != Some("vault") => Some(NOT_VAULT),
        "md" if own != Some("md") => Some(NOT_MARKDOWN),
        _ => None,
    }
}

fn hidden(name: &str) -> bool {
    name.starts_with('.') || name == "node_modules"
}

/// An opened vault: its folder, its sections and where each page came
/// from, and the section and page to show first.
pub struct Opened {
    pub root: PathBuf,
    pub sections: Vec<Section>,
    pub notes: Vec<Vec<Note>>,
    pub focus: (usize, usize),
    /// What of the vault isn't shown, and why, to be told.
    pub left_out: Option<String>,
}

/// Opens `path` as a vault if it is one, or a note inside one. Returns
/// None for other files, and for a note whose vault can't be read or doesn't
/// show it: that opens as text.
pub fn open(path: &Path) -> Option<Result<Opened>> {
    // A folder opens only as a vault.
    if path.is_dir() && !is_vault_path(path) {
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        return Some(Err(format!(
            "\u{201c}{name}\u{201d} is a folder, not an Obsidian vault. Open a note (.md) in a vault, or a vault's folder (the one that holds its .obsidian folder)."
        )));
    }
    if is_vault_path(path) {
        return Some(open_vault(path).map(|(sections, notes, left_out)| Opened { root: path.to_path_buf(), sections, notes, focus: (0, 0), left_out }));
    }
    if !path.is_file() || !is_markdown(path) {
        return None;
    }
    let path = &std::path::absolute(path).ok()?;
    let root = vault_of(path)?;
    let (sections, notes, left_out) = open_vault(&root).ok()?;
    // The path given can be written another way than the vault's.
    let real = std::fs::canonicalize(path).ok();
    let is = |n: &Note| n.path == *path || n.path.file_name().zip(path.file_name()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b)) && std::fs::canonicalize(&n.path).ok() == real;
    let focus = notes.iter().enumerate().find_map(|(s, list)| list.iter().position(is).map(|p| (s, p)))?;
    Some(Ok(Opened { root, sections, notes, focus, left_out }))
}

/// How much of a vault is read: notes, folders in folders, and files that
/// pictures are looked for in.
const NOTES: usize = 5000;
const DEEP: usize = 64;
const FILES: usize = 200_000;

/// Reads a vault: sections of pages, with where each page came from, and what
/// was left out, if anything.
#[allow(clippy::type_complexity)]
pub fn open_vault(root: &Path) -> Result<(Vec<Section>, Vec<Vec<Note>>, Option<String>)> {
    let Files { index, all, unread } = index_up_to(root, FILES);
    let mut v = Vault { root, index: &index, sections: vec![], notes: vec![], count: 0, seen: HashSet::new(), left: vec![], more: 0, told: HashSet::new() };
    if !all {
        v.leave(root, &format!("it has more than {FILES} files, so some pictures can be missing"));
    }
    v.walk(root, "", 0)?;
    for (p, why) in &unread {
        // What can't be read at all was told already.
        if !v.told.contains(p) {
            v.leave(p, &format!("it couldn't be looked at for pictures ({why})"));
        }
    }
    let left_out = (!v.left.is_empty()).then(|| {
        let more = if v.more > 0 { format!("\n\u{2026} and {} more", v.more) } else { String::new() };
        format!("Not all of this vault is shown. The rest stays as it is in its folder.\n\n{}{more}", v.left.join("\n"))
    });
    if v.sections.is_empty() {
        return Err(left_out.unwrap_or_else(|| "This Obsidian vault has no notes (.md files).".into()));
    }
    Ok((v.sections, v.notes, left_out))
}
struct Vault<'a> {
    root: &'a Path,
    index: &'a HashMap<String, PathBuf>,
    sections: Vec<Section>,
    notes: Vec<Vec<Note>>,
    count: usize,
    seen: HashSet<PathBuf>,
    /// What isn't shown and why, the first few, and how many there are more.
    left: Vec<String>,
    more: usize,
    told: HashSet<PathBuf>,
}
impl Vault<'_> {
    fn leave(&mut self, path: &Path, why: &str) {
        self.told.insert(path.to_path_buf());
        if self.left.len() < 8 {
            let path = path.strip_prefix(self.root).ok().filter(|p| !p.as_os_str().is_empty()).unwrap_or(path);
            self.left.push(format!("\u{2022} {}: {why}", path.display()));
        } else {
            self.more += 1;
        }
    }
    fn walk(&mut self, dir: &Path, group: &str, depth: usize) -> Result<()> {
        if !first_time(dir, &mut self.seen) {
            return Ok(());
        }
        let mut entries = vec![];
        match std::fs::read_dir(dir) {
            Ok(all) => {
                for e in all {
                    match e {
                        Ok(e) => entries.push(e.path()),
                        Err(e) => self.leave(dir, &format!("some of it can't be read ({e})")),
                    }
                }
            }
            Err(e) if depth == 0 => return Err(format!("{}: {e}", dir.display())),
            Err(e) => self.leave(dir, &format!("it can't be read ({e})")),
        }
        entries.retain(|p| !p.file_name().is_some_and(|n| hidden(&n.to_string_lossy())));
        entries.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        let name = if group.is_empty() {
            dir.file_name().map_or_else(|| "Vault".into(), |n| n.to_string_lossy().into_owned())
        } else {
            group.to_owned()
        };
        let mut pages = vec![];
        let mut section_notes = vec![];
        for p in entries.iter().filter(|p| is_markdown(p) && p.is_file()) {
            if !within(self.root, p) {
                self.leave(p, OUTSIDE);
                continue;
            }
            if self.count >= NOTES {
                self.leave(p, &format!("Wordpad++ shows {NOTES} notes at most"));
                continue;
            }
            let (text, stamp) = match crate::drafts::read_stamped(p) {
                Ok(read) => read,
                Err(e) => {
                    self.leave(p, &format!("it can't be read ({e})"));
                    continue;
                }
            };
            // Saving it would replace what can't be read.
            let Ok(text) = String::from_utf8(text) else {
                self.leave(p, "it isn't UTF-8 text");
                continue;
            };
            self.count += 1;
            let (blocks, mut note) = read_note(&text, p, self.root, self.index);
            note.stamp = stamp;
            let title = p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
            // A note that starts with its own name as a heading already has a
            // title, so the page gets no second one.
            let named = match blocks.first() {
                Some(Block::Para(p)) if heading(p) == Some(1) => {
                    let text: String = p.runs.iter().map(|r| r.1.as_str()).collect();
                    text.trim().eq_ignore_ascii_case(title.trim())
                }
                _ => false,
            };
            let mut all = if named { vec![] } else { vec![title_block(&title)] };
            all.extend(blocks);
            pages.push(Page { title, level: 1, blocks: all, origin: crate::onenote::Origin::new() });
            section_notes.push(note);
        }
        if !pages.is_empty() {
            self.sections.push(Section { name: name.clone(), color: None, pages });
            self.notes.push(section_notes);
        }
        for p in entries.iter().filter(|p| p.is_dir()) {
            if !within(self.root, p) {
                self.leave(p, OUTSIDE);
            } else if depth >= DEEP {
                self.leave(p, "it is in too many folders");
            } else {
                let child = p.file_name().unwrap().to_string_lossy().into_owned();
                let group = if group.is_empty() && depth == 0 { child } else { format!("{name} › {child}") };
                self.walk(p, &group, depth + 1)?;
            }
        }
        Ok(())
    }
}
const OUTSIDE: &str = "it is a link to a place outside the vault";

fn is_markdown(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

/// Whether a folder wasn't looked at before. A link in a vault can lead back
/// to a folder that holds it, and following those has no end.
fn first_time(dir: &Path, seen: &mut HashSet<PathBuf>) -> bool {
    seen.insert(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()))
}
/// Whether a file or folder that was found in the vault really is in it, and
/// not behind a link that leads out. Only a link can do that, as the folders
/// above it were looked at.
fn within(root: &Path, path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink()) || really_in(root, path)
}
/// The same for a path where any part can be a link, or isn't there yet.
pub(crate) fn really_in(root: &Path, path: &Path) -> bool {
    let Ok(root) = std::fs::canonicalize(root) else { return false };
    let there = path.ancestors().find(|p| std::fs::symlink_metadata(p).is_ok());
    there.is_some_and(|p| std::fs::canonicalize(p).is_ok_and(|p| p.starts_with(root)))
}

/// Every file in the vault by lower-case name, for ![[name]] embeds. Of
/// several with the same name it has the one in the fewest folders.
pub fn file_index(root: &Path) -> HashMap<String, PathBuf> {
    index_up_to(root, FILES).index
}
/// The files of a vault by their names.
pub(crate) struct Files {
    pub index: HashMap<String, PathBuf>,
    /// There aren't more of them.
    pub all: bool,
    /// The folders that couldn't be read, or not to the end, and why.
    pub unread: Vec<(PathBuf, String)>,
}
/// The same of so many files at most, with what is missing.
pub(crate) fn index_up_to(root: &Path, most: usize) -> Files {
    let mut index: HashMap<String, PathBuf> = HashMap::new();
    let mut unread = vec![];
    let mut stack = vec![root.to_path_buf()];
    let mut count = 0;
    let mut seen = HashSet::new();
    let order = |p: &Path| (p.components().count(), p.to_string_lossy().to_lowercase());
    while let Some(dir) = stack.pop() {
        if !first_time(&dir, &mut seen) {
            continue;
        }
        let all = match std::fs::read_dir(&dir) {
            Ok(all) => all,
            Err(e) => {
                unread.push((dir, e.to_string()));
                continue;
            }
        };
        let mut wrong = None;
        for e in all {
            let e = match e {
                Ok(e) => e,
                Err(e) => {
                    wrong = Some(e.to_string());
                    continue;
                }
            };
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            // What can't be told to be no link can be one.
            if hidden(&name) || e.file_type().map_or(true, |t| t.is_symlink()) && !really_in(root, &p) {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            count += 1;
            if count > most {
                return Files { index, all: false, unread };
            }
            let here = index.entry(name.to_lowercase()).or_insert_with(|| p.clone());
            if order(&p) < order(here) {
                *here = p;
            }
        }
        unread.extend(wrong.map(|why| (dir, why)));
    }
    Files { index, all: true, unread }
}

/// The page title line, as OneNote pages show it.
fn title_block(title: &str) -> Block {
    let mut p = Paragraph::default();
    p.layout.after = 240;
    p.runs.push((
        Font {
            face: "Calibri Light".into(),
            size: 400,
            ..Default::default()
        },
        title.to_owned(),
    ));
    Block::Para(p)
}

/// Heading sizes, H1 to H6, in twentieths of a point.
const HEADINGS: [i32; 6] = [320, 280, 260, 240, 220, 220];
const BODY: i32 = 220;
pub const CODE: &str = "Consolas";
const CODE_BACK: u32 = 0xF2F2F2;
pub const QUOTE: i32 = 720;

fn body_font() -> Font {
    Font {
        face: "Calibri".into(),
        size: BODY,
        ..Default::default()
    }
}

/// Reads one note's Markdown into blocks.
pub fn read_note(text: &str, path: &Path, root: &Path, index: &HashMap<String, PathBuf>) -> (Vec<Block>, Note) {
    let place = Place { note_dir: path.parent().unwrap_or(root).to_path_buf(), root: root.to_path_buf(), index };
    let lines = crate::note_text::plain_lines(text);
    let r = Reader::read(&lines, Pictures::In(place));
    let note = Note {
        path: path.to_path_buf(),
        text: text.to_owned(),
        pictures: r.pictures,
        title: path.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
        ..Note::default()
    };
    (r.blocks, note)
}
/// Where a block is written in the note's text.
#[derive(Default)]
pub struct Mark {
    pub span: Range<usize>,
    /// Places its text can be cut at: how many characters are before it, and
    /// where that is.
    pub cuts: Vec<(usize, usize)>,
    /// Its lines end without Markdown's mark for a line break.
    pub soft: bool,
    /// What a code block's opening fence says, such as its language.
    pub info: String,
    /// A heading too small to be told from bold text.
    pub minor: bool,
}
/// Reads a note's Markdown with where each block is written. `pictures` are
/// embeds that are pictures, which aren't loaded: each is a character linked
/// to how it is written.
pub fn read_marked(text: &str, pictures: &HashSet<&str>) -> (Vec<Block>, Vec<Mark>) {
    let r = Reader::read(text, Pictures::Named(pictures));
    (r.blocks, r.marks)
}

enum Pictures<'a> {
    In(Place<'a>),
    Named(&'a HashSet<&'a str>),
}
struct Place<'a> {
    note_dir: PathBuf,
    root: PathBuf,
    index: &'a HashMap<String, PathBuf>,
}
struct Reader<'a> {
    blocks: Vec<Block>,
    para: Option<Paragraph>,
    fonts: Vec<Font>,
    /// Open lists: ordered or not, and the next number.
    lists: Vec<(bool, u64)>,
    quote: i32,
    table: Option<Table>,
    cell: Option<Vec<Paragraph>>,
    in_image: bool,
    code: bool,
    in_front: bool,
    from: Pictures<'a>,
    pictures: Vec<([u8; 16], String)>,
    /// Where each block is, and the one being read.
    marks: Vec<Mark>,
    mark: Mark,
    source: &'a str,
    /// How many characters the paragraph has, how many links and the like
    /// are open, and where what was read last ends.
    count: usize,
    depth: usize,
    end: usize,
    /// A footnote's own mark was just read: its text follows.
    noted: bool,
}

/// What of Obsidian's Markdown is read.
const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS)
    .union(Options::ENABLE_WIKILINKS)
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_MATH);

impl<'a> Reader<'a> {
    fn read(text: &'a str, from: Pictures<'a>) -> Self {
        let mut r = Reader {
            blocks: vec![],
            para: None,
            fonts: vec![body_font()],
            lists: vec![],
            quote: 0,
            table: None,
            cell: None,
            in_image: false,
            code: false,
            in_front: false,
            from,
            pictures: vec![],
            marks: vec![],
            mark: Mark::default(),
            source: text,
            count: 0,
            depth: 0,
            end: 0,
            noted: false,
        };
        for (event, at) in Parser::new_ext(text, OPTIONS).into_offset_iter() {
            r.event(event, at);
        }
        r.flush();
        r
    }
    /// What was read is part of the block being read.
    fn cover(&mut self, at: Range<usize>) {
        if self.table.is_none() {
            let span = &mut self.mark.span;
            *span = if span.start == span.end { at } else { span.start.min(at.start)..span.end.max(at.end) };
        }
    }
    /// The text can be cut here, outside of links and emphasis.
    fn cut(&mut self, at: usize) {
        if self.depth == 0 && self.table.is_none() && !self.code && !self.in_image {
            self.mark.cuts.push((self.count, at));
        }
    }
    /// Text, a break or the like begins.
    fn begin(&mut self, at: &Range<usize>) {
        // A backslash that escapes it isn't part of it.
        let escaped = at.start > self.end && self.source.as_bytes().get(at.start - 1) == Some(&b'\\');
        self.cut(at.start - escaped as usize);
        self.cover(at.clone());
    }
    fn finish(&mut self, at: &Range<usize>) {
        self.cut(at.end);
        self.end = at.end;
    }
    fn push(&mut self, b: Block) {
        self.blocks.push(b);
        self.marks.push(std::mem::take(&mut self.mark));
        self.count = 0;
    }
    fn font(&self) -> Font {
        self.fonts.last().cloned().unwrap_or_else(body_font)
    }
    fn push_font(&mut self, change: impl FnOnce(&mut Font)) {
        let mut f = self.font();
        change(&mut f);
        self.fonts.push(f);
    }
    fn start_para(&mut self) {
        if self.para.is_none() {
            let mut p = Paragraph::default();
            p.layout.after = if self.lists.is_empty() { 160 } else { 40 };
            p.layout.left = self.quote;
            if let Some(depth) = self.lists.len().checked_sub(1) {
                p.layout.left += 360 * (depth as i32 + 1);
            }
            self.para = Some(p);
        }
    }
    fn text(&mut self, t: &str) {
        if self.in_front || self.in_image {
            return;
        }
        self.start_para();
        if self.cell.is_none() {
            self.count += t.chars().count();
        }
        let f = self.font();
        let p = self.para.as_mut().unwrap();
        match p.runs.last_mut() {
            Some((last, s)) if *last == f => s.push_str(t),
            _ => p.runs.push((f, t.to_owned())),
        }
    }
    fn flush(&mut self) {
        if let Some(p) = self.para.take() {
            match self.cell.as_mut() {
                Some(cell) => cell.push(p),
                None => self.push(Block::Para(p)),
            }
        }
    }
    /// A picture, or an embed of something else, written as `source`.
    fn picture(&mut self, dest: &str, wiki: bool, source: &str) {
        self.in_image = false;
        // In a table, bars are escaped again when it is written.
        let source = &if self.cell.is_some() { source.replace("\\|", "|") } else { source.to_owned() };
        let place = match &self.from {
            Pictures::In(place) => place,
            Pictures::Named(names) if names.contains(source.as_str()) => {
                self.push_font(|f| f.link = Some(format!("{}{source}", crate::note_text::PICTURE)));
                self.text("\u{fffc}");
                self.fonts.pop();
                self.in_image = true;
                return;
            }
            Pictures::Named(_) => return self.other_embed(source),
        };
        let name = dest.split('|').next().unwrap_or(dest).trim();
        let found = leads_to(&place.root, &place.note_dir, place.index, name, wiki);
        // Looked at again right before it is read: links can have changed.
        let picture = found
            .filter(|p| really_in(&place.root, p))
            .and_then(|p| crate::files::read(&p).ok())
            .filter(|d| crate::layout::insertable(d))
            .and_then(|d| {
                let hash: [u8; 16] = md5::Md5::digest(&d).into();
                crate::pages::picture(d, false).ok().map(|p| (hash, p))
            });
        match picture {
            Some((hash, pic)) => {
                self.pictures.push((hash, source.to_owned()));
                self.start_para();
                // A picture after text in the paragraph stays after it.
                let p = self.para.as_mut().unwrap();
                let at: usize = p.runs.iter().map(|r| r.1.len()).sum();
                if at > 0 || !p.extra.placement.inline_at.is_empty() {
                    p.extra.placement.inline_at.resize(p.extra.images.len(), 0);
                    p.extra.placement.inline_at.push(at);
                }
                p.extra.images.push(pic);
            }
            // Keep embeds of notes and other files as written.
            None => return self.other_embed(source),
        }
        self.in_image = true;
    }
    fn other_embed(&mut self, source: &str) {
        self.text(source);
        // The text inside it was in `source` too.
        self.in_image = true;
    }
    fn event(&mut self, event: Event, at: Range<usize>) {
        let inline = matches!(event, Event::Text(_) | Event::Code(_) | Event::Html(_) | Event::InlineHtml(_) | Event::SoftBreak | Event::HardBreak | Event::TaskListMarker(_) | Event::FootnoteReference(_) | Event::InlineMath(_) | Event::DisplayMath(_));
        let inline = inline && !self.in_front;
        if inline {
            self.begin(&at);
        }
        let before = self.count;
        let written = &self.source[at.clone()];
        // Text that is written as it reads can be cut anywhere.
        let as_is = matches!(&event, Event::Text(t) | Event::Html(t) if **t == *written);
        self.read_event(event, at.clone());
        if inline {
            if as_is {
                for (n, (i, _)) in written.char_indices().enumerate().skip(1).take(self.count.saturating_sub(before + 1)) {
                    if self.depth == 0 && self.table.is_none() && !self.code && !self.in_image {
                        self.mark.cuts.push((before + n, at.start + i));
                    }
                }
            }
            self.finish(&at);
        }
    }
    fn read_event(&mut self, event: Event, at: Range<usize>) {
        let source = self.source;
        match event {
            Event::Start(tag) => match tag {
                Tag::MetadataBlock(_) => self.in_front = true,
                Tag::Paragraph => {
                    // Another paragraph of a list item is one of its own.
                    let more = self.para.as_ref().is_some_and(|p| !p.runs.is_empty() || !p.extra.images.is_empty());
                    if more && self.cell.is_none() && !std::mem::take(&mut self.noted) {
                        self.flush();
                    }
                    self.start_para();
                    self.cover(at);
                }
                Tag::HtmlBlock => {
                    self.flush();
                    self.cover(at);
                }
                Tag::FootnoteDefinition(label) => {
                    self.flush();
                    let mark = format!("[^{label}]: ");
                    self.begin(&(at.start..at.start + 1));
                    self.text(&mark);
                    self.noted = true;
                }
                Tag::Heading { level, .. } => {
                    self.flush();
                    let i = match level {
                        HeadingLevel::H1 => 0,
                        HeadingLevel::H2 => 1,
                        HeadingLevel::H3 => 2,
                        HeadingLevel::H4 => 3,
                        HeadingLevel::H5 => 4,
                        HeadingLevel::H6 => 5,
                    };
                    self.push_font(|f| {
                        f.size = HEADINGS[i];
                        f.effects |= BOLD;
                    });
                    self.start_para();
                    self.cover(at);
                    self.mark.minor = i > 3;
                    if let Some(p) = self.para.as_mut() {
                        p.layout.before = 120;
                    }
                }
                Tag::BlockQuote(_) => {
                    self.flush();
                    self.quote += QUOTE;
                }
                Tag::CodeBlock(kind) => {
                    self.flush();
                    let info = match kind {
                        CodeBlockKind::Fenced(info) => info.to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    self.cover(at.clone());
                    self.mark.cuts.push((0, at.start));
                    self.mark.info = info;
                    self.code = true;
                    self.push_font(|f| {
                        f.face = CODE.into();
                        f.back = Some(CODE_BACK);
                    });
                }
                Tag::List(start) => {
                    self.flush();
                    self.lists.push((start.is_some(), start.unwrap_or(1)));
                }
                Tag::Item => {
                    self.flush();
                    self.start_para();
                    self.cover(at.start..at.start + 1);
                    let (ordered, next) = *self.lists.last().unwrap_or(&(false, 1));
                    let p = self.para.as_mut().unwrap();
                    p.layout.list = if ordered { 2 } else { 1 };
                    p.layout.first = -360;
                    if ordered && next > 1 {
                        p.layout.list_start = next.min(u16::MAX as u64) as u16;
                    }
                    if let Some(l) = self.lists.last_mut() {
                        l.1 += 1;
                    }
                }
                Tag::Table(_) => {
                    self.flush();
                    self.cover(at.clone());
                    self.mark.cuts.push((0, at.start));
                    self.table = Some(Table::default());
                }
                Tag::TableHead | Tag::TableRow => {
                    if let Some(t) = self.table.as_mut() {
                        t.rows.push(vec![]);
                    }
                }
                Tag::TableCell => {
                    self.cell = Some(vec![]);
                    self.start_para();
                }
                Tag::Emphasis => self.enter(&at, |f| f.effects |= ITALIC),
                Tag::Strong => self.enter(&at, |f| f.effects |= BOLD),
                Tag::Strikethrough => self.enter(&at, |f| f.effects |= STRIKE),
                Tag::Superscript => self.enter(&at, |f| f.effects |= SUPERSCRIPT),
                Tag::Subscript => self.enter(&at, |f| f.effects |= SUBSCRIPT),
                Tag::Link { link_type, dest_url, .. } => {
                    let target = match link_type {
                        // In a table, the bar before its text is escaped.
                        LinkType::WikiLink { .. } if self.cell.is_some() => format!("wiki:{}", dest_url.trim_end_matches('\\')),
                        LinkType::WikiLink { .. } => format!("wiki:{dest_url}"),
                        _ => dest_url.to_string(),
                    };
                    self.enter(&at, |f| f.link = Some(target));
                }
                Tag::Image { link_type, dest_url, .. } => {
                    self.begin(&at);
                    self.picture(&dest_url, matches!(link_type, LinkType::WikiLink { .. }), &source[at]);
                }
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::MetadataBlock(_) => self.in_front = false,
                TagEnd::HtmlBlock => {
                    if let Some((_, s)) = self.para.as_mut().and_then(|p| p.runs.last_mut()) {
                        s.truncate(s.trim_end_matches('\u{000b}').len());
                    }
                    self.flush();
                }
                TagEnd::FootnoteDefinition => {
                    self.noted = false;
                    self.flush();
                }
                TagEnd::Paragraph => {
                    if self.lists.is_empty() && self.cell.is_none() {
                        self.flush();
                    }
                }
                TagEnd::Heading(_) => {
                    self.fonts.pop();
                    self.flush();
                }
                TagEnd::BlockQuote(_) => {
                    self.flush();
                    self.quote -= QUOTE;
                }
                TagEnd::CodeBlock => {
                    self.code = false;
                    self.fonts.pop();
                    // A code block's last line ends with a line break.
                    if let Some(p) = self.para.as_mut() {
                        if let Some((_, s)) = p.runs.last_mut() {
                            while s.ends_with('\u{000b}') {
                                s.pop();
                            }
                        }
                    }
                    self.flush();
                }
                TagEnd::List(_) => {
                    self.flush();
                    self.lists.pop();
                }
                TagEnd::Item => self.flush(),
                TagEnd::TableCell => {
                    self.flush();
                    let cell = self.cell.take().unwrap_or_default();
                    if let Some(row) = self.table.as_mut().and_then(|t| t.rows.last_mut()) {
                        row.push(if cell.is_empty() { vec![Paragraph::default()] } else { cell });
                    }
                }
                TagEnd::TableHead => {
                    // The header row is bold.
                    if let Some(row) = self.table.as_mut().and_then(|t| t.rows.last_mut()) {
                        for p in row.iter_mut().flatten() {
                            for (f, _) in &mut p.runs {
                                f.effects |= BOLD;
                            }
                        }
                    }
                }
                TagEnd::Table => {
                    if let Some(mut t) = self.table.take() {
                        let columns = t.rows.iter().map(Vec::len).max().unwrap_or(1);
                        for row in &mut t.rows {
                            row.resize_with(columns, || vec![Paragraph::default()]);
                        }
                        self.push(Block::Table(t));
                    }
                }
                TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Superscript
                | TagEnd::Subscript
                | TagEnd::Link => {
                    self.fonts.pop();
                    self.depth -= 1;
                    self.finish(&at);
                }
                TagEnd::Image => {
                    self.in_image = false;
                    self.finish(&at);
                }
                _ => {}
            },
            Event::Text(t) => {
                if self.code {
                    // One paragraph for the block, with line breaks.
                    self.start_para();
                    self.text(&t.replace('\n', "\u{000b}"));
                } else {
                    self.text(&t);
                }
            }
            Event::Code(t) => {
                self.push_font(|f| f.face = CODE.into());
                self.text(&t);
                self.fonts.pop();
            }
            Event::Html(t) | Event::InlineHtml(t) => self.lines(&t),
            // Obsidian shows a line break where the text has one.
            Event::SoftBreak => self.lines("\n"),
            Event::HardBreak => self.text("\u{000b}"),
            Event::Rule => {
                self.flush();
                let mut p = Paragraph::default();
                p.layout.rule = 2;
                self.cover(at);
                self.push(Block::Para(p));
            }
            // A task shows as a ticked or empty box; saving writes it back
            // as "[x]" or "[ ]".
            Event::TaskListMarker(done) => self.text(if done { TASK_DONE } else { TASK_OPEN }),
            Event::FootnoteReference(t) => self.text(&format!("[^{t}]")),
            Event::InlineMath(t) => self.lines(&format!("${t}$")),
            Event::DisplayMath(t) => self.lines(&format!("$${t}$$")),
        }
    }
    /// Text as it is written, on as many lines.
    fn lines(&mut self, t: &str) {
        self.mark.soft |= t.contains('\n') && self.cell.is_none();
        self.text(&t.replace('\n', "\u{000b}"));
    }
    /// Emphasis or a link begins.
    fn enter(&mut self, at: &Range<usize>, change: impl FnOnce(&mut Font)) {
        self.begin(at);
        self.depth += 1;
        self.push_font(change);
    }
}

/// The file of the vault that an embed in a note in `note_dir` is of.
fn leads_to(root: &Path, note_dir: &Path, index: &HashMap<String, PathBuf>, name: &str, wiki: bool) -> Option<PathBuf> {
    // A wiki link has a name as it is, and an address has it coded: `%20` for a
    // space. As not every program keeps to that, the other way comes second.
    let decoded = percent_decode(name);
    let ways = if wiki { [name, &decoded] } else { [&decoded, name] };
    let found = ways.into_iter().take(if decoded == name { 1 } else { 2 }).find_map(|name| {
        let file = |dir: &Path| inside(root, dir, name).filter(|p| p.is_file() && really_in(root, p));
        // As in Obsidian: `./` is beside the note, and else a place counted from
        // the vault's own folder comes first.
        let beside = name.starts_with("./") || name.starts_with("../");
        if !wiki || beside {
            return file(note_dir).or_else(|| file(root).filter(|_| !beside));
        }
        let parts: Vec<String> = name.split(['/', '\\']).filter(|p| !p.is_empty()).map(str::to_lowercase).collect();
        let named = || parts.last().and_then(|b| index.get(b).cloned()).filter(|p| really_in(root, p));
        // A folder that is named counts, also if it is in others.
        let fits = |p: &PathBuf| p.components().rev().zip(parts.iter().rev()).all(|(a, b)| a.as_os_str().to_string_lossy().to_lowercase() == *b);
        file(root).or_else(|| file(note_dir)).or_else(|| named().filter(|p| parts.len() == 1 || fits(p)))
    });
    found
}
/// An embed of the file `at` for a note in `note_dir`, which leads to that
/// one and no other. `way` is what comes before the file's name in a wiki link.
fn embed_of(root: &Path, note_dir: &Path, way: &str, at: &Path) -> String {
    let name = at.file_name().unwrap_or_default().to_string_lossy();
    let link = format!("{way}{name}");
    // Read as the note will be: some signs mean something else in Markdown.
    let right = |text: &str| {
        let image = |e| if let Event::Start(Tag::Image { link_type, dest_url, .. }) = e { Some((dest_url, matches!(link_type, LinkType::WikiLink { .. }))) } else { None };
        let found = Parser::new_ext(text, OPTIONS).find_map(image).and_then(|(link, wiki)| leads_to(root, note_dir, &HashMap::new(), &link, wiki));
        found.is_some_and(|p| crate::files::is_same(&p, at))
    };
    // These mean something else in a wiki link, or with others in the line.
    let wiki = format!("![[{link}]]");
    if !link.contains(['#', '^', '[', ']', '|', '\\', '$', '`']) && right(&wiki) {
        return wiki;
    }
    // An address can have them coded. It is counted from the note.
    let same = note_dir.components().zip(at.components()).take_while(|(a, b)| a == b).count();
    let up = note_dir.components().count() - same;
    let down: Vec<String> = at.components().skip(same).map(|c| percent_encode(&c.as_os_str().to_string_lossy())).collect();
    let address = format!("![]({}{})", if up == 0 { "./".into() } else { "../".repeat(up) }, down.join("/"));
    if right(&address) { address } else { wiki }
}
fn percent_encode(name: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ',' | '~' | '+' | '=' | '@' | '!');
    name.chars().map(|c| if plain(c) { c.to_string() } else { c.to_string().bytes().map(|b| format!("%{b:02X}")).collect() }).collect()
}
/// Where a note's link leads from `dir`, if that is in the vault. A note can
/// come from anyone: a link to elsewhere isn't even looked at, since on
/// Windows looking at `//host/share/a.png` signs in to that computer. A path
/// that starts with a slash begins at the vault's folder, as in Obsidian.
fn inside(root: &Path, dir: &Path, link: &str) -> Option<PathBuf> {
    use std::path::Component;
    let rooted = link.starts_with(['/', '\\']);
    let mut path = if rooted { root.to_path_buf() } else { dir.to_path_buf() };
    for part in Path::new(link.trim_start_matches(['/', '\\'])).components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::CurDir => {}
            Component::ParentDir if path != root && path.starts_with(root) => {
                path.pop();
            }
            _ => return None,
        }
    }
    path.starts_with(root).then_some(path)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let digit = |i: usize| bytes.get(i).and_then(|b| (*b as char).to_digit(16));
    while i < bytes.len() {
        if let (b'%', Some(a), Some(b)) = (bytes[i], digit(i + 1), digit(i + 2)) {
            out.push((a * 16 + b) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ----- Writing Markdown ----------------------------------------------------

/// Where new pictures go: the vault's attachment folder if one is set,
/// otherwise its top folder. That also where the setting leads out of the
/// vault, which someone else can have made, or its name isn't text. With how a
/// link starts that leads there: a name alone can be that of another file, now
/// or later.
fn attachment_folder(root: &Path, note_dir: &Path) -> (PathBuf, String) {
    let all = std::fs::read(root.join(".obsidian/app.json")).ok().and_then(|s| serde_json::from_slice::<serde_json::Value>(&s).ok());
    let setting = all.as_ref().and_then(|a| a["attachmentFolderPath"].as_str()).unwrap_or_default();
    let (from, folder) = match setting.strip_prefix("./") {
        Some(beside) => (note_dir, inside(root, note_dir, beside)),
        None => (root, inside(root, root, setting)),
    };
    let Some(folder) = folder.filter(|f| really_in(root, f)) else { return (root.to_path_buf(), String::new()) };
    let (way, start) = if from == root { (folder.strip_prefix(root), "") } else { folder.strip_prefix(from).map_or_else(|_| (folder.strip_prefix(root), ""), |w| (Ok(w), "./")) };
    let way: String = way.map_or_else(|_| String::new(), |w| w.components().map(|c| format!("{}/", c.as_os_str().to_string_lossy())).collect());
    if way.contains('\u{fffd}') { (root.to_path_buf(), String::new()) } else { (folder, format!("{start}{way}")) }
}

/// Writes a page as Markdown. New pictures are saved as files in the vault.
pub fn write_note(blocks: &[Block], note: &Note, root: &Path) -> Result<String> {
    let body = strip_title(blocks);
    // Pictures placed freely on the title lines stay, at the top.
    let mut placed = Paragraph::default();
    for b in &blocks[..blocks.len() - body.len()] {
        if let Block::Para(p) = b {
            placed.extra.images.extend(p.extra.images.iter().filter(|p| p.at.is_some()).cloned());
        }
    }
    if placed.extra.images.is_empty() {
        return crate::note_text::write(body, note, root);
    }
    let all: Vec<Block> = std::iter::once(Block::Para(placed)).chain(body.iter().cloned()).collect();
    crate::note_text::write(&all, note, root)
}

/// The title line the importer adds is the file name, not part of the note.
fn strip_title(blocks: &[Block]) -> &[Block] {
    match blocks.first() {
        Some(Block::Para(p)) if p.runs.first().is_some_and(|(f, _)| f.size == 400 && f.face == "Calibri Light") => {
            let rest = &blocks[1..];
            // OneNote pages also have a date line under the title.
            match rest.first() {
                Some(Block::Para(p)) if p.runs.first().is_some_and(|(f, _)| f.size == 180 && f.color == Some(0x767676)) => &rest[1..],
                _ => rest,
            }
        }
        _ => blocks,
    }
}

/// The text of a page's title line, when it has one.
pub fn title_line(blocks: &[Block]) -> Option<String> {
    match blocks.first() {
        Some(Block::Para(p)) if strip_title(blocks).len() < blocks.len() => Some(text_of(p).trim().to_owned()),
        _ => None,
    }
}
/// Makes the title line a heading of the note, which saving doesn't leave
/// out.
pub fn title_to_heading(blocks: &mut [Block]) {
    if let Some(Block::Para(p)) = blocks.first_mut() {
        for (f, _) in &mut p.runs {
            f.size = HEADINGS[0];
            f.effects |= BOLD;
        }
    }
}
fn text_of(p: &Paragraph) -> String {
    p.runs.iter().map(|r| r.1.as_str()).collect()
}
/// Whether a paragraph is (part of) a code block.
pub fn is_code(p: &Paragraph) -> bool {
    p.layout.list == 0
        && p.extra.nested.is_none()
        && !text_of(p).trim().is_empty()
        && p.runs.iter().all(|(f, t)| f.attachment.is_none() && (f.face == CODE || t.trim().is_empty()))
}
pub fn hash(picture: &[u8]) -> [u8; 16] {
    md5::Md5::digest(picture).into()
}
/// Saves a new picture in the vault, Obsidian style, and returns the embed
/// for it.
pub fn save_picture(pic: &crate::layout::Picture, note: &Note, root: &Path) -> Result<String> {
    // A JPEG XL picture is saved as its original file.
    let data = pic.stored();
    let ext = match () {
        _ if pic.original.is_some() => "jxl",
        _ if pic.data.starts_with(b"\x89PNG") => "png",
        _ if pic.data.starts_with(&[0xFF, 0xD8]) => "jpg",
        _ if pic.data.starts_with(b"GIF8") => "gif",
        _ => "bmp",
    };
    save_new(&format!("Pasted image {}", timestamp()), &format!(".{ext}"), data, note, root)
}
/// Saves an attached file in the vault under its name, and returns the embed
/// for it. None for an embedded object that isn't a file.
pub fn save_file(a: &Attachment, note: &Note, root: &Path) -> Result<Option<String>> {
    let Some((name, data)) = crate::onenote_write::attached_file(a) else { return Ok(None) };
    let name = safe_name(&name);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_owned(), format!(".{ext}")),
        _ => (name.clone(), String::new()),
    };
    save_new(&stem, &ext, &data, note, root).map(Some)
}
/// The same file again is the one there already; another one with its name
/// gets a number.
pub(crate) fn save_new(stem: &str, ext: &str, data: &[u8], note: &Note, root: &Path) -> Result<String> {
    let note_dir = note.path.parent().unwrap_or(root);
    let (place, way) = attachment_folder(root, note_dir);
    std::fs::create_dir_all(&place).map_err(|e| e.to_string())?;
    // Where it really is, so that no link leads elsewhere from here on.
    let real = std::fs::canonicalize(&place).and_then(|f| Ok((std::fs::canonicalize(root)?, f))).map_err(|e| format!("{}: {e}", place.display()))?;
    let folder = Some(real.1).filter(|f| f.starts_with(&real.0)).ok_or_else(|| format!("{} leads out of the vault, so nothing was saved there.", place.display()))?;
    let mut name = format!("{stem}{ext}");
    for n in 2..10_000 {
        let at = folder.join(&name);
        match std::fs::symlink_metadata(&at) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if crate::files::make_new(&at, data)? {
                    return Ok(embed_of(root, note_dir, &way, &place.join(&name)));
                }
            }
            Err(e) => return Err(format!("{}: {e}", at.display())),
            // A link takes the name, and isn't followed.
            Ok(m) if m.is_file() && m.len() == data.len() as u64 && std::fs::read(&at).is_ok_and(|d| d == data) => return Ok(embed_of(root, note_dir, &way, &place.join(&name))),
            Ok(_) => {}
        }
        name = format!("{stem} {n}{ext}");
    }
    Err(format!("There are too many files named \u{201c}{stem}{ext}\u{201d} in the vault."))
}

/// How long the embed is that `s` starts with: `![[note]]`, or a picture
/// that isn't in the vault, `![text](address)`. The editor shows these as
/// they are written.
pub fn embed(s: &str) -> Option<usize> {
    let rest = s.strip_prefix("![")?;
    let end = match rest.strip_prefix('[') {
        Some(name) => name.find("]]").filter(|&n| n > 0)? + 5,
        None => {
            let to = rest.find("](")? + 4;
            to + s[to..].find(')')? + 1
        }
    };
    (!s[2..end].contains("![")).then_some(end)
}
/// A heading level from a paragraph whose text is all bold at one of the
/// heading sizes.
pub fn heading(p: &Paragraph) -> Option<usize> {
    let mut size = None;
    for (f, t) in &p.runs {
        if t.trim().is_empty() {
            continue;
        }
        if f.effects & BOLD == 0 {
            return None;
        }
        match size {
            None => size = Some(f.size),
            Some(s) if s != f.size => return None,
            _ => {}
        }
    }
    match size? {
        s if s >= 320 => Some(1),
        s if s >= 280 => Some(2),
        s if s >= 260 => Some(3),
        s if s >= 240 => Some(4),
        _ => None,
    }
}

fn timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}{m:02}{d:02}{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// A file name for a note or folder, without characters Windows forbids or
/// Obsidian links can't hold.
pub fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '#' | '^' | '[' | ']') || c.is_control() { '_' } else { c })
        .collect();
    let s = s.trim().trim_end_matches('.').to_owned();
    if s.is_empty() { "Untitled".into() } else { s }
}

/// A section of an open vault, to move its folder and files after its tabs.
pub struct Tabs {
    /// Its full name, and the one it had when its folder was read.
    pub name: String,
    pub was: String,
    /// Its pages' titles with their notes.
    pub pages: Vec<(String, Note)>,
}

/// Moves the folders and note files of renamed tabs in the vault at `root`,
/// so they match their tabs; what wasn't renamed keeps its name as it is. The
/// vault's own folder is never renamed. Returns each note's path now, and how
/// many files and folders moved. Everything is checked first, and a move that
/// fails takes the others back, so an error leaves the vault as it was.
pub fn apply_renames(root: &Path, sections: &[Tabs]) -> Result<(Vec<Vec<PathBuf>>, usize)> {
    let lower = |p: &Path| p.file_name().map_or_else(String::new, |n| n.to_string_lossy().to_lowercase());
    // Folders with a new name, and files with one, by where they are now.
    let mut folders: Vec<(PathBuf, String)> = vec![];
    for s in sections {
        let Some(dir) = s.pages.first().and_then(|(_, n)| n.path.parent()) else { continue };
        let name = crate::tabs::short_name(&s.name);
        if name == crate::tabs::short_name(&s.was) || dir == root || !dir.starts_with(root) {
            continue;
        }
        let want = safe_name(name);
        if dir.file_name().is_some_and(|n| n.to_string_lossy() != want) && !folders.iter().any(|f| f.0 == dir) {
            folders.push((dir.to_path_buf(), want));
        }
    }
    let mut files: Vec<(PathBuf, String)> = vec![];
    // Notes that need a name of their own: renamed ones and new ones.
    let mut named: Vec<(PathBuf, bool)> = vec![];
    let mut names: Vec<Vec<String>> = vec![];
    for s in sections {
        let mut list = vec![];
        for (title, note) in &s.pages {
            let old = note.path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let ext = note.path.extension().map_or_else(|| "md".into(), |e| e.to_string_lossy());
            let want = if *title == note.title { old.clone() } else { format!("{}.{ext}", safe_name(title)) };
            if want != old && !note.new && note.path.exists() {
                files.push((note.path.clone(), want.clone()));
            }
            if want != old || note.new {
                named.push((note.path.with_file_name(&want), note.new));
            }
            list.push(want);
        }
        names.push(list);
    }
    // Names that differ in case only are one file on Windows and macOS, and
    // a vault is often shared with those.
    let mut taken = std::collections::HashSet::new();
    let folder_targets = folders.iter().map(|(d, n)| (d.with_file_name(n), false));
    for (target, new) in folder_targets.chain(named) {
        let parent = target.parent().unwrap_or(root).to_path_buf();
        let name = lower(&target);
        if !taken.insert((parent.clone(), name.clone())) {
            return Err(format!("Two notes or folders would both be named \u{201c}{}\u{201d}. Rename one of them, then save again.", target.file_name().unwrap_or_default().to_string_lossy()));
        }
        // What is there already is in the way, unless it moves as well.
        let there = |p: &Path| lower(p) == name && !files.iter().chain(&folders).any(|m| m.0 == p);
        let unread = |e: std::io::Error| format!("{} can't be read, so nothing was renamed: {e}", parent.display());
        let all = match std::fs::read_dir(&parent) {
            Ok(all) => all.map(|e| e.map(|e| e.path())).collect::<std::io::Result<Vec<_>>>().map_err(unread)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(unread(e)),
        };
        if all.iter().any(|p| there(p)) {
            let what = if new { "Give the new note" } else { "Choose" };
            return Err(format!("{} already exists. {what} another name.", target.display()));
        }
    }
    // Where a path goes when the folders above it have moved.
    let moved_path = |path: &Path| -> PathBuf {
        let (mut old, mut now) = (PathBuf::new(), PathBuf::new());
        for part in path.components() {
            old.push(part);
            match folders.iter().find(|f| f.0 == old) {
                Some((_, name)) => now.push(name),
                None => now.push(part),
            }
        }
        now
    };
    let parent_moved = |path: &Path| path.parent().map_or_else(PathBuf::new, moved_path);
    // Outer folders first, so each inner one is found where that went.
    let mut steps: Vec<Vec<(PathBuf, PathBuf)>> = vec![];
    let mut depths: Vec<usize> = folders.iter().map(|f| f.0.components().count()).collect();
    depths.sort();
    depths.dedup();
    for d in depths {
        let level = folders.iter().filter(|f| f.0.components().count() == d);
        steps.push(level.map(|(dir, name)| (parent_moved(dir).join(dir.file_name().unwrap_or_default()), parent_moved(dir).join(name))).collect());
    }
    steps.push(files.iter().map(|(file, name)| (parent_moved(file).join(file.file_name().unwrap_or_default()), parent_moved(file).join(name))).collect());
    let mut done = vec![];
    for step in steps {
        if let Err(err) = move_all(step, &mut done) {
            let back = |(from, to): &(PathBuf, PathBuf)| match rename(to, from) {
                Ok(true) => None,
                Ok(false) => Some(format!("\n{}: there is another \u{201c}{}\u{201d} now", to.display(), from.file_name().unwrap_or_default().to_string_lossy())),
                Err(e) => Some(format!("\n{}: {e}", to.display())),
            };
            let stuck: String = done.iter().rev().filter_map(back).collect();
            return Err(if stuck.is_empty() { err } else { format!("{err}\n\nThese couldn't get their old names back:{stuck}") });
        }
    }
    let paths = sections
        .iter()
        .zip(names)
        .map(|(s, names)| s.pages.iter().zip(names).map(|((_, n), name)| parent_moved(&n.path).join(name)).collect())
        .collect();
    Ok((paths, folders.len() + files.len()))
}
/// Whether two names that differ in case at most are the same file or folder.
fn is_one(a: &Path, b: &Path) -> bool {
    if a.to_string_lossy().to_lowercase() != b.to_string_lossy().to_lowercase() {
        return false;
    }
    #[cfg(unix)]
    let same = std::fs::symlink_metadata(a).is_ok_and(|a| std::fs::symlink_metadata(b).is_ok_and(|b| {
        use std::os::unix::fs::MetadataExt;
        (a.dev(), a.ino()) == (b.dev(), b.ino())
    }));
    #[cfg(not(unix))]
    let same = crate::files::is_same(a, b);
    a == b || same
}
/// Gives a file or folder another name; false if that is another one's.
fn rename(from: &Path, to: &Path) -> std::io::Result<bool> {
    if is_one(from, to) { std::fs::rename(from, to).map(|_| true) } else { crate::swap::rename_new(from, to) }
}
/// Moves files or folders of which some may take the names of others. Each
/// move made goes into `done`.
pub(crate) fn move_all(mut moves: Vec<(PathBuf, PathBuf)>, done: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    let taken = |to: &Path| format!("Another program has just made {}, so nothing was renamed. Save again.", to.display());
    let mut go = |from: &Path, to: &Path| -> Result<()> {
        if !rename(from, to).map_err(|e| format!("{}: {e}", from.display()))? {
            return Err(taken(to));
        }
        done.push((from.to_path_buf(), to.to_path_buf()));
        Ok(())
    };
    while !moves.is_empty() {
        // One whose new name is free, or is its own in another case.
        let free = moves.iter().position(|(from, to)| is_one(from, to) || std::fs::symlink_metadata(to).is_err());
        if let Some(i) = free {
            let (from, to) = moves.remove(i);
            go(&from, &to)?;
            continue;
        }
        // Names that aren't of one that moves as well never get free.
        if let Some((_, to)) = moves.iter().find(|(_, to)| !moves.iter().any(|(from, _)| is_one(from, to))) {
            return Err(taken(to));
        }
        // They trade names: one steps aside, and the next can go.
        let aside = moves[0].0.with_file_name(format!(".wordpad-{}", uuid::Uuid::new_v4().simple()));
        go(&moves[0].0, &aside)?;
        moves[0].0 = aside;
    }
    Ok(())
}

/// How many embedded objects on these pages a vault can't hold: ones made by
/// other programs, which aren't files.
pub fn objects_left_out(sections: &[Section]) -> usize {
    sections
        .iter()
        .flat_map(|s| &s.pages)
        .flat_map(|p| crate::onenote::attached(&p.blocks))
        .filter(|(_, a)| crate::onenote_write::attached_file(a).is_none())
        .count()
}

/// Saves sections as a new vault in the folder `path`, which must not exist
/// or be empty. Returns it.
pub fn save_vault(path: &Path, sections: &[Section]) -> Result<PathBuf> {
    let dir = crate::onenote_write::new_folder(path.to_path_buf())?;
    std::fs::create_dir_all(dir.join(".obsidian")).map_err(|e| e.to_string())?;
    crate::files::write_new(
        &dir.join(".obsidian/app.json"),
        b"{\n  \"attachmentFolderPath\": \"attachments\"\n}\n",
    )?;
    // The first section's notes go at the top of the vault when it is named
    // after the vault, as when the vault was opened from here.
    for (i, s) in sections.iter().enumerate() {
        let folder = s
            .name
            .split(" › ")
            .map(safe_name)
            .fold(PathBuf::new(), |p, part| p.join(part));
        let target = if i == 0 && s.name.split(" › ").count() == 1 && dir.file_name().is_some_and(|n| n.to_string_lossy() == s.name) {
            dir.clone()
        } else {
            dir.join(folder)
        };
        std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        let mut used = std::collections::HashSet::new();
        for page in &s.pages {
            let base = safe_name(&page_title(page));
            let mut name = format!("{base}.md");
            let mut n = 2;
            while !used.insert(name.to_lowercase()) || target.join(&name).exists() {
                name = format!("{base} {n}.md");
                n += 1;
            }
            let note = Note {
                path: target.join(&name),
                ..Default::default()
            };
            let text = write_note(&page.blocks, &note, &dir)?;
            crate::files::write_new(&note.path, text.as_bytes())?;
        }
    }
    Ok(dir)
}

/// A page's title: its title line if edited, otherwise its name.
fn page_title(page: &Page) -> String {
    match page.blocks.first() {
        Some(Block::Para(p)) if p.runs.first().is_some_and(|(f, _)| f.size == 400 && f.face == "Calibri Light") => {
            let t: String = p.runs.iter().map(|r| r.1.as_str()).collect();
            if t.trim().is_empty() { page.title.clone() } else { t.trim().to_owned() }
        }
        _ => page.title.clone(),
    }
}
