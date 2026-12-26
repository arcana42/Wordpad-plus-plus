//! The open notebook, shared by the Windows and Linux versions: its sections
//! and pages, what renaming and adding pages change in them, and reading
//! them for saving. Each version keeps its own editor in a page, and its own
//! `V` beside it.
use crate::{
    crypt::Password,
    drafts,
    files::{self, Result},
    obsidian::{self, Note},
    odt::Text,
    onenote::{self, Origin, Page, Section},
    onenote_write::{self, ChangedPage, Guid, History, Kept, NotSaved, SeenPages},
    tabs,
};
use std::{
    cell::Cell,
    collections::HashSet,
    path::{Path, PathBuf},
};

/// What a page needs from its editor.
pub trait PageEditor: Clone {
    fn changed(&self) -> bool;
    fn set_unchanged(&self);
}

/// What a rename is for: a section's tab, or a page's (section, page).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Renaming {
    Section(usize),
    Page(usize, usize),
}
/// What a rename did.
pub enum Renamed<E> {
    Nothing,
    /// The section is the vault's own folder, which has its name.
    VaultFolder,
    Section,
    /// The page's title was this; an open page's editor has to change it.
    Page(String, Option<E>),
}

/// A section: a tab along the top. Its pages are tabs on the left.
pub struct NoteSection<E, V> {
    pub name: String,
    pub color: Option<u32>,
    pub pages: Vec<NotePage<E, V>>,
    /// The page last shown in this section.
    pub current: usize,
    /// Its name in the notebook on disk.
    was: String,
    /// It has another password, so a page saying that stands in for it.
    pub closed: bool,
    /// The pages it had when it was opened or last saved.
    known: Vec<Guid>,
}
/// A page. Its editor is made when it is first shown.
pub struct NotePage<E, V> {
    pub title: String,
    pub level: i32,
    /// The page as read, or as it was when it was made.
    pub blocks: Text,
    pub editor: Option<E>,
    /// The note file, for a page of an Obsidian vault.
    pub note: Option<Note>,
    /// The title line changed while the page was not open, so a vault saves
    /// the note from its blocks.
    pub retitled: bool,
    /// Which page of its file it is.
    pub origin: Origin,
    /// An earlier version of the page is shown in its place, not saved yet:
    /// the page as it is in its file.
    preview: Option<Box<Page>>,
    /// Its note was written, and its editor doesn't know yet.
    written: Cell<bool>,
    /// The editor has had changes, saved or not: `blocks` is out of date.
    edited: Cell<bool>,
    /// What else this version of Wordpad++ keeps with a page.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub view: V,
}
impl<E: PageEditor, V: Default> NotePage<E, V> {
    fn new(page: Page, note: Option<Note>) -> Self {
        let Page { title, level, blocks, origin } = page;
        Self { title, level, blocks, editor: None, note, retitled: false, origin, preview: None, written: Cell::new(false), edited: Cell::new(false), view: V::default() }
    }
    pub fn changed(&self) -> bool {
        self.preview.is_some() || self.edited_here()
    }
    /// Whether the page was typed in since it was last saved.
    fn edited_here(&self) -> bool {
        self.editor.as_ref().is_some_and(E::changed)
    }
    /// Whether it shows an earlier version that nothing was changed in:
    /// only saving it on purpose puts that version back.
    fn only_previews(&self) -> bool {
        self.preview.is_some() && !self.edited_here()
    }
    /// The page is saved as it is now.
    pub fn set_unchanged(&self) {
        if let Some(e) = &self.editor {
            self.edited.set(self.edited.get() || e.changed());
            e.set_unchanged();
        }
    }
    /// Shows an earlier version in the page's place, not yet saved; `now` is
    /// the page as its file has it. The page needs a new editor.
    pub fn show_version(&mut self, page: Page, now: Page) {
        // Looking from one version to the next goes back to the same page.
        let now = self.preview.take().unwrap_or_else(|| Box::new(now));
        // It takes the place of what the page is changed from.
        let page = Page { origin: Origin { seen: now.origin.seen, ..page.origin }, ..page };
        *self = Self { note: self.note.take(), preview: Some(now), ..Self::new(page, None) };
    }
}

/// The sections of a notebook to show, `focus` being the section and page
/// shown first. `notes` are the vault files of an Obsidian vault's pages.
/// Returns them with the focus, which is the first page if there is no such
/// one; None if there is none at all.
#[allow(clippy::type_complexity)]
pub fn open<E: PageEditor, V: Default>(
    sections: Vec<Section>,
    notes: Option<Vec<Vec<Note>>>,
    focus: (usize, usize),
) -> Option<(Vec<NoteSection<E, V>>, (usize, usize))> {
    let mut notes = notes.unwrap_or_default().into_iter();
    let mut list: Vec<NoteSection<E, V>> = sections
        .into_iter()
        .map(|s| {
            let mut notes = notes.next().unwrap_or_default().into_iter();
            NoteSection {
                was: s.name.clone(),
                closed: onenote::is_closed(&s),
                known: onenote_write::page_ids(&s),
                name: s.name,
                color: s.color,
                current: 0,
                pages: s.pages.into_iter().map(|p| NotePage::new(p, notes.next())).collect(),
            }
        })
        .collect();
    let there = |f: (usize, usize)| list.get(f.0).is_some_and(|s| f.1 < s.pages.len());
    let focus = [focus, (0, 0)].into_iter().find(|f| there(*f))?;
    list[focus.0].current = focus.1;
    Some((list, focus))
}

/// The letters of a page and how many pictures it has.
fn gist(blocks: &Text) -> (String, usize) {
    let (mut text, mut pictures) = (String::new(), 0);
    let _ = crate::layout::each(&mut blocks.clone(), |p, _| {
        text.extend(p.runs.iter().flat_map(|r| r.1.chars()).filter(|c| c.is_alphanumeric()));
        pictures += p.extra.images.len();
        Ok(())
    });
    (text, pictures)
}
/// The sections with each page as it is now; `read` reads a page's editor.
pub fn capture<E: PageEditor, V: Default>(
    list: &[NoteSection<E, V>],
    mut read: impl FnMut(&NotePage<E, V>, &E) -> Result<Text>,
) -> Result<Vec<Section>> {
    let mut out = vec![];
    for s in list {
        let mut pages = vec![];
        for p in &s.pages {
            let mut changed = p.changed();
            if let (true, true, Some(e)) = (s.closed, changed, &p.editor) {
                // Its text only says that the section wasn't opened. Other
                // text can't be saved, which saving tells.
                changed = gist(&read(p, e)?) != gist(&p.blocks);
                if !changed {
                    pages.push(Page { title: p.title.clone(), level: p.level, blocks: p.blocks.clone(), origin: p.origin });
                    continue;
                }
            }
            let blocks = match &p.editor {
                Some(e) if changed || p.edited.get() => read(p, e)?,
                _ => p.blocks.clone(),
            };
            let origin = Origin { clean: p.origin.clean && !p.retitled && !changed, ..p.origin };
            pages.push(Page { title: p.title.clone(), level: p.level, blocks, origin });
        }
        out.push(Section { name: s.name.clone(), color: s.color, pages });
    }
    Ok(out)
}
/// Whether there is something to keep besides earlier versions of pages that
/// are only looked at.
pub fn has_edits<E: PageEditor, V: Default>(list: &[NoteSection<E, V>]) -> bool {
    list.iter().flat_map(|s| &s.pages).any(NotePage::edited_here)
}
/// Whether an earlier version of a page was changed: what becomes of the page
/// is for the user to say.
pub fn edits_version<E: PageEditor, V: Default>(list: &[NoteSection<E, V>]) -> bool {
    list.iter().flat_map(|s| &s.pages).any(|p| p.preview.is_some() && p.edited_here())
}
/// Puts the pages back that an earlier version is only shown in place of, in
/// what `capture` read: for saving without being asked to, and for drafts.
pub fn without_previews<E: PageEditor, V: Default>(list: &[NoteSection<E, V>], now: &mut [Section]) {
    for (p, page) in list.iter().flat_map(|s| &s.pages).zip(now.iter_mut().flat_map(|s| &mut s.pages)) {
        if let (true, Some(was)) = (p.only_previews(), &p.preview) {
            *page = (**was).clone();
        }
    }
}
/// Saves a OneNote notebook, read by `capture`, to the files at `path` it
/// was opened from. `all` writes every section, for a new password. With
/// `asked`, earlier versions of pages that are shown are put back; otherwise
/// those pages stay as they are in the file. A page that another window or
/// program has changed too isn't written over (see `accept_changed_pages`).
pub fn save_in_place<E: PageEditor, V: Default>(
    list: &mut [NoteSection<E, V>],
    mut now: Vec<Section>,
    path: &Path,
    password: Option<&Password>,
    all: bool,
    asked: bool,
) -> std::result::Result<(), NotSaved> {
    if !asked {
        without_previews(list, &mut now);
    }
    let keep = |(s, section): (&NoteSection<E, V>, Section)| Kept { section, was: s.was.clone(), known: s.known.clone(), closed: s.closed };
    let kept: Vec<_> = list.iter().zip(now).map(keep).collect();
    let written = onenote_write::write_in_place(path, &kept, password, all)?;
    saved(list, asked);
    for p in list.iter_mut().flat_map(|s| &mut s.pages) {
        if let Some(w) = written.iter().find(|w| Some(w.0) == p.origin.id) {
            p.origin.seen = w.1;
        }
    }
    Ok(())
}
/// The next save puts these pages in place of what another window or program
/// wrote, which becomes a version of each.
pub fn accept_changed_pages<E, V>(list: &mut [NoteSection<E, V>], pages: &[ChangedPage]) {
    for p in list.iter_mut().flat_map(|s| &mut s.pages) {
        if let Some(c) = pages.iter().find(|c| Some(c.id) == p.origin.id) {
            p.origin.seen = c.now;
            p.origin.replaced = true;
        }
    }
}
/// The notebook was saved as a new one at `path`, as it is.
pub fn saved_as<E: PageEditor, V: Default>(list: &mut [NoteSection<E, V>], path: &Path, password: Option<&Password>) {
    saved(list, true);
    let mut now: Vec<Section> = vec![];
    for s in list.iter_mut() {
        s.closed = false;
        let pages = s.pages.iter().map(|p| Page { title: String::new(), level: 1, blocks: vec![], origin: p.origin });
        now.push(Section { name: s.name.clone(), color: None, pages: pages.collect() });
    }
    SeenPages::of(path, password).give(&mut now);
    for (p, new) in list.iter_mut().flat_map(|s| &mut s.pages).zip(now.iter().flat_map(|s| &s.pages)) {
        p.origin.seen = new.origin.seen;
    }
}
/// The notebook's files now hold it as it is; without `asked`, not the
/// earlier versions that pages only show.
fn saved<E: PageEditor, V: Default>(list: &mut [NoteSection<E, V>], asked: bool) {
    for s in list {
        s.was = s.name.clone();
        s.known = s.pages.iter().filter_map(|p| p.origin.id).collect();
        for p in &mut s.pages {
            if !asked && p.only_previews() {
                continue;
            }
            p.preview = None;
            p.retitled = false;
            p.origin.clean = true;
            // The version put back is saved. The next changes to the page
            // add versions as usual.
            p.origin.replaced = false;
        }
    }
}
/// The versions of the page shown in section `at` that its OneNote file at
/// `path` holds.
pub fn history<E, V>(list: &[NoteSection<E, V>], at: usize, path: Option<&Path>, password: Option<&Password>) -> Option<History> {
    let path = path.filter(|p| onenote::format(p).is_some())?;
    let section = list.get(at)?;
    let id = section.pages.get(section.current)?.origin.id?;
    let names: Vec<&str> = list.iter().map(|s| s.was.as_str()).collect();
    History::of(path, &names, at, id, password)
}

/// Adds an empty page to section `at`: after page `after` (past its
/// subpages), or as its subpage with `sub`, or at the end. Returns its place.
pub fn add_page<E: PageEditor, V: Default>(
    list: &mut [NoteSection<E, V>],
    at: usize,
    after: Option<usize>,
    sub: bool,
    vault: Option<&Path>,
) -> Option<usize> {
    // A section that wasn't opened can't take a page.
    let s = list.get_mut(at).filter(|s| !s.closed)?;
    let levels: Vec<i32> = s.pages.iter().map(|p| p.level).collect();
    let titles: Vec<&str> = s.pages.iter().map(|p| p.title.as_str()).collect();
    let (at, level) = tabs::new_page_place(&levels, after, sub);
    let mut page = onenote::blank_page(&tabs::unique_title(&titles, "Untitled page"));
    page.level = level;
    // In a vault the page is a new note beside the section's others.
    let folder = s.pages.iter().find_map(|p| p.note.as_ref()?.path.parent());
    let note = vault.map(|root| obsidian::new_note(folder.unwrap_or(root), &page.title));
    s.pages.insert(at, NotePage { retitled: true, ..NotePage::new(page, note) });
    if s.current >= at && s.pages.len() > 1 {
        s.current += 1;
    }
    Some(at)
}
/// Renames a section (keeping its groups) or a page, and the title line of a
/// page that isn't open. `folders` are the open ones of the Table of
/// Contents, which follow.
pub fn rename<E: PageEditor, V: Default>(
    list: &mut [NoteSection<E, V>],
    what: Renaming,
    name: &str,
    vault: Option<&Path>,
    folders: &mut HashSet<String>,
) -> Renamed<E> {
    match what {
        Renaming::Section(i) => {
            let Some(s) = list.get(i) else { return Renamed::Nothing };
            let inside = |root: &Path| s.pages.iter().filter_map(|p| p.note.as_ref()).any(|n| n.path.parent() == Some(root));
            if vault.is_some_and(inside) {
                return Renamed::VaultFolder;
            }
            let mut names: Vec<String> = list.iter().map(|s| s.name.clone()).collect();
            let Some((old, new)) = tabs::rename_section(&mut names, i, name) else { return Renamed::Nothing };
            for (s, n) in list.iter_mut().zip(names) {
                s.name = n;
            }
            tabs::move_open_folders(folders, &old, &new);
            Renamed::Section
        }
        Renaming::Page(s, p) => {
            // The page of a section that wasn't opened only says so.
            let Some(p) = list.get_mut(s).filter(|s| !s.closed).and_then(|s| s.pages.get_mut(p)).filter(|p| p.title != name) else { return Renamed::Nothing };
            let old = std::mem::replace(&mut p.title, name.to_owned());
            if p.editor.is_none() && tabs::retitle(&mut p.blocks, &old, name) {
                p.retitled = true;
            }
            Renamed::Page(old, p.editor.clone())
        }
    }
}

/// The changed notes of a vault whose files another program has written since
/// they were read.
pub fn notes_changed_elsewhere<E: PageEditor, V: Default>(list: &[NoteSection<E, V>]) -> Vec<PathBuf> {
    let changed = list.iter().flat_map(|s| &s.pages).filter(|p| p.changed() || p.retitled).filter_map(|p| p.note.as_ref());
    changed.filter(|n| changed_elsewhere(n)).map(|n| n.path.clone()).collect()
}
fn changed_elsewhere(note: &Note) -> bool {
    !note.new && drafts::changed_since(&note.path, note.stamp)
}
/// Saving may replace those: a copy of each goes to the History folder.
/// False if one can't be kept, and then nothing is replaced.
pub fn accept_changed_notes<E: PageEditor, V: Default>(list: &mut [NoteSection<E, V>]) -> bool {
    // A note without changes here isn't replaced now: it is asked about when
    // it has some.
    let changed = list.iter_mut().flat_map(|s| &mut s.pages).filter(|p| p.changed() || p.retitled);
    let notes: Vec<&mut Note> = changed.filter_map(|p| p.note.as_mut()).filter(|n| changed_elsewhere(n)).collect();
    if !notes.iter().all(|n| crate::history::keep_before(&n.path)) {
        return false;
    }
    for n in notes {
        n.stamp = drafts::stamp(Some(&n.path));
    }
    true
}

/// Writes a vault's changed notes back to their files, after moving the
/// folders and files of renamed tabs; `read` reads a page's editor. Returns
/// what to say about it. A name that is taken, or a note that another program
/// has changed, is an error before anything is written.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn save_notes<E: PageEditor, V: Default>(
    list: &mut [NoteSection<E, V>],
    root: &Path,
    read: impl FnMut(&NotePage<E, V>, &E) -> Result<Text>,
) -> Result<String> {
    let done = write_notes(list, root, read);
    notes_written(list);
    done
}
/// Tells the editors of the notes just written that they have no changes.
/// GTK's editors tell the window at once, which looks at the notebook: there
/// this waits until it is no longer being changed.
pub fn notes_written<E: PageEditor, V: Default>(list: &[NoteSection<E, V>]) {
    list.iter().flat_map(|s| &s.pages).filter(|p| p.written.take()).for_each(NotePage::set_unchanged);
}
/// `save_notes`, without `notes_written`.
pub fn write_notes<E: PageEditor, V: Default>(
    list: &mut [NoteSection<E, V>],
    root: &Path,
    mut read: impl FnMut(&NotePage<E, V>, &E) -> Result<Text>,
) -> Result<String> {
    if let Some(path) = notes_changed_elsewhere(list).first() {
        return Err(format!("{} was changed by another program since you opened it.", path.display()));
    }
    // What to write, and each page's title: its tab's, or what was typed in
    // the title line, which is the note's name and not part of its text.
    let mut texts: Vec<Vec<Option<Text>>> = vec![];
    let mut tabs = vec![];
    for s in list.iter() {
        let (mut docs, mut pages) = (vec![], vec![]);
        for p in &s.pages {
            let mut doc = match &p.editor {
                Some(e) if e.changed() => Some(read(p, e)?),
                // A page renamed but never opened is written from its blocks.
                None if p.retitled => Some(p.blocks.clone()),
                _ => None,
            };
            let mut title = p.title.clone();
            let line = doc.as_deref().and_then(obsidian::title_line).filter(|t| *t != p.title.trim());
            if let (Some(line), Some(note)) = (line.and_then(|l| tabs::clean_name(&l)), &p.note) {
                if note.title == p.title || note.new {
                    title = line;
                } else if let Some(doc) = &mut doc {
                    // The tab was renamed too, to something else: that is
                    // the name, and the line stays as a heading.
                    obsidian::title_to_heading(doc);
                }
            }
            if let Some(note) = &p.note {
                pages.push((title, note.clone()));
            }
            docs.push(doc);
        }
        texts.push(docs);
        tabs.push(obsidian::Tabs { name: s.name.clone(), was: s.was.clone(), pages });
    }
    let (paths, moved) = obsidian::apply_renames(root, &tabs)?;
    for ((s, tab), paths) in list.iter_mut().zip(tabs).zip(paths) {
        s.was = s.name.clone();
        let pages = s.pages.iter_mut().filter(|p| p.note.is_some());
        for ((p, (title, _)), path) in pages.zip(tab.pages).zip(paths) {
            p.title = title;
            if let Some(note) = &mut p.note {
                note.title = p.title.clone();
                note.path = path;
            }
        }
    }
    let mut saved = 0;
    for (p, doc) in list.iter_mut().flat_map(|s| &mut s.pages).zip(texts.into_iter().flatten()) {
        let (Some(note), Some(doc)) = (&mut p.note, doc) else { continue };
        let written = obsidian::write_note(&doc, note, root).and_then(|text| {
            if note.new && note.path.exists() {
                return Err("A file with this name already exists.".into());
            }
            files::write_bytes(&note.path, text.as_bytes())?;
            Ok(text)
        });
        let text = written.map_err(|err| format!("{}: {err}", note.path.display()))?;
        note.written(&text, root);
        p.written.set(true);
        p.retitled = false;
        saved += 1;
    }
    Ok(match saved {
        0 if moved > 0 => "Renamed in the vault".to_owned(),
        0 => "No notes changed".to_owned(),
        1 => "Saved 1 note".to_owned(),
        n => format!("Saved {n} notes"),
    })
}

/// The name a window shows for its document, and the name to save it under.
/// A recovered copy is named after the file it came from.
pub fn shown_name(path: Option<&Path>, recovered: Option<&Path>, version: Option<&str>) -> String {
    if let Some(p) = recovered {
        return format!("Recovered copy of {}", p.file_name().unwrap_or_default().to_string_lossy());
    }
    let name = path.and_then(onenote::display_name).map_or_else(|| "Untitled".into(), |s| s.to_string_lossy());
    match version {
        Some(date) => format!("{name} (version from {date})"),
        None => name.into_owned(),
    }
}
pub fn save_name(path: Option<&Path>, recovered: Option<&Path>) -> String {
    path.or(recovered).and_then(onenote::save_name).map_or_else(|| "Untitled".into(), |s| s.to_string_lossy().into_owned())
}
