//! The open notebook, shared by the Windows and Linux versions: its sections
//! and pages, what renaming and adding pages change in them, and reading
//! them for saving. Each version keeps its own editor in a page, and its own
//! `V` beside it.
use crate::{
    crypt::Password,
    files::{self, Result},
    obsidian::{self, Note},
    odt::Text,
    onenote::{self, Origin, Page, Section},
    onenote_write::{self, Guid, History, Kept},
    tabs,
};
use std::{cell::Cell, collections::HashSet, path::Path};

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
    /// The editor has had changes, saved or not: `blocks` is out of date.
    edited: Cell<bool>,
    /// What else this version of Wordpad++ keeps with a page.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub view: V,
}
impl<E: PageEditor, V: Default> NotePage<E, V> {
    fn new(page: Page, note: Option<Note>) -> Self {
        let Page { title, level, blocks, origin } = page;
        Self { title, level, blocks, editor: None, note, retitled: false, origin, edited: Cell::new(false), view: V::default() }
    }
    pub fn changed(&self) -> bool {
        self.editor.as_ref().is_some_and(E::changed)
    }
    /// The page is saved as it is now.
    pub fn set_unchanged(&self) {
        if let Some(e) = &self.editor {
            self.edited.set(self.edited.get() || e.changed());
            e.set_unchanged();
        }
    }
    /// Puts other contents in the page's place, not yet saved. The page
    /// needs a new editor.
    pub fn replace(&mut self, page: Page) {
        *self = Self { note: self.note.take(), retitled: true, ..Self::new(page, None) };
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

/// The sections with each page as it is now; `read` reads a page's editor.
pub fn capture<E: PageEditor, V: Default>(
    list: &[NoteSection<E, V>],
    mut read: impl FnMut(&NotePage<E, V>, &E) -> Result<Text>,
) -> Result<Vec<Section>> {
    let mut out = vec![];
    for s in list {
        let mut pages = vec![];
        for p in &s.pages {
            let changed = p.changed();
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
/// Saves a OneNote notebook, read by `capture`, to the files at `path` it
/// was opened from. `all` writes every section, for a new password.
pub fn save_in_place<E: PageEditor, V: Default>(
    list: &mut [NoteSection<E, V>],
    now: Vec<Section>,
    path: &Path,
    password: Option<&Password>,
    all: bool,
) -> Result<()> {
    let keep = |(s, section): (&NoteSection<E, V>, Section)| Kept { section, was: s.was.clone(), known: s.known.clone(), closed: s.closed };
    let kept: Vec<_> = list.iter().zip(now).map(keep).collect();
    onenote_write::save_in_place(path, &kept, password, all)?;
    saved(list);
    Ok(())
}
/// The notebook's files now hold it as it is.
pub fn saved<E: PageEditor, V: Default>(list: &mut [NoteSection<E, V>]) {
    for s in list {
        s.was = s.name.clone();
        s.known = s.pages.iter().filter_map(|p| p.origin.id).collect();
        for p in &mut s.pages {
            p.retitled = false;
            p.origin.clean = true;
        }
    }
}
/// The versions of the page shown in section `at` that its OneNote file at
/// `path` holds.
pub fn history<E, V>(list: &[NoteSection<E, V>], at: usize, path: Option<&Path>, password: Option<&Password>) -> Option<History> {
    let path = path.filter(|p| onenote::is_path(p))?;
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
    let s = list.get_mut(at)?;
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
            let Some(p) = list.get_mut(s).and_then(|s| s.pages.get_mut(p)).filter(|p| p.title != name) else { return Renamed::Nothing };
            let old = std::mem::replace(&mut p.title, name.to_owned());
            if p.editor.is_none() && tabs::retitle(&mut p.blocks, &old, name) {
                p.retitled = true;
            }
            Renamed::Page(old, p.editor.clone())
        }
    }
}

/// Writes a vault's changed notes back to their files, after moving the
/// folders and files of renamed tabs; `read` reads a page's editor. Returns
/// what to say about it.
pub fn save_notes<E: PageEditor, V: Default>(
    list: &mut [NoteSection<E, V>],
    root: &Path,
    mut read: impl FnMut(&NotePage<E, V>, &E) -> Result<Text>,
) -> Result<String> {
    let moved = {
        let mut names: Vec<(String, Vec<(String, &mut Note)>)> = list
            .iter_mut()
            .map(|s| (s.name.clone(), s.pages.iter_mut().filter_map(|p| Some((p.title.clone(), p.note.as_mut()?))).collect()))
            .collect();
        obsidian::apply_renames(root, &mut names)?
    };
    let mut saved = 0;
    for p in list.iter_mut().flat_map(|s| &mut s.pages) {
        let Some(note) = &p.note else { continue };
        let text = match &p.editor {
            Some(e) if e.changed() => read(p, e).and_then(|doc| obsidian::write_note(&doc, note, root)),
            // A page renamed but never opened is written from its blocks.
            None if p.retitled => obsidian::write_note(&p.blocks, note, root),
            _ => continue,
        };
        text.and_then(|text| files::write_bytes(&note.path, text.as_bytes())).map_err(|err| format!("{}: {err}", note.path.display()))?;
        p.set_unchanged();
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
