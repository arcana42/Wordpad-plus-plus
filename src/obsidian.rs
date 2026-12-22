//! Obsidian vaults: a folder of Markdown notes with an .obsidian folder.
//!
//! A vault opens like a OneNote notebook. Its top folder and each subfolder
//! with notes become section tabs ("Folder › Subfolder"), and the notes in
//! them become page tabs. Markdown is read with pulldown-cmark, including
//! Obsidian's [[wiki links]] and ![[embedded pictures]]. Saving writes back
//! only the notes that changed, keeping each note's front matter, and reuses
//! the vault's picture files for pictures that were already there.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use md5::Digest;
use pulldown_cmark::{Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};

use crate::edit::{BOLD, ITALIC, STRIKE, SUBSCRIPT, SUPERSCRIPT};
use crate::files::Result;
use crate::odt::{Block, Font, Paragraph, Table};
use crate::onenote::{Page, Section};

/// Where a page came from in its vault, to save it back.
#[derive(Debug, Clone, Default)]
pub struct Note {
    pub path: PathBuf,
    /// YAML front matter, without its --- lines.
    pub front: Option<String>,
    /// Pictures already in the vault: their hash, and how the note named them.
    pub pictures: HashMap<[u8; 16], String>,
}

/// How a task list item's box shows in the editor.
const TASK_DONE: &str = "\u{2611} ";
const TASK_OPEN: &str = "\u{2610} ";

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
    Note { path, front: None, pictures: HashMap::new() }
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
}

/// Opens `path` as a vault if it is one, or a note inside one. Returns
/// None for other files.
pub fn open(path: &Path) -> Option<Result<Opened>> {
    // A folder opens only as a vault.
    if path.is_dir() && !is_vault_path(path) {
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        return Some(Err(format!(
            "\u{201c}{name}\u{201d} is a folder, not an Obsidian vault. Open a note (.md) in a vault, or a vault's folder (the one that holds its .obsidian folder)."
        )));
    }
    let root = if is_vault_path(path) {
        path.to_path_buf()
    } else if path.is_file() && is_markdown(path) {
        vault_of(path)?
    } else {
        return None;
    };
    Some(open_vault(&root).map(|(sections, notes)| {
        let focus = notes
            .iter()
            .enumerate()
            .find_map(|(s, list)| list.iter().position(|n| n.path == path).map(|p| (s, p)))
            .unwrap_or((0, 0));
        Opened { root, sections, notes, focus }
    }))
}

/// Reads a vault: sections of pages, with where each page came from. The
/// note `focus` is shown first, when given.
pub fn open_vault(root: &Path) -> Result<(Vec<Section>, Vec<Vec<Note>>)> {
    let index = file_index(root);
    let mut sections = vec![];
    let mut notes = vec![];
    let mut budget = 5000;
    walk(root, root, "", &index, &mut sections, &mut notes, &mut budget, 0)?;
    if sections.is_empty() {
        return Err("This Obsidian vault has no notes (.md files).".into());
    }
    Ok((sections, notes))
}

#[allow(clippy::too_many_arguments)]
fn walk(
    root: &Path,
    dir: &Path,
    group: &str,
    index: &HashMap<String, PathBuf>,
    sections: &mut Vec<Section>,
    notes: &mut Vec<Vec<Note>>,
    budget: &mut usize,
    depth: usize,
) -> Result<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| !p.file_name().is_some_and(|n| hidden(&n.to_string_lossy())))
        .collect();
    entries.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let name = if group.is_empty() {
        dir.file_name().map_or_else(|| "Vault".into(), |n| n.to_string_lossy().into_owned())
    } else {
        group.to_owned()
    };
    let mut pages = vec![];
    let mut section_notes = vec![];
    for p in entries.iter().filter(|p| p.is_file() && is_markdown(p)) {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let text = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        let text = String::from_utf8_lossy(&text);
        let (blocks, note) = read_note(&text, p, root, index);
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
        pages.push(Page { title, level: 1, blocks: all });
        section_notes.push(note);
    }
    if !pages.is_empty() {
        sections.push(Section { name: name.clone(), color: None, pages });
        notes.push(section_notes);
    }
    if depth < 12 {
        for p in entries.iter().filter(|p| p.is_dir()) {
            let child = p.file_name().unwrap().to_string_lossy().into_owned();
            let group = if group.is_empty() && depth == 0 { child } else { format!("{name} › {child}") };
            walk(root, p, &group, index, sections, notes, budget, depth + 1)?;
        }
    }
    Ok(())
}

fn is_markdown(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

/// Every file in the vault by lower-case name, for ![[name]] embeds.
fn file_index(root: &Path) -> HashMap<String, PathBuf> {
    let mut index = HashMap::new();
    let mut stack = vec![root.to_path_buf()];
    let mut budget = 20000;
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if hidden(&name) {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if budget > 0 {
                budget -= 1;
                index.entry(name.to_lowercase()).or_insert(p);
            }
        }
    }
    index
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
const CODE: &str = "Consolas";
const CODE_BACK: u32 = 0xF2F2F2;
const QUOTE: i32 = 720;

fn body_font() -> Font {
    Font {
        face: "Calibri".into(),
        size: BODY,
        ..Default::default()
    }
}

/// Reads one note's Markdown into blocks.
pub fn read_note(text: &str, path: &Path, root: &Path, index: &HashMap<String, PathBuf>) -> (Vec<Block>, Note) {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_WIKILINKS;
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
        front: None,
        in_front: false,
        note_dir: path.parent().unwrap_or(root).to_path_buf(),
        root: root.to_path_buf(),
        index,
        pictures: HashMap::new(),
    };
    for event in Parser::new_ext(text, options) {
        r.event(event);
    }
    r.flush();
    let note = Note {
        path: path.to_path_buf(),
        front: r.front.take(),
        pictures: std::mem::take(&mut r.pictures),
    };
    (r.blocks, note)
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
    front: Option<String>,
    in_front: bool,
    note_dir: PathBuf,
    root: PathBuf,
    index: &'a HashMap<String, PathBuf>,
    pictures: HashMap<[u8; 16], String>,
}

impl Reader<'_> {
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
                p.layout.first = -360;
            }
            self.para = Some(p);
        }
    }
    fn text(&mut self, t: &str) {
        if self.in_front {
            self.front.get_or_insert_with(String::new).push_str(t);
            return;
        }
        if self.in_image {
            return;
        }
        self.start_para();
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
                None => self.blocks.push(Block::Para(p)),
            }
        }
    }
    fn picture(&mut self, dest: &str, wiki: bool) {
        let name = dest.split('|').next().unwrap_or(dest).trim();
        let decoded = percent_decode(name);
        let found = if wiki {
            let base = Path::new(&decoded).file_name().map(|n| n.to_string_lossy().to_lowercase());
            base.and_then(|b| self.index.get(&b).cloned())
                .or_else(|| Some(self.root.join(&decoded)).filter(|p| p.is_file()))
        } else {
            [self.note_dir.join(&decoded), self.root.join(&decoded)]
                .into_iter()
                .find(|p| p.is_file())
        };
        let picture = found
            .and_then(|p| crate::files::read(&p).ok())
            .filter(|d| crate::layout::insertable(d))
            .and_then(|d| {
                let hash: [u8; 16] = md5::Md5::digest(&d).into();
                crate::pages::picture(d, false).ok().map(|p| (hash, p))
            });
        match picture {
            Some((hash, pic)) => {
                let link = if wiki { format!("![[{name}]]") } else { format!("![]({name})") };
                self.pictures.insert(hash, link);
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
            None => {
                self.in_image = false;
                self.text(&if wiki { format!("![[{dest}]]") } else { format!("![]({dest})") });
            }
        }
    }
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => match tag {
                Tag::MetadataBlock(_) => self.in_front = true,
                Tag::Paragraph => self.start_para(),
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
                    if let Some(p) = self.para.as_mut() {
                        p.layout.before = 120;
                    }
                }
                Tag::BlockQuote(_) => {
                    self.flush();
                    self.quote += QUOTE;
                }
                Tag::CodeBlock(_) => {
                    self.flush();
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
                    let (ordered, next) = *self.lists.last().unwrap_or(&(false, 1));
                    let p = self.para.as_mut().unwrap();
                    p.layout.list = if ordered { 2 } else { 1 };
                    if ordered && next > 1 {
                        p.layout.list_start = next.min(u16::MAX as u64) as u16;
                    }
                    if let Some(l) = self.lists.last_mut() {
                        l.1 += 1;
                    }
                }
                Tag::Table(_) => {
                    self.flush();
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
                Tag::Emphasis => self.push_font(|f| f.effects |= ITALIC),
                Tag::Strong => self.push_font(|f| f.effects |= BOLD),
                Tag::Strikethrough => self.push_font(|f| f.effects |= STRIKE),
                Tag::Superscript => self.push_font(|f| f.effects |= SUPERSCRIPT),
                Tag::Subscript => self.push_font(|f| f.effects |= SUBSCRIPT),
                Tag::Link { link_type, dest_url, .. } => {
                    let target = match link_type {
                        LinkType::WikiLink { .. } => format!("wiki:{dest_url}"),
                        _ => dest_url.to_string(),
                    };
                    self.push_font(|f| f.link = Some(target));
                }
                Tag::Image { link_type, dest_url, .. } => {
                    self.in_image = true;
                    self.picture(&dest_url, matches!(link_type, LinkType::WikiLink { .. }));
                }
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::MetadataBlock(_) => self.in_front = false,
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
                        self.blocks.push(Block::Table(t));
                    }
                }
                TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Superscript
                | TagEnd::Subscript
                | TagEnd::Link => {
                    self.fonts.pop();
                }
                TagEnd::Image => self.in_image = false,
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
            Event::Html(t) | Event::InlineHtml(t) => self.text(t.trim_end_matches('\n')),
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.text("\u{000b}"),
            Event::Rule => {
                self.flush();
                let mut p = Paragraph::default();
                p.layout.rule = 2;
                self.blocks.push(Block::Para(p));
            }
            // A task shows as a ticked or empty box; saving writes it back
            // as "[x]" or "[ ]".
            Event::TaskListMarker(done) => self.text(if done { TASK_DONE } else { TASK_OPEN }),
            Event::FootnoteReference(t) => self.text(&format!("[^{t}]")),
            Event::InlineMath(t) => self.text(&format!("${t}$")),
            Event::DisplayMath(t) => self.text(&format!("$${t}$$")),
        }
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ----- Writing Markdown ----------------------------------------------------

/// Where new pictures go: the vault's attachment folder if one is set,
/// otherwise beside the note.
fn attachment_folder(root: &Path, note_dir: &Path) -> PathBuf {
    let setting = std::fs::read_to_string(root.join(".obsidian/app.json"))
        .ok()
        .and_then(|s| {
            let at = s.find("\"attachmentFolderPath\"")?;
            let rest = &s[at + 22..];
            let start = rest.find('"')? + 1;
            let end = rest[start..].find('"')? + start;
            Some(rest[start..end].to_owned())
        })
        .unwrap_or_default();
    if setting.is_empty() || setting == "/" {
        root.to_path_buf()
    } else if let Some(rel) = setting.strip_prefix("./") {
        note_dir.join(rel)
    } else {
        root.join(setting)
    }
}

/// Writes a page as Markdown. New pictures are saved as files in the vault.
pub fn write_note(blocks: &[Block], note: &Note, root: &Path) -> Result<String> {
    let mut out = String::new();
    if let Some(front) = &note.front {
        out.push_str("---\n");
        out.push_str(front);
        if !front.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("---\n");
    }
    let note_dir = note.path.parent().unwrap_or(root).to_path_buf();
    let mut w = Writer {
        out: String::new(),
        root: root.to_path_buf(),
        note_dir,
        pictures: &note.pictures,
        previous: Kind::None,
    };
    let body = strip_title(blocks);
    // Pictures placed freely on the title lines stay, at the top.
    let mut placed = Paragraph::default();
    for b in &blocks[..blocks.len() - body.len()] {
        if let Block::Para(p) = b {
            placed.extra.images.extend(p.extra.images.iter().filter(|p| p.at.is_some()).cloned());
        }
    }
    if !placed.extra.images.is_empty() {
        w.block(&Block::Para(placed))?;
    }
    for b in body {
        w.block(b)?;
    }
    w.close_code();
    out.push_str(w.out.trim_start_matches('\n'));
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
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

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    None,
    Text,
    List,
    Code,
    Quote,
}

struct Writer<'a> {
    out: String,
    root: PathBuf,
    note_dir: PathBuf,
    pictures: &'a HashMap<[u8; 16], String>,
    previous: Kind,
}

impl Writer<'_> {
    fn separate(&mut self, kind: Kind) {
        let joined = matches!((self.previous, kind), (Kind::List, Kind::List) | (Kind::Code, Kind::Code) | (Kind::Quote, Kind::Quote));
        if self.previous != Kind::None && !joined {
            self.out.push('\n');
        }
        self.previous = kind;
    }
    fn block(&mut self, b: &Block) -> Result<()> {
        match b {
            Block::Table(t) => {
                self.separate(Kind::Text);
                self.table(t);
            }
            Block::Para(p) => self.paragraph(p)?,
        }
        Ok(())
    }
    /// A paragraph: its pictures, its text, then pictures placed after the text.
    fn paragraph(&mut self, p: &Paragraph) -> Result<()> {
        self.pictures_of(p, false)?;
        self.paragraph_text(p)?;
        self.pictures_of(p, true)
    }
    fn pictures_of(&mut self, p: &Paragraph, trailing: bool) -> Result<()> {
        for (i, pic) in p.extra.images.iter().enumerate() {
            if crate::layout::trails(p, i) != trailing {
                continue;
            }
            let link = self.picture_link(pic)?;
            self.separate(Kind::Text);
            self.out.push_str(&link);
            self.out.push('\n');
        }
        Ok(())
    }
    fn paragraph_text(&mut self, p: &Paragraph) -> Result<()> {
        if let Some(t) = &p.extra.nested {
            self.separate(Kind::Text);
            self.table(t);
        }
        let text: String = p.runs.iter().map(|r| r.1.as_str()).collect();
        if text.trim().is_empty() {
            if p.layout.rule != 0 {
                self.separate(Kind::Text);
                self.out.push_str("---\n");
            }
            return Ok(());
        }
        let code = p.runs.iter().all(|(f, t)| f.face == CODE || t.trim().is_empty());
        if code && p.layout.list == 0 {
            if self.previous != Kind::Code {
                self.separate(Kind::Code);
                self.out.push_str("```\n");
            }
            self.out.push_str(&text.replace('\u{000b}', "\n"));
            self.out.push('\n');
            self.previous = Kind::Code;
            return Ok(());
        }
        self.close_code();
        if p.layout.list > 0 {
            self.separate(Kind::List);
            let depth = ((p.layout.left - 360).max(0) / 360) as usize;
            self.out.push_str(&"    ".repeat(depth));
            if p.layout.list == 1 {
                self.out.push_str("- ");
            } else {
                self.out.push_str(&format!("{}. ", p.layout.list_start.max(1)));
            }
            let mut runs = p.runs.clone();
            if let Some(first) = runs.iter_mut().find(|r| !r.1.is_empty()) {
                for (shown, task) in [(TASK_DONE, "[x] "), (TASK_OPEN, "[ ] ")] {
                    if let Some(rest) = first.1.strip_prefix(shown) {
                        self.out.push_str(task);
                        first.1 = rest.to_owned();
                        break;
                    }
                }
            }
            self.inline(&runs, false);
            self.out.push('\n');
            return Ok(());
        }
        if p.layout.left > 0 {
            self.separate(Kind::Quote);
            let depth = (p.layout.left / QUOTE).max(1) as usize;
            self.out.push_str(&"> ".repeat(depth));
            self.inline(&p.runs, false);
            self.out.push('\n');
            return Ok(());
        }
        self.separate(Kind::Text);
        if let Some(level) = heading(p) {
            self.out.push_str(&"#".repeat(level));
            self.out.push(' ');
            self.inline(&p.runs, true);
        } else {
            self.inline(&p.runs, false);
        }
        self.out.push('\n');
        Ok(())
    }
    fn close_code(&mut self) {
        if self.previous == Kind::Code {
            self.out.push_str("```\n");
            self.previous = Kind::Text;
        }
    }
    fn picture_link(&mut self, pic: &crate::layout::Picture) -> Result<String> {
        self.close_code();
        // A JPEG XL picture is saved as its original file.
        let data = pic.stored();
        let hash: [u8; 16] = md5::Md5::digest(data).into();
        if let Some(link) = self.pictures.get(&hash) {
            return Ok(link.clone());
        }
        // A new picture: save it, Obsidian style.
        let ext = match () {
            _ if pic.original.is_some() => "jxl",
            _ if pic.data.starts_with(b"\x89PNG") => "png",
            _ if pic.data.starts_with(&[0xFF, 0xD8]) => "jpg",
            _ if pic.data.starts_with(b"GIF8") => "gif",
            _ => "bmp",
        };
        let folder = attachment_folder(&self.root, &self.note_dir);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let stamp = timestamp();
        let mut name = format!("Pasted image {stamp}.{ext}");
        let mut n = 1;
        while folder.join(&name).exists() {
            if std::fs::read(folder.join(&name)).is_ok_and(|d| d == data) {
                break;
            }
            n += 1;
            name = format!("Pasted image {stamp} {n}.{ext}");
        }
        crate::files::write_bytes(&folder.join(&name), data)?;
        Ok(format!("![[{name}]]"))
    }
    fn table(&mut self, t: &Table) {
        self.close_code();
        let columns = t.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        for (i, row) in t.rows.iter().enumerate() {
            self.out.push('|');
            for c in 0..columns {
                let mut cell = String::new();
                if let Some(paragraphs) = row.get(c) {
                    let mut parts = vec![];
                    for p in paragraphs {
                        let mut w = Writer {
                            out: String::new(),
                            root: self.root.clone(),
                            note_dir: self.note_dir.clone(),
                            pictures: self.pictures,
                            previous: Kind::None,
                        };
                        // The header row's bold is the table's, not the text's.
                        let runs: Vec<(Font, String)> = p
                            .runs
                            .iter()
                            .map(|(f, t)| {
                                let mut f = f.clone();
                                if i == 0 {
                                    f.effects &= !BOLD;
                                }
                                (f, t.clone())
                            })
                            .collect();
                        w.inline(&runs, false);
                        if !w.out.trim().is_empty() {
                            parts.push(w.out.trim().replace('\n', "<br>"));
                        }
                    }
                    cell = parts.join("<br>");
                }
                self.out.push(' ');
                self.out.push_str(&cell.replace('|', "\\|"));
                self.out.push_str(" |");
            }
            self.out.push('\n');
            if i == 0 {
                self.out.push('|');
                for _ in 0..columns {
                    self.out.push_str(" --- |");
                }
                self.out.push('\n');
            }
        }
        self.previous = Kind::Text;
    }
    /// Text with Markdown emphasis, code, links and wiki links.
    fn inline(&mut self, runs: &[(Font, String)], heading: bool) {
        let mut i = 0;
        while i < runs.len() {
            let (f, t) = &runs[i];
            if f.attachment.is_some() {
                i += 1;
                continue;
            }
            // Group runs with the same link.
            if let Some(link) = &f.link {
                let mut inner = String::new();
                let mut j = i;
                while j < runs.len() && runs[j].0.link.as_ref() == Some(link) {
                    inner.push_str(&styled(&runs[j].0, &runs[j].1, heading));
                    j += 1;
                }
                let label: String = runs[i..j].iter().map(|r| r.1.as_str()).collect();
                if let Some(target) = link.strip_prefix("wiki:") {
                    if label == target {
                        self.out.push_str(&format!("[[{target}]]"));
                    } else {
                        self.out.push_str(&format!("[[{target}|{label}]]"));
                    }
                } else {
                    self.out.push_str(&format!("[{inner}]({})", link.replace(' ', "%20").replace(')', "%29")));
                }
                i = j;
                continue;
            }
            self.out.push_str(&styled(f, t, heading));
            i += 1;
        }
    }
}

/// A run with its emphasis. Spaces stay outside the markers, which
/// Markdown needs.
fn styled(f: &Font, t: &str, heading: bool) -> String {
    let t = t.replace('\u{000b}', "  \n");
    if t.trim().is_empty() {
        return t;
    }
    let lead = &t[..t.len() - t.trim_start().len()];
    let trail = &t[t.trim_end().len()..];
    let core = t.trim();
    if f.face == CODE {
        let ticks = if core.contains('`') { "``" } else { "`" };
        return format!("{lead}{ticks}{core}{ticks}{trail}");
    }
    let mut s = escape(core);
    if f.effects & STRIKE != 0 {
        s = format!("~~{s}~~");
    }
    if f.effects & ITALIC != 0 {
        s = format!("*{s}*");
    }
    if f.effects & BOLD != 0 && !heading {
        s = format!("**{s}**");
    }
    format!("{lead}{s}{trail}")
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '~' | '<' | '>' | '#' | '|') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A heading level from a paragraph whose text is all bold at one of the
/// heading sizes.
fn heading(p: &Paragraph) -> Option<usize> {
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

/// Moves renamed sections' folders and renamed pages' note files in the
/// vault at `root`, so they match their tabs. `sections` are each section's
/// full name and its pages' titles with their notes, whose paths follow.
/// The vault's own folder is never renamed. Returns how many moved.
pub fn apply_renames(root: &Path, sections: &mut [(String, Vec<(String, &mut Note)>)]) -> Result<usize> {
    let mut moved = 0;
    // Folders first, outer ones before inner ones, so each inner folder is
    // found where its outer folder went.
    let mut order: Vec<usize> = (0..sections.len()).collect();
    order.sort_by_key(|&i| sections[i].0.matches(crate::tabs::SEPARATOR).count());
    for i in order {
        let Some(dir) = sections[i].1.first().and_then(|(_, n)| n.path.parent()).map(Path::to_path_buf) else {
            continue;
        };
        if dir == root || !dir.starts_with(root) {
            continue;
        }
        let want = safe_name(crate::tabs::short_name(&sections[i].0));
        if dir.file_name().is_some_and(|n| n.to_string_lossy() == want) {
            continue;
        }
        let target = dir.with_file_name(&want);
        if target.exists() {
            return Err(format!("{} already exists.", target.display()));
        }
        std::fs::rename(&dir, &target).map_err(|e| format!("{}: {e}", dir.display()))?;
        moved += 1;
        for (_, pages) in sections.iter_mut() {
            for (_, note) in pages.iter_mut() {
                if let Ok(rest) = note.path.strip_prefix(&dir) {
                    note.path = target.join(rest);
                }
            }
        }
    }
    for (_, pages) in sections.iter_mut() {
        for (title, note) in pages.iter_mut() {
            let want = format!("{}.md", safe_name(title));
            if note.path.file_name().is_some_and(|n| n.to_string_lossy() == want) {
                continue;
            }
            let target = note.path.with_file_name(&want);
            if target.exists() {
                return Err(format!("{} already exists.", target.display()));
            }
            // A new page's note is not written yet: it is only named anew.
            if note.path.exists() {
                std::fs::rename(&note.path, &target).map_err(|e| format!("{}: {e}", note.path.display()))?;
                moved += 1;
            }
            note.path = target;
        }
    }
    Ok(moved)
}

/// Saves sections as a new vault in a folder named after `path`, which
/// must not exist or be empty. Returns the vault's folder.
pub fn save_vault(path: &Path, sections: &[Section]) -> Result<PathBuf> {
    let dir = crate::onenote_write::notebook_folder(path)?;
    std::fs::create_dir_all(dir.join(".obsidian")).map_err(|e| e.to_string())?;
    crate::files::write_bytes(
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
            crate::files::write_bytes(&note.path, text.as_bytes())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".obsidian")).unwrap();
        std::fs::create_dir_all(root.join("Projects/Old")).unwrap();
        std::fs::write(root.join("Welcome.md"), "---\ntags: [start]\n---\n# Hello\n\nSome **bold**, *italic* and `code`.\nSee [[Plans|the plans]] and [site](https://example.com).\n\n- one\n    - nested\n1. first\n2. second\n\n> quoted\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n\n![[dot.png]]\n\n---\n\n```\nlet x = 1;\nlet y = 2;\n```\n").unwrap();
        std::fs::write(root.join("Projects/Plans.md"), "Plan text\n").unwrap();
        std::fs::write(root.join("Projects/Old/Archive.md"), "Old\n").unwrap();
        std::fs::write(root.join("dot.png"), crate::onenote_write::tests::png()).unwrap();
        dir
    }

    fn texts(blocks: &[Block]) -> Vec<String> {
        blocks
            .iter()
            .filter_map(|b| match b {
                Block::Para(p) => Some(p.runs.iter().map(|r| r.1.as_str()).collect()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn tasks_show_as_boxes_and_save_as_markdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Todo.md");
        let text = "# Todo\n\n- [x] Done thing\n- [ ] Open thing\n- Plain item\n";
        let (blocks, note) = read_note(text, &path, dir.path(), &HashMap::new());
        let t = texts(&blocks);
        assert!(t.iter().any(|x| x == "\u{2611} Done thing"), "{t:?}");
        assert!(t.iter().any(|x| x == "\u{2610} Open thing"), "{t:?}");
        let out = write_note(&blocks, &note, dir.path()).unwrap();
        assert!(out.contains("- [x] Done thing\n- [ ] Open thing\n- Plain item"), "{out}");
    }

    #[test]
    fn opens_a_vault() {
        let dir = vault();
        assert_eq!(vault_of(&dir.path().join("Projects/Plans.md")).as_deref(), Some(dir.path()));
        let (sections, notes) = open_vault(dir.path()).unwrap();
        let names: Vec<&str> = sections.iter().map(|s| s.name.as_str()).collect();
        let root_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(names, [root_name.as_str(), "Projects", "Projects › Old"]);
        let page = &sections[0].pages[0];
        assert_eq!(page.title, "Welcome");
        let t = texts(&page.blocks);
        for want in ["Welcome", "Hello", "Some bold, italic and code. See the plans and site.", "one", "nested", "first", "second", "quoted"] {
            assert!(t.iter().any(|x| x.contains(want)), "{want} missing from {t:?}");
        }
        assert!(page.blocks.iter().any(|b| matches!(b, Block::Table(t) if t.rows.len() == 2)));
        assert!(page.blocks.iter().any(|b| matches!(b, Block::Para(p) if p.extra.images.len() == 1)));
        assert_eq!(notes[0][0].front.as_deref(), Some("tags: [start]\n"));
    }

    #[test]
    fn a_heading_with_the_note_name_is_its_title() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".obsidian")).unwrap();
        std::fs::write(dir.path().join("Ideas.md"), "# Ideas\n\nOne\n").unwrap();
        let (sections, notes) = open_vault(dir.path()).unwrap();
        let page = &sections[0].pages[0];
        assert_eq!(texts(&page.blocks), ["Ideas", "One"], "one title, not two");
        let md = write_note(&page.blocks, &notes[0][0], dir.path()).unwrap();
        assert_eq!(md, "# Ideas\n\nOne\n");
    }

    #[test]
    fn a_picture_after_text_stays_after_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".obsidian")).unwrap();
        std::fs::write(dir.path().join("dot.png"), crate::onenote_write::tests::png()).unwrap();
        std::fs::write(dir.path().join("Note.md"), "Before ![[dot.png]]\n\n![[dot.png]] After\n").unwrap();
        let (sections, notes) = open_vault(dir.path()).unwrap();
        let blocks = &sections[0].pages[0].blocks;
        let paras: Vec<&Paragraph> = blocks.iter().filter_map(|b| match b { Block::Para(p) if !p.extra.images.is_empty() => Some(p), _ => None }).collect();
        assert_eq!(paras.len(), 2);
        assert!(crate::layout::trails(paras[0], 0), "after \"Before\"");
        assert!(!crate::layout::trails(paras[1], 0), "before \"After\"");
        let md = write_note(blocks, &notes[0][0], dir.path()).unwrap();
        let (before, pic, after) = (md.find("Before").unwrap(), md.find("![[dot.png]]").unwrap(), md.find("After").unwrap());
        assert!(before < pic && md.rfind("![[dot.png]]").unwrap() < after, "{md}");
    }

    /// Renamed tabs move folders and notes in the vault when it is saved:
    /// folders inside a renamed folder go with it, and the vault's own
    /// folder stays.
    #[test]
    fn renamed_tabs_move_folders_and_notes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".obsidian")).unwrap();
        std::fs::create_dir_all(root.join("Projects/Old")).unwrap();
        for (file, text) in [("Start.md", "start"), ("Projects/Plan.md", "plan"), ("Projects/Old/Note.md", "note")] {
            std::fs::write(root.join(file), text).unwrap();
        }
        let (sections, mut notes) = open_vault(root).unwrap();
        let mut names: Vec<String> = sections.iter().map(|s| s.name.clone()).collect();
        let projects = names.iter().position(|n| n == "Projects").unwrap();
        crate::tabs::rename_section(&mut names, projects, "Work").unwrap();
        let mut list: Vec<(String, Vec<(String, &mut Note)>)> = sections
            .iter()
            .zip(names)
            .zip(notes.iter_mut())
            .map(|((s, name), notes)| {
                let pages = s
                    .pages
                    .iter()
                    .zip(notes.iter_mut())
                    .map(|(p, n)| (if p.title == "Plan" { "Roadmap".to_string() } else { p.title.clone() }, n))
                    .collect();
                (name, pages)
            })
            .collect();
        // The root section is the vault itself: renaming it moves nothing.
        list[0].0 = "Renamed root".into();
        assert_eq!(apply_renames(root, &mut list).unwrap(), 2);
        assert_eq!(std::fs::read_to_string(root.join("Work/Roadmap.md")).unwrap(), "plan");
        assert_eq!(std::fs::read_to_string(root.join("Work/Old/Note.md")).unwrap(), "note");
        assert!(root.join("Start.md").is_file() && !root.join("Projects").exists());
        // The notes now point where their files are.
        let paths: Vec<PathBuf> = list.iter().flat_map(|(_, p)| p.iter().map(|(_, n)| n.path.clone())).collect();
        assert!(paths.iter().all(|p| p.is_file()), "{paths:?}");
        // Saving again moves nothing more.
        assert_eq!(apply_renames(root, &mut list).unwrap(), 0);
    }

    #[test]
    fn new_pages_get_note_files_named_after_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Projects")).unwrap();
        std::fs::write(root.join("Projects/Plan.md"), "plan").unwrap();
        std::fs::write(root.join("Projects/Untitled page.md"), "taken").unwrap();
        let mut plan = Note { path: root.join("Projects/Plan.md"), front: None, pictures: HashMap::new() };
        // A file of that name is there already, so the new note gets another.
        let mut fresh = new_note(&root.join("Projects"), "Untitled page");
        assert_eq!(fresh.path, root.join("Projects/Untitled page 2.md"));
        assert!(!fresh.path.exists());
        // Renamed before the first save, it moves with its folder and takes
        // its title as its name, without a file to move.
        let mut list = vec![(
            "Work".to_owned(),
            vec![("Plan".to_owned(), &mut plan), ("Budget".to_owned(), &mut fresh)],
        )];
        assert_eq!(apply_renames(root, &mut list).unwrap(), 1);
        assert_eq!(fresh.path, root.join("Work/Budget.md"));
        assert!(plan.path.is_file());
    }

    #[test]
    fn a_plain_folder_is_not_a_vault() {
        let dir = tempfile::tempdir().unwrap();
        let err = open(dir.path()).unwrap().err().unwrap();
        assert!(err.contains("is a folder, not an Obsidian vault"), "{err}");
    }

    #[test]
    fn writes_notes_back() {
        let dir = vault();
        let (sections, notes) = open_vault(dir.path()).unwrap();
        let md = write_note(&sections[0].pages[0].blocks, &notes[0][0], dir.path()).unwrap();
        for want in ["---\ntags: [start]\n---\n", "# Hello", "**bold**", "*italic*", "`code`", "[[Plans|the plans]]", "[site](https://example.com)", "- one", "    - nested", "> quoted", "| A | B |", "![[dot.png]]", "\n---\n", "```\nlet x = 1;\nlet y = 2;\n```"] {
            assert!(md.contains(want), "{want:?} missing from:\n{md}");
        }
        assert!(!md.contains("Welcome"), "the title line is the file name");
        // Reading it again gives the same text.
        let index = file_index(dir.path());
        let (again, _) = read_note(&md, &notes[0][0].path, dir.path(), &index);
        assert_eq!(texts(&again), texts(&sections[0].pages[0].blocks[1..]));
    }

    #[test]
    fn saves_a_new_vault_with_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = Paragraph::default();
        p.extra.images.push(crate::pages::picture(crate::onenote_write::tests::png(), false).unwrap());
        let mut t = Paragraph::default();
        t.runs.push((Font::default(), "Text".into()));
        let sections = vec![Section {
            name: "Work › Team".into(),
            color: None,
            pages: vec![Page { title: "Meeting".into(), level: 1, blocks: vec![title_block("Meeting"), Block::Para(t), Block::Para(p)] }],
        }];
        let root = save_vault(&dir.path().join("Notes"), &sections).unwrap();
        assert!(root.join(".obsidian").is_dir());
        let md = std::fs::read_to_string(root.join("Work/Team/Meeting.md")).unwrap();
        assert!(md.starts_with("Text\n") && md.contains("![[Pasted image "), "{md}");
        let (back, _) = open_vault(&root).unwrap();
        let page = &back.iter().find(|s| s.name == "Work › Team").unwrap().pages[0];
        assert!(page.blocks.iter().any(|b| matches!(b, Block::Para(p) if p.extra.images.len() == 1)));
    }
}
