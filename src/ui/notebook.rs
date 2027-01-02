//! OneNote notebooks: section tabs in place of the ruler, and page tabs on the
//! left, or the Table of Contents tree in their place. Each page has its own Rich
//! Edit control, made the first time the page is shown, so its undo history
//! and changes stay with it. Saving writes every page into one document.
use super::*;
use crate::onenote;
use crate::tabs::{self, RowKind};

pub use crate::book::Renaming;
use crate::book::{self, PageEditor, Renamed};
pub type NoteSection = book::NoteSection<Editor, PageView>;
pub type NotePage = book::NotePage<Editor, PageView>;

pub(super) type PictureState = (Vec<layout::Picture>, Option<(usize, layout::Extra)>);
/// What a page keeps beside its editor.
#[derive(Default)]
pub struct PageView {
    /// Layout kept outside the editor, while the page is not shown.
    pub objects: layout::Objects,
    /// Pictures placed freely on the page, once its editor is made, and
    /// earlier states of them to undo, each with the paragraph to restore
    /// when a picture was taken out of the text: where it is and its layout.
    pub floats: Vec<layout::Picture>,
    pub float_undo: Vec<PictureState>,
    pub float_redo: Vec<PictureState>,
    /// What the editor gave back when it was made, to tell edits from it.
    pub shown: Option<odt::Text>,
}
impl PageEditor for Editor {
    fn changed(&self) -> bool {
        // SAFETY: a page's editor lives as long as the page.
        unsafe { self.dirty() }
    }
    fn set_unchanged(&self) {
        // SAFETY: as above.
        unsafe { self.msg(EM_SETMODIFY, 0, 0) };
    }
}

/// Height of the section tabs and width of the page tabs, in 96 dpi pixels.
pub const TABS_HEIGHT: i32 = 34;
pub const SIDEBAR: i32 = 210;
// Sizes follow the Linux version's tabs.
const ROW: i32 = 34;
const ROW_GAP: i32 = 4;
// Rows of the Table of Contents.
const TOC_ROW: i32 = 28;
const TOC_GAP: i32 = 4;
const TOC_LABEL: &str = "Table of Contents";
/// The timer that shows a tab's tooltip when the pointer rests on it.
pub const TIP_TIMER: usize = 61;

impl App {
    /// Unsaved changes in the document, or in any OneNote page.
    pub unsafe fn dirty(&self) -> bool {
        self.renamed.get()
            || self.edit.get().dirty()
            || self
                .notebook
                .borrow()
                .iter()
                .flat_map(|s| &s.pages)
                .any(NotePage::changed)
    }
    /// Whether there is something to keep: unsaved changes, besides earlier
    /// versions of pages that are only looked at.
    pub unsafe fn has_edits(&self) -> bool {
        self.renamed.get() || self.edit.get().dirty() || book::has_edits(&self.notebook.borrow())
    }
    pub unsafe fn set_clean(&self) {
        self.renamed.set(false);
        self.rekeyed.set(false);
        for p in self.notebook.borrow().iter().flat_map(|s| &s.pages) {
            p.set_unchanged();
        }
        for a in self.areas.borrow().iter() { a.editor.msg(EM_SETMODIFY, 0, 0); }
        self.edit.get().msg(EM_SETMODIFY, 0, 0);
    }
    pub fn in_notebook(&self) -> bool {
        !self.notebook.borrow().is_empty()
    }
    /// The ruler, unless a notebook's tabs take its place.
    pub fn ruler_shown(&self) -> bool {
        self.ruler.get() && !self.in_notebook() && self.pdf.borrow().is_none()
    }
    /// Whether the section tabs and the sidebar are shown. The sidebar
    /// shows in any notebook, one page or many, unless View, Sidebar hides it.
    pub fn bars(&self) -> (bool, bool) {
        let notebook = self.in_notebook();
        (notebook && self.tabs.get(), (notebook || self.pdf.borrow().is_some()) && self.show_pages.get())
    }

    /// Shows a notebook's sections and pages. `notes` are the vault files of
    /// an Obsidian vault's pages; `focus` is the section and page to show.
    pub unsafe fn install_notebook(
        &self,
        path: Option<PathBuf>,
        sections: Vec<onenote::Section>,
        notes: Option<Vec<Vec<crate::obsidian::Note>>>,
        focus: (usize, usize),
    ) {
        self.version.take();
        self.password.take();
        self.drawing.take();
        let Some((mut list, focus)) = book::open::<Editor, PageView>(sections, notes, focus) else { return };
        let first_name = list[focus.0].name.clone();
        let first = &mut list[focus.0].pages[focus.1];
        let (e, objects, floats, areas) = match Self::make_editor(self.hwnd, &first.blocks) {
            Ok(v) => v,
            Err(err) => {
                self.message(&err, MB_ICONERROR);
                return;
            }
        };
        first.editor = Some(e);
        first.view.floats = floats;
        Self::lock_closed(e, list[focus.0].closed);
        self.reset_floats();
        let count = (list.len(), list.iter().map(|s| s.pages.len()).sum::<usize>());
        self.ribbon_snapshot.set(None);
        self.leave_notebook();
        self.areas.replace(areas);
        DestroyWindow(self.edit.replace(e).0);
        self.objects.replace(objects);
        self.notebook.replace(list);
        self.section.set(focus.0);
        self.toc_folders.replace(tabs::path_keys(&first_name).into_iter().collect());
        self.page_scroll.set(0);
        self.wheel_delta.set(0);
        self.finding.set(false);
        self.source.replace(None);
        if let Some(p) = &path {
            self.recent.borrow_mut().remember(p);
        }
        self.reset_draft(path.as_deref());
        self.path.replace(path);
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        self.note.replace(format!(
            "{}, {}",
            plural(count.0, "section"),
            plural(count.1, "page")
        ));
        SetTimer(self.hwnd, 3, 4000, None);
        self.fit_sidebar();
        self.layout();
        self.reveal_current();
        SetFocus(e.0);
        self.update();
        self.remember_shown();
    }
    /// Shows the notebook as its files have it now. What has changes here
    /// stays. Returns how many pages changed, and the titles of those that
    /// have changes here too.
    pub unsafe fn refresh_notebook(&self, sections: Vec<onenote::Section>, notes: Option<Vec<Vec<crate::obsidian::Note>>>) -> (usize, Vec<String>) {
        let Some((fresh, _)) = book::open::<Editor, PageView>(sections, notes, (0, 0)) else { return (0, vec![]) };
        let shown = self.edit.get();
        let (place, focus) = (Place::of(shown), GetFocus());
        let old_section = self.section.get();
        // The shown page's layout goes with it, wherever it goes.
        if let Some(s) = self.notebook.borrow_mut().get_mut(old_section) {
            let i = s.current;
            s.pages[i].view.objects = std::mem::take(&mut *self.objects.borrow_mut());
        }
        let done = book::refresh(&mut self.notebook.borrow_mut(), fresh, old_section);
        self.section.set(done.section);
        let (editor, blocks, closed) = {
            let list = self.notebook.borrow();
            let s = &list[done.section];
            (s.pages[s.current].editor, s.pages[s.current].blocks.clone(), s.closed)
        };
        if editor.is_none() {
            let (e, objects, floats, areas) = match Self::make_editor(self.hwnd, &blocks) {
                Ok(v) => v,
                Err(why) => {
                    // Say so in the page's place, which can't be typed in.
                    let Ok(e) = Editor::create(self.hwnd, Content::Plain(why)) else { return (0, vec![]) };
                    e.msg(EM_SETREADONLY, 1, 0);
                    (e, layout::Objects::default(), vec![], vec![])
                }
            };
            Self::lock_closed(e, closed);
            self.areas.borrow_mut().extend(areas);
            let mut list = self.notebook.borrow_mut();
            let s = &mut list[done.section];
            let i = s.current;
            let p = &mut s.pages[i];
            p.view = PageView { objects, floats, ..PageView::default() };
            p.editor = Some(e);
        }
        let e = {
            let mut list = self.notebook.borrow_mut();
            let s = &mut list[done.section];
            let i = s.current;
            self.objects.replace(std::mem::take(&mut s.pages[i].view.objects));
            s.pages[i].editor.unwrap()
        };
        self.edit.set(e);
        self.areas.borrow_mut().retain(|a| {
            let gone = done.dropped.iter().any(|d| d.0 == a.page);
            if gone {
                DestroyWindow(a.editor.0);
            }
            !gone
        });
        if e.0 != shown.0 {
            self.reset_floats();
            self.ribbon_snapshot.set(None);
            if !done.dropped.iter().any(|d| d.0 == shown.0) {
                ShowWindow(shown.0, SW_HIDE);
            }
        }
        for d in &done.dropped {
            DestroyWindow(d.0);
        }
        self.autosave.stamp.set(autosave::stamp(self.path.borrow().as_deref()));
        self.hide_tip();
        self.fit_sidebar();
        self.layout();
        if e.0 != shown.0 {
            place.give(e);
            // Dropping it took the focus.
            SetFocus(if focus != shown.0 && IsWindow(focus) != 0 { focus } else { e.0 });
        }
        self.update();
        self.remember_shown();
        (done.changed, done.both)
    }
    /// Closes the notebook's pages, except the one shown, which the caller
    /// replaces.
    pub unsafe fn leave_notebook(&self) {
        self.close_pdf();
        for a in self.areas.take() { DestroyWindow(a.editor.0); }
        let current = self.edit.get().0;
        for p in self.notebook.borrow().iter().flat_map(|s| &s.pages) {
            if let Some(e) = p.editor {
                if e.0 != current {
                    DestroyWindow(e.0);
                }
            }
        }
        self.close_rename();
        self.hide_tip();
        self.notebook.borrow_mut().clear();
        self.vault.replace(None);
        self.section.set(0);
        self.page_scroll.set(0);
        self.renamed.set(false);
        self.toc_open.set(false);
        self.toc_folders.borrow_mut().clear();
        self.fit_sidebar();
    }
    /// A page's editor, its layout, and its pictures placed freely, which
    /// are shown over the page rather than in the text.
    unsafe fn make_editor(
        parent: HWND,
        blocks: &odt::Text,
    ) -> files::Result<(Editor, layout::Objects, Vec<layout::Picture>, Vec<super::areas::Area>)> {
        let mut doc = blocks.clone();
        let floats = super::floats::take_placed(&mut doc);
        let areas = onenote::take_areas(&mut doc);
        let mut objects = layout::Objects::default();
        objects.project(&mut doc)?;
        let e = Editor::create(parent, Content::Document(doc.clone()))?;
        super::floats::attach(e);
        super::anchors::follow(e, &doc);
        match super::areas::Area::load(parent, e.0, areas) {
            Ok(areas) => Ok((e, objects, floats, areas)),
            Err(err) => { DestroyWindow(e.0); Err(err) }
        }
    }
    /// The page that stands in for a section with another password can't be
    /// typed in: there is nowhere to save that.
    unsafe fn lock_closed(e: Editor, closed: bool) {
        if closed {
            e.msg(EM_SETREADONLY, 1, 0);
        }
    }
    /// The versions of the page shown that its OneNote file holds.
    pub unsafe fn page_history(&self) -> Option<onenote_write::History> {
        let path = self.path.borrow().clone().filter(|_| self.vault.borrow().is_none());
        book::history(&self.notebook.borrow(), self.section.get(), path.as_deref(), self.password.borrow().as_ref())
    }
    /// Puts an older version of the page in its place, not yet saved. Changes
    /// to the page are saved first, so they become a version too.
    pub unsafe fn show_page_version(&self, history: &onenote_write::History, version: &onenote_write::merge::PageVersion) {
        let shown = self.edit.get();
        if shown.dirty() {
            if !self.save_notebook_asking(false) {
                return;
            }
            self.set_clean();
            self.autosave.stamp.set(autosave::stamp(self.path.borrow().as_deref()));
        }
        let now = {
            let (at, page) = (self.section.get(), self.notebook.borrow().get(self.section.get()).map_or(0, |s| s.current));
            match self.capture_sections() {
                Ok(mut now) if at < now.len() && page < now[at].pages.len() => now[at].pages.swap_remove(page),
                Ok(_) => return,
                Err(err) => {
                    self.message(&err, MB_ICONERROR);
                    return;
                }
            }
        };
        let made = history.page(version).and_then(|p| Self::make_editor(self.hwnd, &p.blocks).map(|e| (p, e)));
        let (page, (e, objects, floats, areas)) = match made {
            Ok(v) => v,
            Err(err) => {
                self.message(&err, MB_ICONERROR);
                return;
            }
        };
        self.reset_floats();
        self.drawing.take();
        self.areas.borrow_mut().retain(|a| {
            let old = a.page == shown.0;
            if old {
                DestroyWindow(a.editor.0);
            }
            !old
        });
        self.areas.borrow_mut().extend(areas);
        self.objects.replace(objects);
        if let Some(s) = self.notebook.borrow_mut().get_mut(self.section.get()) {
            let i = s.current;
            let p = &mut s.pages[i];
            p.show_version(page, now);
            p.editor = Some(e);
            p.view.floats = floats;
        }
        DestroyWindow(self.edit.replace(e).0);
        self.ribbon_snapshot.set(None);
        self.note.replace(format!("Page from {}. Save to keep it.", crate::history::page_row(version).0));
        SetTimer(self.hwnd, 3, 6000, None);
        self.layout();
        SetFocus(e.0);
        self.update();
        self.remember_shown();
    }
    /// Puts a tag on the paragraphs selected, or takes it off.
    pub unsafe fn press_tag(&self, symbol: char) {
        let e = self.typing_editor();
        let Ok(text) = e.raw_text() else { return };
        let range = e.selection();
        let (from, to) = (range.start.max(0) as usize, range.end.max(0) as usize);
        let end = |c: &u16| matches!(c, 13 | 7);
        let first = text[..from.min(text.len())].iter().rposition(end).map_or(0, |i| i + 1);
        let mut lines = vec![first];
        lines.extend((from..to.min(text.len()).saturating_sub(1)).filter(|i| end(&text[*i])).map(|i| i + 1));
        let mut moved = (0, 0);
        for at in lines.into_iter().rev() {
            let line: Vec<u16> = text[at..].iter().copied().take_while(|c| !end(c)).collect();
            let (skip, drop, new) = crate::note_tags::press(&String::from_utf16_lossy(&line), symbol);
            // Tags are single units, or pairs for emoji: count in units.
            let units = |n: usize| String::from_utf16_lossy(&line).chars().take(n).map(char::len_utf16).sum::<usize>();
            let (a, b) = (at + units(skip), at + units(skip + drop));
            e.msg(EM_SETSEL, a, b as _);
            e.msg(EM_REPLACESEL, 1, wide(&new).as_ptr() as _);
            let by = new.encode_utf16().count() as isize - (b - a) as isize;
            moved.1 += by;
            if at == first {
                moved.0 = by;
            }
        }
        let at = |v: usize, by: isize| (v as isize + by).max(first as isize);
        e.msg(EM_SETSEL, at(from, moved.0) as usize, at(to, if from == to { moved.0 } else { moved.1 }));
        self.update();
    }
    /// A click on a tag's check box checks it, or unchecks it.
    pub unsafe fn click_box(&self, e: Editor, p: POINT) -> bool {
        let Some((at, line, start)) = self.character_under(e, p) else { return false };
        let before = String::from_utf16_lossy(&line[..at - start]).chars().count();
        let text = String::from_utf16_lossy(&line);
        if !crate::note_tags::box_at(&text, before) {
            return false;
        }
        let Some(new) = text.chars().nth(before).and_then(crate::note_tags::toggled) else { return false };
        let was = e.selection();
        e.msg(EM_SETSEL, at, (at + 1) as _);
        e.msg(EM_REPLACESEL, 1, wide(&new.to_string()).as_ptr() as _);
        e.msg(EM_SETSEL, was.start as _, was.end as _);
        self.update();
        true
    }
    /// The character under a point: where it is, its paragraph, and where
    /// that starts. None beside the text.
    unsafe fn character_under(&self, e: Editor, p: POINT) -> Option<(usize, Vec<u16>, usize)> {
        const EM_POSFROMCHAR: u32 = 0xD6;
        const EM_CHARFROMPOS: u32 = 0xD7;
        let pl = POINTL { x: p.x, y: p.y };
        let near = e.msg(EM_CHARFROMPOS, 0, &pl as *const POINTL as isize).max(0) as usize;
        let text = e.raw_text().ok()?;
        let end = |c: &u16| matches!(c, 13 | 7);
        let position = |i: usize| {
            let mut at = POINTL { x: 0, y: 0 };
            e.msg(EM_POSFROMCHAR, &mut at as *mut POINTL as usize, i as isize);
            at
        };
        // The nearest place between characters is before or after it.
        let at = [near, near.saturating_sub(1)].into_iter().find(|i| {
            let (a, b) = (position(*i), position(i + 1));
            *i < text.len() && a.y == b.y && a.x <= p.x && p.x < b.x && p.y >= a.y
        })?;
        let start = text[..at].iter().rposition(end).map_or(0, |i| i + 1);
        let line = text[start..].iter().copied().take_while(|c| !end(c)).collect();
        Some((at, line, start))
    }
    /// A double click on a recording plays it in the program for its kind.
    pub unsafe fn play_recording(&self, e: Editor, p: POINT) -> bool {
        let Some((at, line, start)) = self.character_under(e, p) else { return false };
        // An embedded file, or the name of one the page came with.
        let file = if line.get(at - start) == Some(&0xfffc) {
            tools::attachment_at(e, at as i32).map(Arc::new)
        } else {
            let sections = self.notebook.borrow();
            let page = sections.get(self.section.get()).and_then(|s| s.pages.get(s.current));
            page.and_then(|p| {
                onenote::attached(&p.blocks).into_iter().find_map(|(name, file)| {
                    let name: Vec<u16> = name.encode_utf16().collect();
                    let over = line.windows(name.len().max(1)).enumerate().any(|(i, w)| w == name && (i..i + name.len()).contains(&(at - start)));
                    over.then_some(file)
                })
            })
        };
        let Some((name, data)) = file.as_deref().and_then(onenote_write::recording) else { return false };
        match onenote_write::play_file(&name, &data) {
            Ok(file) => {
                let file = wide(&file.to_string_lossy());
                let result = windows_sys::Win32::UI::Shell::ShellExecuteW(self.hwnd, w!("open"), file.as_ptr(), null(), null(), SW_SHOWNORMAL);
                if result as isize <= 32 {
                    self.message("No program on this computer plays this recording.", MB_ICONWARNING);
                }
            }
            Err(err) => {
                self.message(&err, MB_ICONERROR);
            }
        }
        true
    }
    /// Shows page `page` of section `section`.
    pub unsafe fn show_page(&self, section: usize, page: usize) {
        let from = (
            self.section.get(),
            self.notebook
                .borrow()
                .get(self.section.get())
                .map_or(0, |s| s.current),
        );
        if from == (section, page) {
            return;
        }
        // Make the page's editor the first time it is shown.
        let made = {
            let sections = self.notebook.borrow();
            let Some(p) = sections.get(section).and_then(|s| s.pages.get(page)) else {
                return;
            };
            match p.editor {
                Some(_) => None,
                None => Some(Self::make_editor(self.hwnd, &p.blocks)),
            }
        };
        let mut sections = self.notebook.borrow_mut();
        if let Some(made) = made {
            match made {
                Ok((e, objects, floats, areas)) => {
                    self.areas.borrow_mut().extend(areas);
                    let p = &mut sections[section].pages[page];
                    // A page renamed before it was opened still needs saving.
                    if std::mem::take(&mut p.retitled) {
                        e.msg(EM_SETMODIFY, 1, 0);
                    }
                    p.editor = Some(e);
                    p.view.objects = objects;
                    p.view.floats = floats;
                    Self::lock_closed(e, sections[section].closed);
                }
                Err(err) => {
                    drop(sections);
                    self.message(&err, MB_ICONERROR);
                    return;
                }
            }
        }
        // Keep the shown page's layout with it, and take the new page's.
        let parked = std::mem::take(&mut *self.objects.borrow_mut());
        if let Some(p) = sections.get_mut(from.0).and_then(|s| s.pages.get_mut(from.1)) {
            p.view.objects = parked;
        }
        let target = &mut sections[section].pages[page];
        let e = target.editor.unwrap();
        self.objects.replace(std::mem::take(&mut target.view.objects));
        sections[section].current = page;
        drop(sections);
        let old = self.edit.replace(e);
        ShowWindow(old.0, SW_HIDE);
        self.reset_floats();
        self.ribbon_snapshot.set(None);
        if section != from.0 {
            if self.toc_open.get() {
                // The tree opens down to the section shown.
                if let Some(name) = self.notebook.borrow().get(section).map(|s| s.name.clone()) {
                    self.toc_folders.borrow_mut().extend(tabs::path_keys(&name));
                }
            } else {
                self.page_scroll.set(0);
            }
        }
        self.section.set(section);
        self.fit_sidebar();
        self.reveal_current();
        self.layout();
        SetFocus(e.0);
        self.update();
        self.remember_shown();
    }
    pub unsafe fn show_section(&self, section: usize) {
        let Some(page) = self.notebook.borrow().get(section).map(|s| s.current) else {
            return;
        };
        self.show_page(section, page);
    }
    pub unsafe fn step_page(&self, forward: bool) {
        let section = self.section.get();
        let Some((count, i)) = self
            .notebook
            .borrow()
            .get(section)
            .map(|s| (s.pages.len(), s.current))
        else {
            return;
        };
        if count > 1 {
            let next = if forward { (i + 1) % count } else { (i + count - 1) % count };
            self.show_page(section, next);
        }
    }
    pub unsafe fn toggle_tabs(&self) {
        self.close_rename();
        self.tabs.set(!self.tabs.get());
        self.fit_sidebar();
        self.layout();
    }
    /// View, Sidebar: shows or hides the page tabs on the left.
    pub unsafe fn toggle_sidebar(&self) {
        self.close_rename();
        let show = !self.show_pages.get();
        if !show {
            self.toc_open.set(false);
        }
        self.show_pages.set(show);
        self.fit_sidebar();
        self.layout();
        self.redraw();
    }
    /// Shows or hides the Table of Contents in the sidebar.
    pub unsafe fn set_toc(&self, open: bool) {
        if self.toc_open.replace(open) == open {
            return;
        }
        self.close_rename();
        if open {
            // Open the folders down to the page shown.
            if let Some(name) = self.notebook.borrow().get(self.section.get()).map(|s| s.name.clone()) {
                self.toc_folders.borrow_mut().extend(tabs::path_keys(&name));
            }
        }
        self.page_scroll.set(0);
        self.reveal_current();
        self.redraw();
    }
    /// A click on a row of the Table of Contents: a folder opens or closes,
    /// a page opens.
    pub unsafe fn toc_click(&self, i: usize) {
        let Some(row) = self.toc_rows().into_iter().nth(i) else { return };
        match row.kind {
            RowKind::Folder { key, .. } => {
                {
                    let mut folders = self.toc_folders.borrow_mut();
                    if !folders.remove(&key) {
                        folders.insert(key);
                    }
                }
                self.redraw();
            }
            RowKind::Page { section, page } => self.show_page(section, page),
        }
    }
    /// The Table of Contents: every section and page as a tree.
    fn toc_rows(&self) -> Vec<tabs::Row> {
        let sections = self.notebook.borrow();
        let input: Vec<(&str, Vec<(&str, i32)>)> = sections
            .iter()
            .map(|s| (s.name.as_str(), s.pages.iter().map(|p| (p.title.as_str(), p.level)).collect()))
            .collect();
        tabs::rows(&input, &self.toc_folders.borrow())
    }
    /// How many rows the sidebar holds, how far apart they are, and which
    /// one is the page shown.
    fn sidebar_rows(&self) -> (i32, i32, usize) {
        let shown = self.section.get();
        let current = self.notebook.borrow().get(shown).map_or(0, |s| s.current);
        if self.toc_open.get() {
            let rows = self.toc_rows();
            let at = rows
                .iter()
                .position(|r| matches!(r.kind, RowKind::Page { section, page } if (section, page) == (shown, current)))
                .unwrap_or(0);
            (rows.len() as i32, TOC_ROW + TOC_GAP, at)
        } else {
            let count = self.notebook.borrow().get(shown).map_or(0, |s| s.pages.len());
            (count as i32, ROW + ROW_GAP, current)
        }
    }
    /// What a double click or right click on a tab renames: a section tab, a
    /// page tab, or a row of the Table of Contents. With `double`, folders
    /// are left to open and close.
    pub fn rename_target(&self, id: u16, double: bool) -> Option<Renaming> {
        if self.pdf.borrow().is_some() {
            return None;
        }
        match id {
            SECTION_FIRST..=SECTION_LAST => Some(Renaming::Section((id - SECTION_FIRST) as usize)),
            PAGE_FIRST..=PAGE_LAST => Some(Renaming::Page(self.section.get(), (id - PAGE_FIRST) as usize)),
            TOC_FIRST..=TOC_LAST => match self.toc_rows().into_iter().nth((id - TOC_FIRST) as usize)?.kind {
                RowKind::Folder { section: Some(s), .. } if !double => Some(Renaming::Section(s)),
                RowKind::Page { section, page } => Some(Renaming::Page(section, page)),
                _ => None,
            },
            _ => None,
        }
    }
    /// The sidebar's right-click menu at `point` (client pixels): new pages
    /// after the page there, or at the end of the section, and renaming the
    /// page or section there. False when `point` is not in the sidebar.
    pub unsafe fn sidebar_menu(&self, point: POINT) -> bool {
        let (w, h) = self.dimensions();
        let page = self.page(w, h);
        let (x, y) = (point.x * 96 / self.dpi, point.y * 96 / self.dpi);
        let pdf = self.pdf.borrow().is_some();
        if !(self.in_notebook() || pdf) || !self.bars().1 || !(0..SIDEBAR).contains(&x) || y < page.1 || y >= page.1 + page.3 {
            return false;
        }
        self.close_rename();
        self.hide_tip();
        let id = self.hit(point);
        if pdf {
            self.pdf_menu(id, point);
            return true;
        }
        let shown = self.section.get();
        let target = match id {
            PAGE_FIRST..=PAGE_LAST => Some(Renaming::Page(shown, (id - PAGE_FIRST) as usize)),
            TOC_FIRST..=TOC_LAST => match self.toc_rows().into_iter().nth((id - TOC_FIRST) as usize).map(|r| r.kind) {
                Some(RowKind::Page { section, page }) => Some(Renaming::Page(section, page)),
                Some(RowKind::Folder { section: Some(s), .. }) => Some(Renaming::Section(s)),
                // A folder with no notes of its own holds no pages.
                _ => return true,
            },
            _ => None,
        };
        let rows: &[(u16, &str)] = match target {
            Some(Renaming::Page(..)) => {
                &[(NEW_PAGE, "New page"), (NEW_SUBPAGE, "New subpage"), (0, ""), (RENAME_TAB, "Rename page")]
            }
            Some(Renaming::Section(_)) => &[(NEW_PAGE, "New page"), (0, ""), (RENAME_TAB, "Rename section")],
            None => &[(NEW_PAGE, "New page")],
        };
        let choice = self.popup_rows(rows, point);
        match (choice, target) {
            (NEW_PAGE, Some(Renaming::Page(s, p))) => self.add_page(s, Some(p), false),
            (NEW_SUBPAGE, Some(Renaming::Page(s, p))) => self.add_page(s, Some(p), true),
            (NEW_PAGE, Some(Renaming::Section(s))) => self.add_page(s, None, false),
            (NEW_PAGE, None) => self.add_page(shown, None, false),
            (RENAME_TAB, Some(what)) => self.rename_prompt(id, what),
            _ => {}
        }
        true
    }
    /// A menu of these commands at `point`, and which one was chosen. It is
    /// drawn like the other menus, from the popup list.
    pub(super) unsafe fn popup_rows(&self, rows: &[(u16, &str)], point: POINT) -> u16 {
        let menu = CreatePopupMenu();
        let bg = CreateSolidBrush(rgb(menu_colors(self.dark.get()).panel));
        let info = MENUINFO { cbSize: size_of::<MENUINFO>() as _, fMask: MIM_BACKGROUND, hbrBack: bg, ..zeroed() };
        SetMenuInfo(menu, &info);
        self.popup.borrow_mut().clear();
        for &(cmd, label) in rows {
            let n = {
                let mut popup = self.popup.borrow_mut();
                popup.push((label.to_owned(), false));
                popup.len()
            };
            AppendMenuW(menu, MF_OWNERDRAW | if cmd == 0 { MF_DISABLED } else { 0 }, cmd as _, n as _);
        }
        let mut at = point;
        ClientToScreen(self.hwnd, &mut at);
        let choice =
            TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, 0, self.hwnd, null())
                as u16;
        DestroyMenu(menu);
        DeleteObject(bg);
        self.popup.borrow_mut().clear();
        self.hover.set(0);
        self.redraw();
        choice
    }
    /// Adds an empty page to section `si`: after page `after` (past its
    /// subpages), or as its subpage with `sub`, or at the end. The page opens
    /// and its name is asked for.
    pub unsafe fn add_page(&self, si: usize, after: Option<usize>, sub: bool) {
        let root = self.vault.borrow().clone();
        let closed = self.notebook.borrow().get(si).is_some_and(|s| s.closed);
        if closed {
            self.message("This section has a different password and wasn't opened, so it can't take a new page.", MB_ICONINFORMATION);
            return;
        }
        let added = book::add_page(&mut self.notebook.borrow_mut(), si, after, sub, root.as_deref());
        let Some(at) = added else { return };
        self.renamed.set(true);
        self.schedule_draft();
        self.show_page(si, at);
        // Ask for its name, over its tab or its row in the tree.
        let id = if self.toc_open.get() {
            self.toc_rows()
                .iter()
                .position(|r| matches!(r.kind, RowKind::Page { section, page } if (section, page) == (si, at)))
                .map(|i| TOC_FIRST + i as u16)
        } else {
            Some(PAGE_FIRST + at as u16)
        };
        if let Some(id) = id {
            self.rename_prompt(id, Renaming::Page(si, at));
        }
        self.update();
    }
    /// Opens a box over the tab to type its new name in. Enter renames;
    /// Escape, or a click elsewhere, leaves it as it was.
    pub unsafe fn rename_prompt(&self, id: u16, what: Renaming) {
        self.close_rename();
        self.hide_tip();
        let current = {
            let sections = self.notebook.borrow();
            match what {
                Renaming::Section(i) => sections.get(i).map(|s| tabs::short_name(&s.name).to_owned()),
                Renaming::Page(s, p) => sections.get(s).and_then(|s| s.pages.get(p)).map(|p| p.title.clone()),
            }
        };
        let Some(current) = current else { return };
        self.renaming.set(Some((id, what)));
        let Some(r) = self.rename_rect() else {
            self.renaming.set(None);
            return;
        };
        let h = CreateWindowExW(
            0,
            w!("EDIT"),
            wide(&current).as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | ES_AUTOHSCROLL as u32,
            self.px(r.0),
            self.px(r.1),
            self.px(r.2),
            self.px(r.3),
            self.hwnd,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if h.is_null() {
            self.renaming.set(None);
            return;
        }
        SendMessageW(h, WM_SETFONT, self.small_font as _, 0);
        SendMessageW(h, EM_SETSEL, 0, -1);
        SetWindowPos(h, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        self.rename_box.set(h);
        SetFocus(h);
        self.redraw();
    }
    /// Where the rename box goes: over the tab, at least wide enough for a
    /// name, with room around it for its frame.
    fn rename_rect(&self) -> Option<Box2> {
        let (id, _) = self.renaming.get()?;
        let (w, h) = unsafe { self.dimensions() };
        let page = self.page(w, h);
        let (_, b) = self.notebook_buttons(w, page).into_iter().find(|v| v.0 == id)?;
        let width = b.2.max(180).min((w - b.0 - 12).max(60));
        Some(Box2(b.0 + 7, b.1 + (b.3 - 20) / 2, width - 14, 20))
    }
    /// The frame drawn around the rename box.
    fn rename_frame(&self) -> Option<Box2> {
        self.rename_rect().map(|r| Box2(r.0 - 7, r.1 - 4, r.2 + 14, r.3 + 8))
    }
    /// Moves the rename box with its tab when the window changes size.
    pub unsafe fn place_rename(&self) {
        let h = self.rename_box.get();
        if h.is_null() {
            return;
        }
        match self.rename_rect() {
            Some(r) => {
                SetWindowPos(h, HWND_TOP, self.px(r.0), self.px(r.1), self.px(r.2), self.px(r.3), SWP_NOACTIVATE);
            }
            None => self.close_rename(),
        }
    }
    /// Renames the tab from what was typed in the rename box.
    pub unsafe fn commit_rename(&self) {
        let h = self.rename_box.get();
        if h.is_null() {
            return;
        }
        let mut buf = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
        GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        let typed = unwide(&buf);
        let what = self.renaming.get().map(|v| v.1);
        self.close_rename();
        if let Some(what) = what {
            self.apply_rename(what, &typed);
        }
    }
    /// Closes the rename box without renaming.
    pub unsafe fn close_rename(&self) {
        let h = self.rename_box.replace(null_mut());
        self.renaming.set(None);
        if h.is_null() {
            return;
        }
        if GetFocus() == h {
            SetFocus(self.edit.get().0);
        }
        DestroyWindow(h);
        self.redraw();
    }
    /// Renames a section (keeping its groups) or a page, and the page's title
    /// line with it. The names are saved with the notebook.
    pub unsafe fn apply_rename(&self, what: Renaming, typed: &str) {
        let Some(name) = tabs::clean_name(typed) else { return };
        let root = self.vault.borrow().clone();
        let done = book::rename(&mut self.notebook.borrow_mut(), what, &name, root.as_deref(), &mut self.toc_folders.borrow_mut());
        match done {
            Renamed::Nothing => return,
            Renamed::VaultFolder => {
                self.message("This section is the vault's own folder. Rename the vault's folder in File Explorer.", MB_ICONINFORMATION);
                return;
            }
            Renamed::Page(old, Some(e)) => {
                e.retitle(&old, &name);
            }
            Renamed::Section | Renamed::Page(..) => {}
        }
        self.renamed.set(true);
        self.schedule_draft();
        self.redraw();
        self.update();
    }
    /// After the pointer rests on a tab, shows its whole name below it: the
    /// groups or folders a section is in, or a name cut short.
    pub unsafe fn hover_changed(&self, id: u16) {
        self.hide_tip();
        if id != TOC_TAB && self.tab_name(id).is_some() {
            SetTimer(self.hwnd, TIP_TIMER, 600, None);
        }
    }
    pub unsafe fn show_tip(&self) {
        KillTimer(self.hwnd, TIP_TIMER);
        let id = self.hover.get();
        if id == TOC_TAB || !self.rename_box.get().is_null() {
            return;
        }
        let Some(text) = self.tab_name(id) else { return };
        let (w, h) = self.dimensions();
        let page = self.page(w, h);
        let all = if self.pdf.borrow().is_some() { self.buttons() } else { self.notebook_buttons(w, page) };
        let Some((_, b)) = all.into_iter().find(|v| v.0 == id) else { return };
        self.tip_at(&text, b.0 + b.2 / 2, b.1 + b.3 + 4);
    }
    /// Shows a label with its top center there.
    pub unsafe fn tip_at(&self, text: &str, x: i32, y: i32) {
        let tip = tip_window(self.hwnd);
        if tip.is_null() {
            return;
        }
        self.tip.set(tip);
        SetWindowLongPtrW(tip, GWLP_USERDATA, self.dpi as isize);
        SetWindowTextW(tip, wide(text).as_ptr());
        let (tw, th) = (self.px(label_width(text) + 22), self.px(30));
        let mut at = POINT { x: self.px(x) - tw / 2, y: self.px(y) };
        ClientToScreen(self.hwnd, &mut at);
        SetWindowPos(tip, HWND_TOPMOST, at.x.max(0), at.y, tw, th, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        InvalidateRect(tip, null(), 1);
    }
    pub unsafe fn hide_tip(&self) {
        KillTimer(self.hwnd, TIP_TIMER);
        let tip = self.tip.get();
        if !tip.is_null() {
            ShowWindow(tip, SW_HIDE);
        }
    }

    /// Widens the window for the page tabs, so the page keeps its width, and
    /// narrows it again when they go. A maximized window keeps its size.
    pub unsafe fn fit_sidebar(&self) {
        let shown = self.bars().1;
        if self.sidebar_shown.replace(shown) == shown {
            return;
        }
        if IsZoomed(self.hwnd) != 0 || IsIconic(self.hwnd) != 0 {
            if !shown {
                self.widened.set(0);
            }
            return;
        }
        let mut r: RECT = zeroed();
        if GetWindowRect(self.hwnd, &mut r) == 0 {
            return;
        }
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        if shown {
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as _;
            if GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut info) == 0 {
                return;
            }
            let work = info.rcWork;
            let extra = self.px(SIDEBAR).min(work.right - work.left - width).max(0);
            if extra == 0 {
                return;
            }
            // Grow to the right, or move left where the screen ends.
            let left = (r.left - (r.right + extra - work.right).max(0)).max(work.left);
            self.widened.set(extra);
            SetWindowPos(
                self.hwnd,
                null_mut(),
                left,
                r.top,
                width + extra,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        } else {
            let extra = self.widened.replace(0);
            if extra > 0 {
                SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    (width - extra).max(self.px(MIN_WIDTH)),
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    /// Section tabs: their width follows the name, shrinking when many share
    /// the window.
    fn section_boxes(&self, w: i32, page: Box2) -> Vec<(u16, Box2)> {
        // The first tab lines up with the page's left edge: past the sidebar
        // when it shows, at the window's edge when not.
        let left = if self.bars().1 { SIDEBAR } else { 0 };
        let sections = self.notebook.borrow();
        let room = (w - left - 14).max(1);
        let count = sections.len().min((SECTION_LAST - SECTION_FIRST + 1) as usize);
        // When the strip is crowded, keep the current tab and its neighbours
        // reachable. Measure only the visible names while moving the mouse.
        let visible = count.min((room / 52).max(3) as usize);
        let first = self.section.get().saturating_sub(visible / 2).min(count - visible);
        let wants: Vec<i32> = sections
            .iter()
            .skip(first)
            .take(visible)
            .map(|s| {
                (unsafe { label_width(tabs::short_name(&s.name)) } + 28)
                    .clamp(48, 240)
            })
            .collect();
        let total: i32 = wants.iter().sum();
        let spare = (room - 40 * visible as i32).max(0);
        let scale = if total > room { spare as f64 / (total - 40 * visible as i32).max(1) as f64 } else { 1. };
        let mut x = left;
        let y = page.1 - 27;
        wants
            .iter()
            .enumerate()
            .map(|(i, &want)| {
                let width = if visible < count {
                    room * (i + 1) as i32 / visible as i32 - (x - left)
                } else {
                    40 + ((want - 40) as f64 * scale) as i32
                };
                let b = (SECTION_FIRST + (first + i) as u16, Box2(x, y, width, 27));
                x += width;
                b
            })
            .collect()
    }
    /// The Table of Contents tab, in the strip above the sidebar. It is
    /// always there to point at, but drawn only while pointed at or open.
    fn toc_box(&self, page: Box2) -> Option<Box2> {
        let (tabs, side) = self.bars();
        // Align its left edge with the page tabs and meet the first section.
        (tabs && side).then(|| Box2(8, page.1 - 27, SIDEBAR - 8, 27))
    }
    /// Page tabs that are in view, scrolled by the mouse wheel, or the rows
    /// of the Table of Contents while it is open.
    fn page_boxes(&self, page: Box2) -> Vec<(u16, Box2)> {
        let top = page.1 + 10 - self.page_scroll.get();
        if self.toc_open.get() {
            let count = self.toc_rows().len();
            return (0..count)
                .map(|i| {
                    (TOC_FIRST + i as u16, Box2(8, top + i as i32 * (TOC_ROW + TOC_GAP), SIDEBAR - 16, TOC_ROW))
                })
                .filter(|(_, b)| b.1 >= page.1 + 2 && b.1 + b.3 <= page.1 + page.3 - 2)
                .take((TOC_LAST - TOC_FIRST) as usize + 1)
                .collect();
        }
        let sections = self.notebook.borrow();
        let Some(section) = sections.get(self.section.get()) else {
            return vec![];
        };
        section
            .pages
            .iter()
            .enumerate()
            .map(|(i, _)| {
                (
                    PAGE_FIRST + i as u16,
                    Box2(8, top + i as i32 * (ROW + ROW_GAP), SIDEBAR - 8, ROW),
                )
            })
            .filter(|(_, b)| b.1 >= page.1 + 2 && b.1 + b.3 <= page.1 + page.3 - 2)
            .take((PAGE_LAST - PAGE_FIRST) as usize + 1)
            .collect()
    }
    /// The name of the section or page under the pointer, for the status bar.
    pub(crate) fn tab_name(&self, id: u16) -> Option<String> {
        if self.pdf.borrow().is_some() {
            // The tools that show just an icon, which a document has others for.
            return pdf_view::slot(id).filter(|(slot, icon)| slot.2.is_empty() && !icon.is_empty()).map(|(slot, _)| slot.3.into());
        }
        let sections = self.notebook.borrow();
        match id {
            SECTION_FIRST..=SECTION_LAST => {
                sections.get((id - SECTION_FIRST) as usize).map(|s| s.name.clone())
            }
            PAGE_FIRST..=PAGE_LAST => sections
                .get(self.section.get())?
                .pages
                .get((id - PAGE_FIRST) as usize)
                .map(|p| p.title.clone()),
            TOC_TAB => Some(TOC_LABEL.into()),
            TOC_FIRST..=TOC_LAST => {
                drop(sections);
                let row = self.toc_rows().into_iter().nth((id - TOC_FIRST) as usize)?;
                match row.kind {
                    RowKind::Folder { section: Some(s), .. } => self.notebook.borrow().get(s).map(|s| s.name.clone()),
                    _ => Some(row.label),
                }
            }
            _ => None,
        }
    }
    /// Hit boxes for the tabs.
    pub(super) fn notebook_buttons(&self, w: i32, page: Box2) -> Vec<(u16, Box2)> {
        let (tabs, side) = self.bars();
        let mut v = vec![];
        if tabs {
            v.extend(self.section_boxes(w, page));
        }
        if let Some(b) = self.toc_box(page) {
            v.push((TOC_TAB, b));
        }
        if side && self.pdf.borrow().is_some() {
            v.extend(self.pdf_boxes(page));
        } else if side {
            v.extend(self.page_boxes(page));
        }
        v
    }
    /// Scrolls the sidebar so the page shown is in view.
    unsafe fn reveal_current(&self) {
        let (w, h) = self.dimensions();
        let page = self.page(w, h);
        let (_, pitch, i) = self.sidebar_rows();
        let y = 10 + i as i32 * pitch;
        let scroll = self.page_scroll.get();
        if y < scroll {
            self.page_scroll.set((y - 10).max(0));
        } else if y + pitch > scroll + page.3 - 4 {
            self.page_scroll.set(y + pitch - page.3 + 14);
        }
    }
    /// Scrolls the page tabs with the mouse wheel. Returns false when the
    /// pointer is not over them.
    pub unsafe fn wheel_pages(&self, m: &MSG) -> bool {
        if !self.bars().1 {
            return false;
        }
        let mut pt = POINT {
            x: m.lParam as i16 as i32,
            y: (m.lParam >> 16) as i16 as i32,
        };
        ScreenToClient(self.hwnd, &mut pt);
        let (w, h) = self.dimensions();
        let page = self.page(w, h);
        let (x, y) = (pt.x * 96 / self.dpi, pt.y * 96 / self.dpi);
        if !(0..SIDEBAR).contains(&x) || y < page.1 || y >= page.1 + page.3 {
            return false;
        }
        self.close_rename();
        self.hide_tip();
        let (pitch, most) = if self.pdf.borrow().is_some() {
            self.pdf_side(page)
        } else {
            let (count, pitch, _) = self.sidebar_rows();
            (pitch, (20 + count * pitch - page.3).max(0))
        };
        let delta = (m.wParam >> 16) as i16 as i32;
        self.page_scroll
            .set((self.page_scroll.get() - delta * pitch.max(30) * 3 / 120).clamp(0, most));
        self.redraw();
        true
    }

    /// Draws the section tabs above the page and the page tabs on its left.
    pub(super) unsafe fn draw_notebook(&self, c: &Canvas, w: i32, page: Box2) {
        let (tabs, side) = self.bars();
        if !tabs && !side {
            return;
        }
        if self.pdf.borrow().is_some() {
            return self.draw_pdf_side(c, page);
        }
        // The active tab joins the page in both themes.
        let dark = self.dark.get();
        let pick = |a, b| if dark { a } else { b };
        let ink = pick(0xf5f5f5, 0xe9f0fc);
        let paper = pick(0x1f1f1f, 0xffffff);
        // The Table of Contents tab and the sidebar's rows.
        let row_fill = pick(crate::shared::DARK_ROW, 0x26334b);
        let paper_ink = pick(0xfafafa, 0x1b2430);
        let line = pick(0x2a2a2a, 0x26334b);
        let hover = pick(crate::shared::DARK_ROW, 0x26334b);
        // Rows in the sidebar have squarer corners in dark mode.
        let corner = pick(3, 5) as i32;
        let accent = pick(0x76caff, 0x71a7ff);
        let hot = self.hover.get();
        let sections = self.notebook.borrow();
        let shown = self.section.get();
        // A tab: rounded top, square bottom, no bottom edge. It stands on the
        // strip's border, and the active one joins the page.
        let tab = |b: Box2, active: bool, fill: u32| {
            let edge = if active { accent } else { line };
            c.round(b, edge, 6);
            c.fill(Box2(b.0, b.1 + b.3 - 6, b.2, 6), edge);
            c.round(Box2(b.0 + 1, b.1 + 1, b.2 - 2, b.3 - 1), fill, 5);
            c.fill(Box2(b.0 + 1, b.1 + b.3 - 6, b.2 - 2, 6), fill);
            if !active {
                c.fill(Box2(b.0, b.1 + b.3 - 1, b.2, 1), line);
            }
        };
        // The Table of Contents tab shows only while pointed at or open.
        let toc_open = self.toc_open.get();
        if let Some(b) = self.toc_box(page).filter(|_| toc_open || hot == TOC_TAB) {
            tab(b, toc_open, row_fill);
            c.text(b, TOC_LABEL, 12, if toc_open && dark { paper_ink } else { ink }, 400, "Segoe UI", DT_CENTER);
        }
        for (id, b) in if tabs { self.section_boxes(w, page) } else { vec![] } {
            let i = (id - SECTION_FIRST) as usize;
            let Some(s) = sections.get(i) else { continue };
            let active = i == shown;
            if active {
                tab(b, true, paper);
            } else if dark {
                // Leave the continuous glass strip visible through idle tabs.
                // Short dividers separate labels without gaps in the hit boxes.
                if hot == id {
                    c.round(Box2(b.0, b.1, b.2, b.3 - 1), 0x1c2028, 6);
                } else if i > 0 && i - 1 != shown && hot != id - 1 {
                    c.fill(Box2(b.0, b.1 + 6, 1, b.3 - 12), 0x373b43);
                }
            } else {
                tab(b, false, if hot == id { hover } else { 0x1a273a });
            }
            let text = Box2(b.0 + 14, b.1, b.2 - 28, b.3);
            // The section's own name; its groups show in its tooltip.
            let name = tabs::short_name(&s.name);
            c.text(text, name, 12, if active { paper_ink } else { ink }, 400, "Segoe UI", DT_CENTER);
        }
        if !side {
            self.draw_rename_frame(c, accent);
            return;
        }
        // Light notebook navigation stays sapphire, including the current row.
        let (paper, paper_ink) = if dark { (row_fill, paper_ink) } else { (hover, ink) };
        c.fill(Box2(SIDEBAR - 1, page.1, 1, page.3), line);
        let Some(section) = sections.get(shown) else { return };
        // Keep the page tabs inside their strip when scrolled.
        let dc = c.dc;
        let saved = SaveDC(dc);
        let clip = c.rect(Box2(0, page.1, SIDEBAR, page.3));
        IntersectClipRect(dc, clip.left, clip.top, clip.right, clip.bottom);
        if toc_open {
            // The tree: folders with a chevron, open or closed, then pages.
            let rows = {
                let input: Vec<(&str, Vec<(&str, i32)>)> = sections
                    .iter()
                    .map(|s| (s.name.as_str(), s.pages.iter().map(|p| (p.title.as_str(), p.level)).collect()))
                    .collect();
                tabs::rows(&input, &self.toc_folders.borrow())
            };
            for (id, b) in self.page_boxes(page) {
                let Some(row) = rows.get((id - TOC_FIRST) as usize) else { continue };
                let indent = row.depth as i32 * 14;
                let text = Box2(b.0 + 28 + indent, b.1, b.2 - 34 - indent, b.3);
                match &row.kind {
                    RowKind::Folder { open, .. } => {
                        if hot == id {
                            c.round(b, hover, corner);
                        }
                        let chevron = if *open { "\u{e70d}" } else { "\u{e76c}" };
                        c.glyph(Box2(b.0 + 6 + indent, b.1, 16, b.3), chevron, 9, ink);
                        c.text(text, &row.label, 12, ink, 400, "Segoe UI", DT_LEFT);
                    }
                    RowKind::Page { section: si, page: pi } => {
                        let active = (*si, *pi) == (shown, section.current);
                        if active {
                            // Keep a narrow accent on the selected row.
                            c.round(b, accent, corner);
                            c.round(Box2(b.0 + 3, b.1, b.2 - 3, b.3), paper, corner);
                            c.fill(Box2(b.0 + 3, b.1, 5, b.3), paper);
                        } else if hot == id {
                            c.round(b, hover, corner);
                        }
                        let color = if active { paper_ink } else { ink };
                        let level = sections.get(*si).and_then(|s| s.pages.get(*pi)).map_or(1, |p| p.level);
                        if level > 1 {
                            c.italic(text, &row.label, 12, color, DT_LEFT);
                        } else {
                            c.text(text, &row.label, 12, color, 400, "Segoe UI", DT_LEFT);
                        }
                    }
                }
            }
            RestoreDC(dc, saved);
            self.draw_rename_frame(c, accent);
            return;
        }
        for (id, b) in self.page_boxes(page) {
            let i = (id - PAGE_FIRST) as usize;
            let Some(p) = section.pages.get(i) else { continue };
            let active = i == section.current;
            // Rows are as wide as the Table of Contents' rows, rounded on
            // every corner and clear of the page. The page shown keeps its
            // own color (with a blue outline in dark mode); the one under
            // the pointer lights up like a Table of Contents row.
            let row = Box2(b.0, b.1, b.2 - 8, b.3);
            if active && dark {
                c.outlined(row, accent, paper, corner);
            } else if active {
                c.round(row, paper, 5);
            } else if hot == id {
                c.round(row, hover, corner);
            }
            let indent = 14 * (p.level - 1).clamp(0, 2);
            let text = Box2(b.0 + 12 + indent, b.1, b.2 - 20 - indent, b.3);
            let color = if active { paper_ink } else { ink };
            if p.level > 1 {
                c.italic(text, &p.title, 12, color, DT_LEFT);
            } else {
                c.text(text, &p.title, 12, color, 400, "Segoe UI", DT_LEFT);
            }
        }
        RestoreDC(dc, saved);
        self.draw_rename_frame(c, accent);
    }
    /// The frame of the rename box, in the colors of the Find box.
    unsafe fn draw_rename_frame(&self, c: &Canvas, accent: u32) {
        if self.rename_box.get().is_null() {
            return;
        }
        let Some(f) = self.rename_frame() else { return };
        // The same color the box itself is given.
        let inside = menu_colors(self.dark.get()).side;
        c.outlined(f, accent, inside, 6);
    }

    /// Every page as one document, each page starting on a new page.
    pub unsafe fn capture_notebook(&self, ext: &str) -> files::Result<Content> {
        let mut docs = vec![];
        for p in self.notebook.borrow().iter().flat_map(|s| &s.pages) {
            docs.push(match p.editor {
                Some(e) if p.note.is_some() => self.page_edited(p, e)?,
                _ => self.page_blocks(p)?,
            });
        }
        let mut doc = onenote::combine(&docs);
        if matches!(ext, "docx" | "odt" | "pdf") {
            return Ok(Content::Document(doc));
        }
        // RTF and text come from Rich Edit: convert through a hidden one,
        // with placed pictures in the text.
        for b in doc.iter_mut() {
            if let odt::Block::Para(p) = b {
                p.extra.note_at = None;
                for pic in &mut p.extra.images {
                    pic.at = None;
                }
            }
        }
        let (e, _, _, _) = Self::make_editor(self.hwnd, &doc)?;
        let out = e.export_for(ext);
        DestroyWindow(e.0);
        out
    }
    /// The notebook's sections with each page as it is now. An ordinary
    /// document is one section with one page, both named after the document.
    pub unsafe fn capture_sections(&self) -> files::Result<Vec<onenote::Section>> {
        if !self.in_notebook() {
            let name = book::save_name(self.path.borrow().as_deref(), self.autosave.recovered.borrow().as_deref());
            let doc = Self::capture_editor(self.edit.get(), &self.objects.borrow())?;
            return Ok(onenote::one_page(&name, &name, doc));
        }
        book::capture(&self.notebook.borrow(), |p, e| self.page_edited(p, *e))
    }
    /// A page as it is now, with what wasn't changed as it was read.
    unsafe fn page_edited(&self, p: &NotePage, e: Editor) -> files::Result<odt::Text> {
        let Some(shown) = &p.view.shown else { return self.page_blocks(p) };
        let mut read = p.blocks.clone();
        super::floats::take_placed(&mut read);
        let mut blocks = onenote::unedited(self.page_text(p, e)?, shown, &read, p.note.is_some());
        super::floats::give_placed(&mut blocks, &p.view.floats);
        Ok(blocks)
    }
    /// Saves a OneNote notebook to the files it was opened from, as the user
    /// chose to: that also puts back the earlier versions of pages shown.
    pub unsafe fn save_notebook_here(&self) -> Result<(), onenote_write::NotSaved> {
        self.save_notebook(true)
    }
    /// Saves it; without `asked`, those pages stay as they are in the file.
    pub unsafe fn save_notebook(&self, asked: bool) -> Result<(), onenote_write::NotSaved> {
        let Some(path) = self.path.borrow().clone() else { return Err("Choose a file for the notebook.".into()) };
        let now = self.capture_sections()?;
        book::save_in_place(&mut self.notebook.borrow_mut(), now, &path, self.password.borrow().as_ref(), self.rekeyed.get(), asked)
    }
    /// Saves it, and asks before a page takes the place of what another
    /// window or program wrote. False if it wasn't saved.
    pub unsafe fn save_notebook_asking(&self, asked: bool) -> bool {
        loop {
            match if asked { self.save_notebook_here() } else { self.save_notebook(false) } {
                Ok(()) => return true,
                Err(onenote_write::NotSaved::Changed(pages)) => {
                    let why = onenote_write::NotSaved::Changed(pages.clone());
                    let ask = format!("{why}\n\n{} To leave the file as it is, choose No. Save as keeps yours in another file.", onenote_write::ask_about(&pages).1);
                    if self.message(&ask, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
                        return false;
                    }
                    book::accept_changed_pages(&mut self.notebook.borrow_mut(), &pages);
                }
                Err(err) => {
                    self.message(&err.to_string(), MB_ICONERROR);
                    return false;
                }
            }
        }
    }
    /// Writes the vault's changed notes back to their files. Asks before it
    /// replaces a note another program has changed.
    pub unsafe fn save_vault_notes(&self) -> bool {
        let Some(root) = self.vault.borrow().clone() else { return false };
        let changed = book::notes_changed_elsewhere(&self.notebook.borrow());
        if !changed.is_empty() {
            let names: Vec<String> = changed.iter().take(5).map(|p| p.display().to_string()).collect();
            let more = if changed.len() > 5 { format!("\nand {} more", changed.len() - 5) } else { String::new() };
            let ask = format!("Another program has changed, moved or deleted these notes since you opened them:\n\n{}{more}\n\nWrite yours there? A copy of any other version goes to the History folder.", names.join("\n"));
            if self.message(&ask, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
                return false;
            }
            if !book::accept_changed_notes(&mut self.notebook.borrow_mut()) {
                self.message("The other version could not be copied to the History folder, so nothing was saved.", MB_ICONERROR);
                return false;
            }
        }
        let done = book::save_notes(&mut self.notebook.borrow_mut(), &root, |p, e| self.page_edited(p, *e));
        let said = match done {
            Ok(said) => said,
            Err(err) => {
                self.message(&err, MB_ICONERROR);
                return false;
            }
        };
        self.renamed.set(false);
        self.reset_draft(Some(&root));
        self.note.replace(said);
        SetTimer(self.hwnd, 3, 3000, None);
        self.update();
        true
    }
    /// Remembers what the page shown gives back before it is edited.
    unsafe fn remember_shown(&self) {
        let shown = {
            let sections = self.notebook.borrow();
            let Some(p) = sections.get(self.section.get()).and_then(|s| s.pages.get(s.current)) else { return };
            if p.view.shown.is_some() {
                return;
            }
            p.editor.and_then(|e| self.page_text(p, e).ok())
        };
        if let Some(s) = self.notebook.borrow_mut().get_mut(self.section.get()) {
            let i = s.current;
            s.pages[i].view.shown = shown;
        }
    }
    /// A page as it is now, its placed pictures included.
    unsafe fn page_blocks(&self, p: &NotePage) -> files::Result<odt::Text> {
        let Some(e) = p.editor else { return Ok(p.blocks.clone()) };
        let mut doc = self.page_text(p, e)?;
        super::floats::give_placed(&mut doc, &p.view.floats);
        Ok(doc)
    }
    /// What a page's editor and its text areas hold now.
    unsafe fn page_text(&self, p: &NotePage, e: Editor) -> files::Result<odt::Text> {
        let shown = e.0 == self.edit.get().0;
        let mut doc = if shown { Self::capture_editor(e, &self.objects.borrow())? } else { Self::capture_editor(e, &p.view.objects)? };
        super::anchors::give(e, &mut doc);
        self.capture_areas(e, &mut doc)?;
        Ok(doc)
    }
    unsafe fn capture_editor(e: Editor, objects: &layout::Objects) -> files::Result<odt::Text> {
        let Content::Document(mut doc) = e.export_for("odt")? else {
            return Err("A OneNote page could not be read back.".into());
        };
        tools::capture_objects(e, &mut doc)?;
        objects.restore(&mut doc)?;
        Ok(doc)
    }
}

/// How wide a section name is in the tab's font, in 96-DPI pixels. The tab
/// boxes are worked out on every mouse move, so widths are remembered.
unsafe fn label_width(name: &str) -> i32 {
    thread_local! {
        static WIDTHS: RefCell<std::collections::HashMap<String, i32>> = RefCell::default();
    }
    if let Some(w) = WIDTHS.with(|m| m.borrow().get(name).copied()) {
        return w;
    }
    let dc = GetDC(null_mut());
    let f = font(12, 400, "Segoe UI");
    let old = SelectObject(dc, f);
    let text = wide(name);
    let mut size = SIZE { cx: 0, cy: 0 };
    GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32 - 1, &mut size);
    SelectObject(dc, old);
    DeleteObject(f);
    ReleaseDC(null_mut(), dc);
    // A pixel to spare, so the name is never cut short.
    let w = size.cx + 2;
    WIDTHS.with(|m| m.borrow_mut().insert(name.to_owned(), w));
    w
}

/// The tooltip window, made once: black with white text, like the Linux
/// version's tooltips. It never takes the pointer or the focus.
unsafe fn tip_window(owner: HWND) -> HWND {
    thread_local! {
        static TIP: Cell<HWND> = const { Cell::new(null_mut()) };
    }
    let made = TIP.with(|t| t.get());
    if !made.is_null() && IsWindow(made) != 0 {
        return made;
    }
    unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = zeroed();
                let dc = BeginPaint(h, &mut ps);
                let mut r: RECT = zeroed();
                GetClientRect(h, &mut r);
                let brush = CreateSolidBrush(0);
                FillRect(dc, &r, brush);
                DeleteObject(brush);
                let dpi = (GetWindowLongPtrW(h, GWLP_USERDATA) as i32).max(96);
                let f = font(12 * dpi / 96, 400, "Segoe UI");
                let old = SelectObject(dc, f);
                SetBkMode(dc, TRANSPARENT as _);
                SetTextColor(dc, 0xffffff);
                let mut buf = vec![0u16; GetWindowTextLengthW(h) as usize + 1];
                GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
                DrawTextW(dc, buf.as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
                SelectObject(dc, old);
                DeleteObject(f);
                EndPaint(h, &ps);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(h, msg, w, l)
    }
    let class = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: GetModuleHandleW(null()),
        lpszClassName: w!("WordpadPlusPlusTip"),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..zeroed()
    };
    RegisterClassW(&class);
    let h = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
        class.lpszClassName,
        null(),
        WS_POPUP,
        0,
        0,
        10,
        10,
        owner,
        null_mut(),
        class.hInstance,
        null(),
    );
    TIP.with(|t| t.set(h));
    h
}
