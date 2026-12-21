//! OneNote section (.one) import.
//!
//! A section holds pages. Each page becomes its own document, shown on a tab
//! in place of the ruler. The page title and date come first, then the
//! page's outlines, pictures, drawings and attached files in reading order.
//! Text formatting, lists, indents, links and tables are kept. Ink drawings
//! and handwriting become pictures.

use std::io::Read;

#[path = "cabinet.rs"]
mod cabinet;
use std::sync::Arc;

use onenote_parser::contents::{Content, EmbeddedFile, Image, Ink, OutlineElement, OutlineItem, RichText};
use onenote_parser::page::{Page as OnePage, PageContent};
use onenote_parser::property::common::ColorRef;
use onenote_parser::Parser;

use crate::files::Result;
use crate::layout::{self, Extra};
use crate::edit::{BOLD, ITALIC, STRIKE, SUBSCRIPT, SUPERSCRIPT, UNDERLINE};
use crate::odt::{Attachment, Block, Font, Layout, Paragraph, Table};
#[cfg(target_os = "linux")]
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

#[cfg(test)]
pub fn is_onenote(data: &[u8]) -> bool {
    data.starts_with(&SECTION) || data.starts_with(&TOC)
}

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

/// Reads a OneNote section file (.one) as a notebook with one section.
#[cfg(test)]
pub fn import(data: &[u8], name: &str) -> Result<Vec<Section>> {
    let data = data.to_vec();
    let file = name.to_owned();
    let section = guarded("OneNote section", move || {
        Parser::new().parse_section_buffer(&data, file.as_str().into())
    })?;
    let title = std::path::Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| section.display_name().to_owned());
    Ok(vec![convert_section(&section, title)])
}

/// OneNote files: sections, notebook tables of contents and packages.
pub fn is_path(path: &std::path::Path) -> bool {
    matches!(crate::files::extension(path).as_str(), "one" | "onetoc2" | "onepkg")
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
pub fn open(path: &std::path::Path) -> Option<Result<Vec<Section>>> {
    let ext = crate::files::extension(path);
    let mut head = [0; 16];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .unwrap_or(0);
    let head = &head[..n];
    if ext == "onetoc2" || ext == "onepkg" || head.starts_with(&TOC) {
        Some(import_notebook(path))
    } else if ext == "one" || head.starts_with(&SECTION) {
        Some(import_section(path))
    } else {
        None
    }
}

/// Reads a notebook from the bytes of a OneNote package, unpacking it into
/// a temporary folder in `dir`.
pub fn import_package_bytes(bytes: &[u8], dir: &std::path::Path) -> Result<Vec<Section>> {
    if let Some(unpacked) = unpack(bytes, dir)? {
        return notebook_sections(&unpacked.1, true);
    }
    // A cabinet the one-pass reader leaves alone: let the parser read it.
    let mut file = tempfile::Builder::new()
        .suffix(".onepkg")
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut file, bytes).map_err(|e| e.to_string())?;
    import_notebook(file.path())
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
pub fn import_section(path: &std::path::Path) -> Result<Vec<Section>> {
    let text = path
        .to_str()
        .ok_or("The section's path contains characters that cannot be read.")?
        .to_owned();
    let section = guarded("OneNote section", move || {
        Parser::new().parse_section(text.as_str().into())
    })?;
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| section.display_name().to_owned());
    Ok(vec![convert_section(&section, name)])
}

/// Reads a notebook: its table of contents (.onetoc2) with the section files
/// beside it, or a OneNote package (.onepkg), which holds both.
pub fn import_notebook(path: &std::path::Path) -> Result<Vec<Section>> {
    let package = crate::files::extension(path) == "onepkg"
        || std::fs::File::open(path)
            .and_then(|mut f| {
                let mut magic = [0; 4];
                f.read_exact(&mut magic).map(|_| magic == *b"MSCF")
            })
            .unwrap_or(false);
    if !package {
        return notebook_sections(path, false);
    }
    if std::fs::metadata(path).map_or(0, |m| m.len()) > PACKAGE_LIMIT {
        return Err("This OneNote package is larger than 1 GiB and cannot be opened.".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    // Unpacked in one pass; the folder is removed once the sections are read.
    if let Some(unpacked) = unpack(&bytes, &std::env::temp_dir())? {
        return notebook_sections(&unpacked.1, true);
    }
    let text = path
        .to_str()
        .ok_or("The notebook's path contains characters that cannot be read.")?
        .to_owned();
    let notebook = guarded("OneNote package", move || Parser::new().parse_package(text.as_str().into()))?;
    finish_notebook(&notebook, path, true)
}

/// Reads the notebook whose table of contents is `toc`. `package` says it
/// was unpacked from a OneNote package, for the messages.
fn notebook_sections(toc: &std::path::Path, package: bool) -> Result<Vec<Section>> {
    let text = toc
        .to_str()
        .ok_or("The notebook's path contains characters that cannot be read.")?
        .to_owned();
    let notebook = guarded(if package { "OneNote package" } else { "OneNote notebook" }, move || {
        Parser::new().parse_notebook(text.as_str().into())
    })?;
    finish_notebook(&notebook, toc, package)
}

fn finish_notebook(notebook: &onenote_parser::notebook::Notebook, toc: &std::path::Path, package: bool) -> Result<Vec<Section>> {
    let mut sections = Vec::new();
    flatten(notebook.entries(), "", &mut sections);
    if sections.is_empty() && !package {
        // The table of contents names no section that is here, as happens
        // with partly synced notebooks: read the section files in its folder.
        if let Some(dir) = toc.parent() {
            let mut budget = 500;
            folder(dir, "", 0, &mut budget, &mut sections);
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
fn folder(dir: &std::path::Path, group: &str, depth: usize, budget: &mut usize, out: &mut Vec<Section>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    // Sections first, then section groups, as OneNote lists them.
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort_by_key(|p| (p.is_dir(), p.clone()));
    for p in paths {
        if *budget == 0 {
            return;
        }
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let label = |n: &str| if group.is_empty() { n.to_owned() } else { format!("{group} › {n}") };
        if p.is_dir() {
            if depth < 8 && name != "OneNote_RecycleBin" {
                folder(&p, &label(&name), depth + 1, budget, out);
            }
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("one")) {
            *budget -= 1;
            if let Ok(mut s) = import_section(&p) {
                for mut section in s.drain(..) {
                    section.name = label(&section.name);
                    out.push(section);
                }
            }
        }
    }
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
        pages: vec![Page { title: title.into(), level: 1, blocks }],
    }]
}

fn convert_page(page: &OnePage) -> Page {
    let title = page
        .title_text()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Untitled page".into());
    let mut out = page_head(&title, page.created_time().unix_timestamp());
    // OneNote places blocks freely on the page; read them top to bottom.
    // Drawings close together, such as the strokes of handwritten words,
    // become one picture.
    enum Item<'a> {
        Content(&'a PageContent),
        Drawing(Vec<&'a Ink>),
    }
    let mut items: Vec<(f32, Item)> = Vec::new();
    let mut inks: Vec<(f32, f32, &Ink)> = Vec::new();
    for c in page.contents() {
        match c {
            PageContent::Ink(ink) => {
                let mut v = Vec::new();
                strokes(ink, 0., 0., &mut v);
                let ys = v.iter().flat_map(|s| s.points.iter().map(|p| p.1));
                let (top, bottom) = ys.fold((f32::MAX, f32::MIN), |(a, b), y| (a.min(y), b.max(y)));
                if top <= bottom {
                    inks.push((top, bottom, ink));
                }
            }
            _ => items.push((position(c), Item::Content(c))),
        }
    }
    inks.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut group: Option<(f32, f32, Vec<&Ink>)> = None;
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
                if let Some(p) = drawing(&list) {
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
                            Some(above) => above.extra.images.push(pic),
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
            Content::Table(t) => out.push(Block::Table(table(t))),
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
    let mut layout = Layout {
        align: match t.paragraph_alignment() {
            onenote_parser::property::rich_text::ParagraphAlignment::Center => 2,
            onenote_parser::property::rich_text::ParagraphAlignment::Right => 3,
            _ => 1,
        },
        ..Default::default()
    };
    // Spacing is in half-inch units: 720 twips.
    layout.before = (t.paragraph_space_before() * 720.).round().clamp(0., 7200.) as i32;
    layout.after = (t.paragraph_space_after() * 720.).round().clamp(0., 7200.) as i32;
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
                .replace(['\r', '\n'], "\u{000b}");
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
    Paragraph {
        extra: Extra::default(),
        layout,
        runs,
    }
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

fn attachment(f: &EmbeddedFile) -> Paragraph {
    let name = f.filename().to_owned();
    let mut raw = Vec::new();
    let _ = f.read().take(16 << 20).read_to_end(&mut raw);
    let mut p = Paragraph::default();
    let mut font = Font::default();
    if let Ok(data) = package::compound(&package::native(&name, &raw)) {
        font.attachment = Some(Arc::new(Attachment {
            class: "Package".into(),
            data,
        }));
    }
    p.runs.push((font, format!("[{name}]")));
    p
}

/// Local time: year, month, day, weekday (0 = Sunday), hour, minute.
#[cfg(target_os = "linux")]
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

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<std::path::PathBuf> {
        let Some(dir) = std::env::var_os("WORDPADPP_ONENOTE") else {
            return vec![];
        };
        let mut v: Vec<_> = walk(std::path::Path::new(&dir));
        v.sort();
        v
    }
    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else if p.extension().is_some_and(|e| e == "one" || e == "onetoc2" || e == "onepkg") {
                out.push(p);
            }
        }
        out
    }

    #[test]
    fn detects_sections() {
        let mut data = SECTION.to_vec();
        data.extend([0; 64]);
        assert!(is_onenote(&data));
        assert!(!is_onenote(b"plain text"));
        assert!(import(&TOC, "x.onetoc2").is_err());
        assert!(import_notebook(std::path::Path::new("/nonexistent/Open Notebook.onetoc2")).is_err());
        assert!(import(&data, "broken.one").is_err());
    }

    #[test]
    fn new_notebooks_save_and_reopen() {
        let list = new_notebook();
        assert_eq!((list.len(), list[0].pages.len()), (1, 1));
        assert_eq!(list[0].pages[0].title, "Untitled page");
        let path = std::env::temp_dir().join(format!("wpp-new-{}.one", std::process::id()));
        crate::onenote_write::save_section(&path, &list).unwrap();
        let back = import_section(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].pages.len(), 1);
        assert_eq!(back[0].pages[0].title, "Untitled page");
    }

    /// An ordinary document saved as a OneNote notebook: a folder with the
    /// table of contents and one section file, which opens again, also as a
    /// package.
    #[test]
    fn documents_save_as_onenote_notebooks() {
        let mut p = Paragraph::default();
        p.runs.push((Font::default(), "Body text".into()));
        let list = one_page("Report", "Report", vec![Block::Para(p)]);
        let dir = tempfile::tempdir().unwrap();
        let toc = crate::onenote_write::save_notebook(&dir.path().join("Report.onetoc2"), &list).unwrap();
        assert_eq!(toc, dir.path().join("Report").join("Open Notebook.onetoc2"));
        assert!(dir.path().join("Report").join("Report.one").is_file());
        let text = |sections: &[Section]| -> String {
            sections[0].pages[0]
                .blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Para(p) => Some(p.runs.iter().map(|r| r.1.as_str()).collect::<String>()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("|")
        };
        let back = import_notebook(&toc).unwrap();
        assert_eq!((back.len(), back[0].name.as_str(), back[0].pages[0].title.as_str()), (1, "Report", "Report"));
        assert!(text(&back).contains("Body text"));
        // A package, compressed or not, reads the same through the one-pass
        // reader.
        for bytes in [
            crate::onenote_write::package_bytes(&list).unwrap(),
            crate::onenote_write::draft_package_bytes(&list).unwrap(),
        ] {
            let back = import_package_bytes(&bytes, dir.path()).unwrap();
            assert!(text(&back).contains("Body text"));
        }
        // The temporary folders are gone.
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from("Report")]);
    }

    #[test]
    fn formats_dates_like_onenote() {
        assert_eq!(date_line((2020, 10, 27, 2, 6, 47)), "Tuesday, October 27, 2020   6:47 AM");
        assert_eq!(date_line((2024, 5, 1, 3, 0, 5)), "Wednesday, May 1, 2024   12:05 AM");
        assert_eq!(date_line((2024, 5, 1, 3, 13, 0)), "Wednesday, May 1, 2024   1:00 PM");
    }

    #[test]
    fn pages_save_as_one_document() {
        let page = |t: &str| {
            let mut p = Paragraph::default();
            p.runs.push((Font::default(), t.to_owned()));
            vec![Block::Para(p)]
        };
        let doc = combine(&[page("One"), page("Two"), vec![Block::Table(Table::default())]]);
        let breaks: Vec<bool> = doc
            .iter()
            .map(|b| matches!(b, Block::Para(p) if p.extra.page_before))
            .collect();
        assert_eq!(breaks, [false, true, true, false]);
    }

    #[test]
    fn page_breaks_survive_docx_and_odt() {
        let page = |t: &str| {
            let mut p = Paragraph::default();
            p.runs.push((Font::default(), t.to_owned()));
            vec![Block::Para(p)]
        };
        let doc = combine(&[page("One"), page("Two")]);
        for (data, odt) in [(crate::docx::encode(&doc).unwrap(), false), (crate::odt::encode(&doc).unwrap(), true)] {
            let back = if odt { crate::odt::decode(&data) } else { crate::docx::decode(&data) }.unwrap();
            let two = back
                .iter()
                .find_map(|b| match b {
                    // ODT marks the break as a hard break; pagination treats both alike.
                    Block::Para(p) if p.runs.iter().any(|r| r.1 == "Two") => {
                        Some(p.extra.page_before || p.extra.placement.hard)
                    }
                    _ => None,
                });
            assert_eq!(two, Some(true), "odt={odt}");
        }
    }

    /// Set WORDPADPP_ONENOTE to a folder of .one files to check them all.
    #[test]
    #[ignore = "reads sample sections from WORDPADPP_ONENOTE"]
    fn sample_sections() {
        for path in samples() {
            if path.extension().is_some_and(|e| e != "one") {
                match import_notebook(&path) {
                    Ok(sections) => {
                        println!("NOTEBOOK {} sections | {}", sections.len(), path.display());
                        for s in &sections {
                            println!("   [{}] {} pages, colour {:?}", s.name, s.pages.len(), s.color);
                        }
                    }
                    Err(e) => println!("NOTEBOOK-ERR {e} | {}", path.display()),
                }
                continue;
            }
            let data = std::fs::read(&path).unwrap();
            match import(&data, &path.file_name().unwrap().to_string_lossy()) {
                Ok(sections) => {
                    let pages: Vec<Page> = sections.into_iter().flat_map(|s| s.pages).collect();
                    let words: usize = pages
                        .iter()
                        .flat_map(|p| &p.blocks)
                        .map(|b| match b {
                            Block::Para(p) => p.runs.iter().map(|r| r.1.split_whitespace().count()).sum(),
                            Block::Table(t) => t.rows.len(),
                        })
                        .sum();
                    println!("OK {} pages={} words={} | {}", pages.len(), pages.len(), words, path.display());
                    for p in &pages {
                        println!("   - {} (level {})", p.title, p.level);
                    }
                }
                Err(e) => println!("ERR {e} | {}", path.display()),
            }
        }
    }
}
