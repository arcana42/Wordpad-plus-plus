//! OneNote notebooks: section tabs in place of the ruler, and page tabs on the
//! left, or the Table of Contents tree in their place. Each page has its own Rich
//! Edit control, made the first time the page is shown, so its undo history
//! and changes stay with it. Saving writes every page into one document.
use super::*;
use crate::onenote;
use crate::tabs::{self, RowKind};

/// What a rename is for: a section's tab, or a page's (section, page).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Renaming {
    Section(usize),
    Page(usize, usize),
}

/// A section: a tab along the top.
pub struct NoteSection {
    pub name: String,
    pub color: Option<u32>,
    pub pages: Vec<NotePage>,
    /// The page last shown in this section.
    pub current: usize,
}
pub(super) type PictureState = (Vec<layout::Picture>, Option<(usize, layout::Extra)>);
/// A page: a tab on the left.
pub struct NotePage {
    pub title: String,
    pub level: i32,
    /// The page as read, until its editor is made.
    pub blocks: odt::Text,
    pub editor: Option<Editor>,
    /// Layout kept outside the editor, while the page is not shown.
    pub objects: layout::Objects,
    /// The note file, for a page of an Obsidian vault.
    pub note: Option<crate::obsidian::Note>,
    /// Pictures placed freely on the page, once its editor is made, and
    /// earlier states of them to undo, each with the paragraph to restore
    /// when a picture was taken out of the text: where it is and its layout.
    pub floats: Vec<layout::Picture>,
    pub float_undo: Vec<PictureState>,
    pub float_redo: Vec<PictureState>,
    /// The title line changed while the page was not open, so a vault saves
    /// the note from its blocks.
    pub retitled: bool,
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
                .any(|p| p.editor.is_some_and(|e| e.dirty()))
    }
    pub unsafe fn set_clean(&self) {
        self.renamed.set(false);
        for a in self.areas.borrow().iter() { a.editor.msg(EM_SETMODIFY, 0, 0); }
        self.edit.get().msg(EM_SETMODIFY, 0, 0);
        for p in self.notebook.borrow().iter().flat_map(|s| &s.pages) {
            if let Some(e) = p.editor {
                e.msg(EM_SETMODIFY, 0, 0);
            }
        }
    }
    pub fn in_notebook(&self) -> bool {
        !self.notebook.borrow().is_empty()
    }
    /// The ruler, unless a notebook's tabs take its place.
    pub fn ruler_shown(&self) -> bool {
        self.ruler.get() && !self.in_notebook()
    }
    /// Whether the section tabs and the sidebar are shown. The sidebar
    /// shows in any notebook, one page or many, unless View, Sidebar hides it.
    pub fn bars(&self) -> (bool, bool) {
        let notebook = self.in_notebook();
        (notebook && self.tabs.get(), notebook && self.show_pages.get())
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
        self.drawing.take();
        let mut notes = notes.map(|n| n.into_iter().map(|s| s.into_iter()).collect::<Vec<_>>());
        let mut list: Vec<NoteSection> = sections
            .into_iter()
            .enumerate()
            .map(|(i, s)| NoteSection {
                name: s.name,
                color: s.color,
                current: 0,
                pages: s
                    .pages
                    .into_iter()
                    .map(|p| NotePage {
                        title: p.title,
                        level: p.level,
                        blocks: p.blocks,
                        editor: None,
                        objects: layout::Objects::default(),
                        note: notes.as_mut().and_then(|n| n.get_mut(i)?.next()),
                        floats: vec![],
                        float_undo: vec![],
                        float_redo: vec![],
                        retitled: false,
                    })
                    .collect(),
            })
            .collect();
        let focus = if list.get(focus.0).is_some_and(|s| focus.1 < s.pages.len()) { focus } else { (0, 0) };
        if let Some(s) = list.get_mut(focus.0) {
            s.current = focus.1;
        }
        let first_name = list.get(focus.0).map(|s| s.name.clone()).unwrap_or_default();
        let Some(first) = list.get_mut(focus.0).and_then(|s| s.pages.get_mut(focus.1)) else {
            return;
        };
        let (e, objects, floats, areas) = match Self::make_editor(self.hwnd, &first.blocks) {
            Ok(v) => v,
            Err(err) => {
                self.message(&err, MB_ICONERROR);
                return;
            }
        };
        first.editor = Some(e);
        first.floats = floats;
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
    }
    /// Closes the notebook's pages, except the one shown, which the caller
    /// replaces.
    pub unsafe fn leave_notebook(&self) {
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
        let e = Editor::create(parent, Content::Document(doc))?;
        super::floats::attach(e);
        match super::areas::Area::load(parent, e.0, areas) {
            Ok(areas) => Ok((e, objects, floats, areas)),
            Err(err) => { DestroyWindow(e.0); Err(err) }
        }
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
                    p.objects = objects;
                    p.floats = floats;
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
            p.objects = parked;
        }
        let target = &mut sections[section].pages[page];
        let e = target.editor.unwrap();
        self.objects.replace(std::mem::take(&mut target.objects));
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
        if !self.bars().1 || !(0..SIDEBAR).contains(&x) || y < page.1 || y >= page.1 + page.3 {
            return false;
        }
        self.close_rename();
        self.hide_tip();
        let id = self.hit(point);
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
        // Drawn like the other menus, from the popup list.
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
    /// Adds an empty page to section `si`: after page `after` (past its
    /// subpages), or as its subpage with `sub`, or at the end. The page opens
    /// and its name is asked for.
    pub unsafe fn add_page(&self, si: usize, after: Option<usize>, sub: bool) {
        let root = self.vault.borrow().clone();
        let at = {
            let mut sections = self.notebook.borrow_mut();
            let Some(s) = sections.get_mut(si) else { return };
            let levels: Vec<i32> = s.pages.iter().map(|p| p.level).collect();
            let titles: Vec<&str> = s.pages.iter().map(|p| p.title.as_str()).collect();
            // In a vault the page is a new note beside the section's others.
            let folder = s.pages.iter().find_map(|p| p.note.as_ref()?.path.parent());
            let new = tabs::new_page(&levels, &titles, after, sub, root.as_deref().map(|r| (r, folder)));
            let at = new.at;
            s.pages.insert(
                at,
                NotePage {
                    title: new.title,
                    level: new.level,
                    blocks: new.blocks,
                    editor: None,
                    objects: layout::Objects::default(),
                    note: new.note,
                    floats: vec![],
                    float_undo: vec![],
                    float_redo: vec![],
                    retitled: true,
                },
            );
            if s.current >= at && s.pages.len() > 1 {
                s.current += 1;
            }
            at
        };
        self.renamed.set(true);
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
        match what {
            Renaming::Section(i) => {
                // A vault's own folder is not renamed from inside it.
                let root = self.vault.borrow().clone();
                let is_root = root.is_some_and(|root| {
                    self.notebook.borrow().get(i).is_some_and(|s| {
                        s.pages.iter().filter_map(|p| p.note.as_ref()).any(|n| n.path.parent() == Some(root.as_path()))
                    })
                });
                if is_root {
                    self.message(
                        "This section is the vault's own folder. Rename the vault's folder in File Explorer.",
                        MB_ICONINFORMATION,
                    );
                    return;
                }
                let changed = {
                    let mut sections = self.notebook.borrow_mut();
                    let mut names: Vec<String> = sections.iter().map(|s| s.name.clone()).collect();
                    let changed = tabs::rename_section(&mut names, i, &name);
                    if changed.is_some() {
                        for (s, n) in sections.iter_mut().zip(names) {
                            s.name = n;
                        }
                    }
                    changed
                };
                let Some((old, new)) = changed else { return };
                tabs::move_open_folders(&mut self.toc_folders.borrow_mut(), &old, &new);
            }
            Renaming::Page(si, pi) => {
                let (old, editor) = {
                    let mut sections = self.notebook.borrow_mut();
                    let Some(p) = sections.get_mut(si).and_then(|s| s.pages.get_mut(pi)) else { return };
                    if p.title == name {
                        return;
                    }
                    let old = std::mem::replace(&mut p.title, name.clone());
                    if p.editor.is_none() && tabs::retitle(&mut p.blocks, &old, &name) {
                        p.retitled = true;
                    }
                    (old, p.editor)
                };
                if let Some(e) = editor {
                    e.retitle(&old, &name);
                }
            }
        }
        self.renamed.set(true);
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
        let Some((_, b)) = self.notebook_buttons(w, page).into_iter().find(|v| v.0 == id) else { return };
        let tip = tip_window(self.hwnd);
        if tip.is_null() {
            return;
        }
        self.tip.set(tip);
        SetWindowLongPtrW(tip, GWLP_USERDATA, self.dpi as isize);
        SetWindowTextW(tip, wide(&text).as_ptr());
        let (tw, th) = (self.px(label_width(&text) + 22), self.px(30));
        let mut at = POINT { x: self.px(b.0 + b.2 / 2) - tw / 2, y: self.px(b.1 + b.3 + 4) };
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
        if side {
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
        let (count, pitch, _) = self.sidebar_rows();
        let most = (20 + count * pitch - page.3).max(0);
        let delta = (m.wParam >> 16) as i16 as i32;
        self.page_scroll
            .set((self.page_scroll.get() - delta * pitch * 3 / 120).clamp(0, most));
        self.redraw();
        true
    }

    /// Draws the section tabs above the page and the page tabs on its left.
    pub(super) unsafe fn draw_notebook(&self, c: &Canvas, w: i32, page: Box2) {
        let (tabs, side) = self.bars();
        if !tabs && !side {
            return;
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
            docs.push(self.page_blocks(p)?);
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
            // A recovered copy is named after the file it came from.
            let named = self.path.borrow().clone().or_else(|| self.autosave.recovered.borrow().clone());
            let name = named
                .as_deref()
                .and_then(onenote::save_name)
                .map_or_else(|| "Untitled".into(), |s| s.to_string_lossy().into_owned());
            let doc = Self::capture_editor(self.edit.get(), &self.objects.borrow())?;
            return Ok(onenote::one_page(&name, &name, doc));
        }
        let mut out = vec![];
        for s in self.notebook.borrow().iter() {
            let mut pages = vec![];
            for p in &s.pages {
                let blocks = self.page_blocks(p)?;
                pages.push(onenote::Page { title: p.title.clone(), level: p.level, blocks });
            }
            out.push(onenote::Section { name: s.name.clone(), color: s.color, pages });
        }
        Ok(out)
    }
    /// Writes the vault's changed notes back to their files.
    pub unsafe fn save_vault_notes(&self) -> bool {
        let Some(root) = self.vault.borrow().clone() else { return false };
        // Renamed tabs first move their folders and note files.
        let moved = {
            let mut sections = self.notebook.borrow_mut();
            let mut list: Vec<(String, Vec<(String, &mut crate::obsidian::Note)>)> = sections
                .iter_mut()
                .map(|s| {
                    let pages =
                        s.pages.iter_mut().filter_map(|p| Some((p.title.clone(), p.note.as_mut()?))).collect();
                    (s.name.clone(), pages)
                })
                .collect();
            crate::obsidian::apply_renames(&root, &mut list)
        };
        let moved = match moved {
            Ok(n) => n,
            Err(err) => {
                self.message(&err, MB_ICONERROR);
                return false;
            }
        };
        let mut saved = 0;
        for s in self.notebook.borrow_mut().iter_mut() {
            for p in s.pages.iter_mut() {
                // A page renamed but never opened is written from its blocks.
                if let (None, Some(note), true) = (p.editor, &p.note, p.retitled) {
                    let written = crate::obsidian::write_note(&p.blocks, note, &root)
                        .and_then(|text| files::write_bytes(&note.path, text.as_bytes()));
                    if let Err(err) = written {
                        self.message(&format!("{}: {err}", note.path.display()), MB_ICONERROR);
                        return false;
                    }
                    p.retitled = false;
                    saved += 1;
                    continue;
                }
                let (Some(e), Some(note)) = (p.editor, &p.note) else { continue };
                if !e.dirty() {
                    continue;
                }
                let doc = self.page_blocks(p);
                let written = doc
                    .and_then(|doc| crate::obsidian::write_note(&doc, note, &root))
                    .and_then(|text| files::write_bytes(&note.path, text.as_bytes()));
                if let Err(err) = written {
                    self.message(&format!("{}: {err}", note.path.display()), MB_ICONERROR);
                    return false;
                }
                e.msg(EM_SETMODIFY, 0, 0);
                saved += 1;
            }
        }
        self.renamed.set(false);
        self.reset_draft(Some(&root));
        self.note.replace(match saved {
            0 if moved > 0 => "Renamed in the vault".to_owned(),
            0 => "No notes changed".to_owned(),
            1 => "Saved 1 note".to_owned(),
            n => format!("Saved {n} notes"),
        });
        SetTimer(self.hwnd, 3, 3000, None);
        self.update();
        true
    }
    /// A page as it is now, its placed pictures included.
    unsafe fn page_blocks(&self, p: &NotePage) -> files::Result<odt::Text> {
        let mut doc = match p.editor {
            Some(e) if e.0 == self.edit.get().0 => Self::capture_editor(e, &self.objects.borrow())?,
            Some(e) => Self::capture_editor(e, &p.objects)?,
            None => return Ok(p.blocks.clone()),
        };
        super::floats::give_placed(&mut doc, &p.floats);
        if let Some(e) = p.editor { self.capture_areas(e, &mut doc)?; }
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
