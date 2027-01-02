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

/// What `refresh` did.
pub struct Refreshed<E> {
    /// The section to show; its `current` is the page.
    pub section: usize,
    /// How many pages are new, different or gone.
    pub changed: usize,
    /// Titles of pages that have changes here too: those show yours.
    pub both: Vec<String>,
    /// The editors of pages that went or are read anew.
    pub dropped: Vec<E>,
}
/// Whether a page's file has the same for it as when it was read.
fn as_it_was<E, V>(old: &NotePage<E, V>, new: &NotePage<E, V>) -> bool {
    match (&old.note, &new.note) {
        // A picture in the note can have come after it.
        (Some(a), Some(b)) => a.stamp.is(b.stamp) && (old.edited.get() || old.blocks == new.blocks),
        _ if old.origin.seen.is_some() => old.origin.seen == new.origin.seen,
        _ => !old.edited.get() && old.blocks == new.blocks,
    }
}
fn place_of<E, V>(p: &NotePage<E, V>) -> Option<(Option<&Path>, Option<Guid>)> {
    match &p.note {
        Some(n) => Some((Some(&n.path), None)),
        None => p.origin.id.map(|id| (None, Some(id))),
    }
}
/// Brings an open notebook up to `fresh`, as it was just read again. Pages
/// that are as they were keep their editors, and what has changes here that
/// aren't saved stays as it is.
pub fn refresh<E: PageEditor, V: Default>(list: &mut Vec<NoteSection<E, V>>, fresh: Vec<NoteSection<E, V>>, shown: usize) -> Refreshed<E> {
    struct Old<E, V> {
        section: usize,
        at: usize,
        page: Option<NotePage<E, V>>,
    }
    let mut out = Refreshed { section: 0, changed: 0, both: vec![], dropped: vec![] };
    let mut old: Vec<Old<E, V>> = vec![];
    let mut was: Vec<NoteSection<E, V>> = std::mem::take(list);
    // Where each section was, and what of it was shown.
    let mut at = vec![];
    for (section, s) in was.iter_mut().enumerate() {
        at.push((old.len() + s.current.min(s.pages.len().saturating_sub(1)), s.pages.len()));
        old.extend(s.pages.drain(..).enumerate().map(|(at, p)| Old { section, at, page: Some(p) }));
    }
    // Where each old page ends up: section and page.
    let mut new_place: Vec<Option<(usize, usize)>> = vec![None; old.len()];
    let edited = |p: &NotePage<E, V>| p.changed() || p.retitled || p.note.as_ref().is_some_and(|n| n.new);
    for mut s in fresh {
        let si = list.len();
        let before = was.iter().position(|w| w.was == s.was);
        if let Some(w) = before.map(|i| &was[i]) {
            if w.name != w.was {
                s.name = w.name.clone();
            }
        }
        let closed = s.closed && before.is_some_and(|i| was[i].closed);
        if closed {
            // It still can't be opened.
            s.pages.clear();
            for (i, o) in old.iter_mut().enumerate().filter(|o| Some(o.1.section) == before) {
                new_place[i] = Some((si, s.pages.len()));
                s.pages.extend(o.page.take());
            }
        }
        for (pi, p) in s.pages.iter_mut().enumerate().filter(|_| !closed) {
            let found = old.iter().position(|o| o.page.as_ref().is_some_and(|o| place_of(o).is_some() && place_of(o) == place_of(p)));
            let Some(i) = found else {
                out.changed += 1;
                continue;
            };
            new_place[i] = Some((si, pi));
            let mut mine = old[i].page.take().unwrap();
            let kept = as_it_was(&mine, p);
            if kept || edited(&mine) {
                if !kept {
                    out.both.push(mine.title.clone());
                }
                mine.level = p.level;
                *p = mine;
            } else {
                out.changed += 1;
                out.dropped.extend(mine.editor.take());
            }
        }
        list.push(s);
    }
    // Pages that are gone stay only with changes, or if they were never saved.
    for i in 0..old.len() {
        let Some(mut p) = old[i].page.take() else { continue };
        let w = &was[old[i].section];
        let known = p.origin.id.is_some_and(|id| w.known.contains(&id));
        let unsaved = p.note.as_ref().map_or(!known, |n| n.new);
        if w.closed || !(edited(&p) || unsaved) {
            out.changed += 1;
            out.dropped.extend(p.editor.take());
            continue;
        }
        if !unsaved {
            out.both.push(p.title.clone());
        }
        let si = match list.iter().position(|s| s.was == w.was) {
            Some(si) => si,
            None => {
                list.push(NoteSection { name: w.name.clone(), color: w.color, pages: vec![], current: 0, was: w.was.clone(), closed: false, known: vec![] });
                list.len() - 1
            }
        };
        // Saving it asks, since its file had it.
        list[si].known.extend(p.origin.id.filter(|_| known));
        let pi = old[i].at.min(list[si].pages.len());
        list[si].pages.insert(pi, p);
        for n in new_place.iter_mut().flatten().filter(|n| n.0 == si && n.1 >= pi) {
            n.1 += 1;
        }
        new_place[i] = Some((si, pi));
    }
    // Each section shows the page it did, or the one in its place.
    for (w, (now, count)) in was.iter().zip(&at) {
        if *count == 0 {
            continue;
        }
        match new_place[*now] {
            Some((s, p)) => list[s].current = p,
            None => {
                if let Some(s) = list.iter_mut().find(|s| s.was == w.was) {
                    s.current = old[*now].at.min(s.pages.len().saturating_sub(1));
                }
            }
        }
    }
    let there = |s: &usize| list.get(*s).is_some_and(|s| !s.pages.is_empty());
    let now = at.get(shown).filter(|a| a.1 > 0).and_then(|a| new_place[a.0]).map(|p| p.0);
    let same = was.get(shown).and_then(|w| list.iter().position(|s| s.was == w.was));
    out.section = now.or(same).filter(there).or_else(|| (0..list.len()).find(there)).unwrap_or(0);
    out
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
    // What is kept is what is replaced: not what comes after.
    let now: Vec<_> = notes.iter().map(|n| drafts::stamp(Some(&n.path))).collect();
    if !notes.iter().zip(&now).all(|(n, now)| crate::history::keep_before(&n.path) && !drafts::changed_since(&n.path, *now)) {
        return false;
    }
    for (n, now) in notes.into_iter().zip(now) {
        n.stamp = now;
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
    let mut done: Vec<Option<String>> = vec![];
    let mut failed = None;
    for (i, (p, doc)) in list.iter().flat_map(|s| &s.pages).zip(texts.into_iter().flatten()).enumerate() {
        done.push(None);
        let (Some(note), Some(doc)) = (&p.note, doc) else { continue };
        let written = obsidian::write_note(&doc, note, root).and_then(|text| {
            if !obsidian::really_in(root, &note.path) {
                return Err("it is a link to a place outside the vault now, so it wasn't saved".into());
            }
            if note.new {
                if !files::make_new(&note.path, text.as_bytes())? {
                    return Err("another program has just made a file with this name, so it wasn't saved. Save again".into());
                }
            } else {
                files::write_known(&note.path, text.as_bytes(), note.stamp)?;
            }
            Ok(text)
        });
        match written {
            Ok(text) => done[i] = Some(text),
            Err(err) => {
                failed = Some(format!("{}: {err}", note.path.display()));
                break;
            }
        }
    }
    let saved = done.iter().flatten().count();
    if saved > 0 {
        // Once for all of them, as it looks through the whole vault.
        let index = obsidian::file_index(root);
        for (p, text) in list.iter_mut().flat_map(|s| &mut s.pages).zip(done) {
            if let (Some(note), Some(text)) = (&mut p.note, text) {
                note.written(&text, root, &index);
                p.written.set(true);
                p.retitled = false;
            }
        }
    }
    if let Some(err) = failed {
        return Err(err);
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
