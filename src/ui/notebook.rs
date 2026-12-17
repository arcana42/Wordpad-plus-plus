//! OneNote notebooks: section tabs in place of the ruler, and page tabs on the
//! left when a section has more than one page. Each page has its own Rich
//! Edit control, made the first time the page is shown, so its undo history
//! and changes stay with it. Saving writes every page into one document.
use super::*;
use crate::onenote;

/// A section: a tab along the top.
pub struct NoteSection {
    pub name: String,
    pub color: Option<u32>,
    pub pages: Vec<NotePage>,
    /// The page last shown in this section.
    pub current: usize,
}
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
    pub float_undo: Vec<(Vec<layout::Picture>, Option<(usize, layout::Extra)>)>,
}

/// Height of the section tabs and width of the page tabs, in 96 dpi pixels.
pub const TABS_HEIGHT: i32 = 34;
pub const SIDEBAR: i32 = 210;
// Sizes follow the Linux version's tabs.
const ROW: i32 = 34;
const ROW_GAP: i32 = 4;
const TAB_GAP: i32 = 4;

impl App {
    /// Unsaved changes in the document, or in any OneNote page.
    pub unsafe fn dirty(&self) -> bool {
        self.edit.get().dirty()
            || self
                .notebook
                .borrow()
                .iter()
                .flat_map(|s| &s.pages)
                .any(|p| p.editor.is_some_and(|e| e.dirty()))
    }
    pub unsafe fn set_clean(&self) {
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
    /// Whether the section tabs and the page tabs are shown.
    pub fn bars(&self) -> (bool, bool) {
        let sections = self.notebook.borrow();
        let tabs = !sections.is_empty() && self.tabs.get();
        let pages = sections.get(self.section.get()).map_or(0, |s| s.pages.len());
        (tabs, tabs && pages > 1)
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
                    })
                    .collect(),
            })
            .collect();
        let focus = if list.get(focus.0).is_some_and(|s| focus.1 < s.pages.len()) { focus } else { (0, 0) };
        if let Some(s) = list.get_mut(focus.0) {
            s.current = focus.1;
        }
        let Some(first) = list.get_mut(focus.0).and_then(|s| s.pages.get_mut(focus.1)) else {
            return;
        };
        let (e, objects, floats) = match Self::make_editor(self.hwnd, &first.blocks) {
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
        DestroyWindow(self.edit.replace(e).0);
        self.objects.replace(objects);
        self.notebook.replace(list);
        self.section.set(focus.0);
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
        self.reveal_page(focus.1);
        SetFocus(e.0);
        self.update();
    }
    /// Closes the notebook's pages, except the one shown, which the caller
    /// replaces.
    pub unsafe fn leave_notebook(&self) {
        let current = self.edit.get().0;
        for p in self.notebook.borrow().iter().flat_map(|s| &s.pages) {
            if let Some(e) = p.editor {
                if e.0 != current {
                    DestroyWindow(e.0);
                }
            }
        }
        self.notebook.borrow_mut().clear();
        self.vault.replace(None);
        self.section.set(0);
        self.page_scroll.set(0);
        self.fit_sidebar();
    }
    /// A page's editor, its layout, and its pictures placed freely, which
    /// are shown over the page rather than in the text.
    unsafe fn make_editor(
        parent: HWND,
        blocks: &odt::Text,
    ) -> files::Result<(Editor, layout::Objects, Vec<layout::Picture>)> {
        let mut doc = blocks.clone();
        let floats = super::floats::take_placed(&mut doc);
        let mut objects = layout::Objects::default();
        objects.project(&mut doc)?;
        let e = Editor::create(parent, Content::Document(doc))?;
        super::floats::attach(e);
        Ok((e, objects, floats))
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
                Ok((e, objects, floats)) => {
                    let p = &mut sections[section].pages[page];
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
            self.page_scroll.set(0);
        }
        self.section.set(section);
        self.fit_sidebar();
        self.reveal_page(page);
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
        self.tabs.set(!self.tabs.get());
        self.fit_sidebar();
        self.layout();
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
        // With page tabs shown, the section tabs start over the page, not
        // over the page tabs.
        let left = if self.bars().1 { SIDEBAR } else { 0 };
        let sections = self.notebook.borrow();
        let wants: Vec<i32> = sections
            .iter()
            .map(|s| {
                // The name, 14 pixels each side, and the color dot.
                (unsafe { label_width(&s.name) } + 28 + if s.color.is_some() { 16 } else { 0 }).clamp(48, 240)
            })
            .collect();
        let room = (w - left - 28 - TAB_GAP * wants.len() as i32).max(1);
        let total: i32 = wants.iter().sum();
        let scale = if total > room { room as f64 / total as f64 } else { 1. };
        let mut x = left + 14;
        let y = page.1 - 27;
        wants
            .iter()
            .enumerate()
            .map(|(i, &want)| {
                let width = ((want as f64 * scale) as i32).max(36);
                let b = (SECTION_FIRST + i as u16, Box2(x, y, width, 27));
                x += width + TAB_GAP;
                b
            })
            .take((SECTION_LAST - SECTION_FIRST) as usize + 1)
            .collect()
    }
    /// Page tabs that are in view, scrolled by the mouse wheel.
    fn page_boxes(&self, page: Box2) -> Vec<(u16, Box2)> {
        let sections = self.notebook.borrow();
        let Some(section) = sections.get(self.section.get()) else {
            return vec![];
        };
        let top = page.1 + 10 - self.page_scroll.get();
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
    pub(super) fn tab_name(&self, id: u16) -> Option<String> {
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
        if side {
            v.extend(self.page_boxes(page));
        }
        v
    }
    /// Scrolls the page tabs so page `i` is in view.
    unsafe fn reveal_page(&self, i: usize) {
        let (w, h) = self.dimensions();
        let page = self.page(w, h);
        let y = 10 + i as i32 * (ROW + ROW_GAP);
        let scroll = self.page_scroll.get();
        if y < scroll {
            self.page_scroll.set((y - 10).max(0));
        } else if y + ROW > scroll + page.3 - 4 {
            self.page_scroll.set(y + ROW - page.3 + 14);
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
        if x < 0 || x >= SIDEBAR || y < page.1 || y >= page.1 + page.3 {
            return false;
        }
        let count = self
            .notebook
            .borrow()
            .get(self.section.get())
            .map_or(0, |s| s.pages.len()) as i32;
        let most = (20 + count * (ROW + ROW_GAP) - page.3).max(0);
        let delta = (m.wParam >> 16) as i16 as i32;
        self.page_scroll
            .set((self.page_scroll.get() - delta * (ROW + ROW_GAP) * 3 / 120).clamp(0, most));
        self.redraw();
        true
    }

    /// Draws the section tabs above the page and the page tabs on its left.
    pub(super) unsafe fn draw_notebook(&self, c: &Canvas, w: i32, page: Box2) {
        let (tabs, side) = self.bars();
        if !tabs {
            return;
        }
        // The Linux version's palette and shapes: each tab is outlined in
        // the line color, the active one in the accent color and on paper.
        let dark = self.dark.get();
        let pick = |a, b| if dark { a } else { b };
        let ink = pick(0xfafafa, 0xe9f0fc);
        let field = pick(0x202020, 0x1a273a);
        let paper = pick(0x1f1f1f, 0xffffff);
        let paper_ink = pick(0xfafafa, 0x1b2430);
        let line = pick(0x414141, 0x26334b);
        let hover = pick(0x414141, 0x26334b);
        let accent = pick(0x76caff, 0x71a7ff);
        let hot = self.hover.get();
        let sections = self.notebook.borrow();
        let shown = self.section.get();
        for (id, b) in self.section_boxes(w, page) {
            let i = (id - SECTION_FIRST) as usize;
            let Some(s) = sections.get(i) else { continue };
            let active = i == shown;
            let fill = if active {
                paper
            } else if hot == id {
                hover
            } else {
                field
            };
            let edge = if active { accent } else { line };
            // Rounded top, square bottom, no bottom edge: the tab stands on
            // the strip's border, and the active one joins the page.
            c.round(b, edge, 6);
            c.fill(Box2(b.0, b.1 + b.3 - 6, b.2, 6), edge);
            c.round(Box2(b.0 + 1, b.1 + 1, b.2 - 2, b.3 - 1), fill, 5);
            c.fill(Box2(b.0 + 1, b.1 + b.3 - 6, b.2 - 2, 6), fill);
            if !active {
                c.fill(Box2(b.0, b.1 + b.3 - 1, b.2, 1), line);
            }
            // The color dot and the name, centered together.
            let dot = if s.color.is_some() { 16 } else { 0 };
            let text = Box2(b.0 + 14 + dot, b.1, b.2 - 28 - dot, b.3);
            if let Some(color) = s.color {
                c.round(Box2(b.0 + 12, b.1 + b.3 / 2 - 5, 10, 10), color, 5);
            }
            c.text(text, &s.name, 12, if active { paper_ink } else { ink }, 400, "Segoe UI", DT_CENTER);
        }
        if !side {
            return;
        }
        c.fill(Box2(SIDEBAR - 1, page.1, 1, page.3), line);
        let Some(section) = sections.get(shown) else { return };
        // Keep the page tabs inside their strip when scrolled.
        let dc = c.dc;
        let saved = SaveDC(dc);
        let clip = c.rect(Box2(0, page.1, SIDEBAR, page.3));
        IntersectClipRect(dc, clip.left, clip.top, clip.right, clip.bottom);
        for (id, b) in self.page_boxes(page) {
            let i = (id - PAGE_FIRST) as usize;
            let Some(p) = section.pages.get(i) else { continue };
            let active = i == section.current;
            let fill = if active {
                paper
            } else if hot == id {
                hover
            } else {
                field
            };
            let edge = if active { accent } else { line };
            // Rounded left, square right, no right edge: the tab joins the
            // page when active.
            c.round(b, edge, 6);
            c.fill(Box2(b.0 + b.2 - 6, b.1, 6, b.3), edge);
            c.round(Box2(b.0 + 1, b.1 + 1, b.2 - 1, b.3 - 2), fill, 5);
            c.fill(Box2(b.0 + b.2 - 6, b.1 + 1, 6, b.3 - 2), fill);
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
    }

    /// Every page as one document, each page starting on a new page.
    pub unsafe fn capture_notebook(&self, ext: &str) -> files::Result<Content> {
        let mut docs = vec![];
        for p in self.notebook.borrow().iter().flat_map(|s| &s.pages) {
            docs.push(self.page_blocks(p)?);
        }
        let mut doc = onenote::combine(&docs);
        if matches!(ext, "docx" | "odt") {
            return Ok(Content::Document(doc));
        }
        // RTF and text come from Rich Edit: convert through a hidden one,
        // with placed pictures in the text.
        for b in doc.iter_mut() {
            if let odt::Block::Para(p) = b {
                for pic in &mut p.extra.images {
                    pic.at = None;
                }
            }
        }
        let (e, _, _) = Self::make_editor(self.hwnd, &doc)?;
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
        let mut saved = 0;
        for s in self.notebook.borrow().iter() {
            for p in &s.pages {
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
        self.reset_draft(Some(&root));
        self.note.replace(match saved {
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
