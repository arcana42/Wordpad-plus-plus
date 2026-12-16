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
}

/// Height of the section tabs and width of the page tabs, in 96 dpi pixels.
pub const TABS_HEIGHT: i32 = 34;
pub const SIDEBAR: i32 = 210;
const ROW: i32 = 30;
const ROW_GAP: i32 = 4;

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

    pub unsafe fn install_notebook(&self, path: PathBuf, sections: Vec<onenote::Section>) {
        let mut list: Vec<NoteSection> = sections
            .into_iter()
            .map(|s| NoteSection {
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
                    })
                    .collect(),
            })
            .collect();
        let Some(first) = list.first_mut().and_then(|s| s.pages.first_mut()) else {
            return;
        };
        let (e, objects) = match Self::make_editor(self.hwnd, &first.blocks) {
            Ok(v) => v,
            Err(err) => {
                self.message(&err, MB_ICONERROR);
                return;
            }
        };
        first.editor = Some(e);
        let count = (list.len(), list.iter().map(|s| s.pages.len()).sum::<usize>());
        self.ribbon_snapshot.set(None);
        self.leave_notebook();
        DestroyWindow(self.edit.replace(e).0);
        self.objects.replace(objects);
        self.notebook.replace(list);
        self.section.set(0);
        self.page_scroll.set(0);
        self.wheel_delta.set(0);
        self.finding.set(false);
        self.source.replace(None);
        self.recent.borrow_mut().remember(&path);
        self.reset_draft(Some(&path));
        self.path.replace(Some(path));
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        self.note.replace(format!(
            "{}, {}",
            plural(count.0, "section"),
            plural(count.1, "page")
        ));
        SetTimer(self.hwnd, 3, 4000, None);
        self.fit_sidebar();
        self.layout();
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
        self.section.set(0);
        self.page_scroll.set(0);
        self.fit_sidebar();
    }
    unsafe fn make_editor(parent: HWND, blocks: &odt::Text) -> files::Result<(Editor, layout::Objects)> {
        let mut doc = blocks.clone();
        let mut objects = layout::Objects::default();
        objects.project(&mut doc)?;
        Ok((Editor::create(parent, Content::Document(doc))?, objects))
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
                Ok((e, objects)) => {
                    let p = &mut sections[section].pages[page];
                    p.editor = Some(e);
                    p.objects = objects;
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
        let sections = self.notebook.borrow();
        let wants: Vec<i32> = sections
            .iter()
            .map(|s| {
                let chars = s.name.chars().count() as i32;
                (chars * 7 + 34 + if s.color.is_some() { 16 } else { 0 }).clamp(72, 240)
            })
            .collect();
        let room = (w - 28 - 3 * wants.len() as i32).max(1);
        let total: i32 = wants.iter().sum();
        let scale = if total > room { room as f64 / total as f64 } else { 1. };
        let mut x = 14;
        let y = page.1 - 27;
        wants
            .iter()
            .enumerate()
            .map(|(i, &want)| {
                let width = ((want as f64 * scale) as i32).max(36);
                let b = (SECTION_FIRST + i as u16, Box2(x, y, width, 27));
                x += width + 3;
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
        let dark = self.dark.get();
        let pick = |a, b| if dark { a } else { b };
        let ink = pick(0xfafafa, 0xe9f0fc);
        let field = pick(0x202020, 0x1a273a);
        let paper = pick(0x1f1f1f, 0xffffff);
        let paper_ink = pick(0xfafafa, 0x1b2430);
        let line = pick(0x414141, 0x26334b);
        let hover = pick(0x414141, 0x26334b);
        let accent = pick(0x76caff, 0x71a7ff);
        let dim = pick(0xd9d9d9, 0x9aabc3);
        let hot = self.hover.get();
        let sections = self.notebook.borrow();
        let shown = self.section.get();
        for (id, b) in self.section_boxes(w, page) {
            let i = (id - SECTION_FIRST) as usize;
            let Some(s) = sections.get(i) else { continue };
            let active = i == shown;
            // Square bottom corners: the active tab joins the page.
            let fill = if active {
                paper
            } else if hot == id {
                hover
            } else {
                field
            };
            c.round(b, fill, 6);
            c.fill(Box2(b.0, b.1 + b.3 - 6, b.2, 6), fill);
            if active {
                c.fill(Box2(b.0 + 4, b.1, b.2 - 8, 2), accent);
            }
            let mut x = b.0 + 10;
            if let Some(color) = s.color {
                c.round(Box2(x, b.1 + 9, 10, 10), color, 5);
                x += 16;
            }
            c.text(
                Box2(x, b.1 + 1, b.0 + b.2 - x - 8, b.3),
                &s.name,
                12,
                if active { paper_ink } else { ink },
                400,
                "Segoe UI",
                DT_LEFT,
            );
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
            c.round(b, fill, 6);
            c.fill(Box2(b.0 + b.2 - 6, b.1, 6, b.3), fill);
            if active {
                c.fill(Box2(b.0, b.1 + 4, 2, b.3 - 8), accent);
            }
            let indent = 14 * (p.level - 1).clamp(0, 2);
            c.text(
                Box2(b.0 + 12 + indent, b.1, b.2 - 20 - indent, b.3),
                &p.title,
                12,
                if active {
                    paper_ink
                } else if p.level > 1 {
                    dim
                } else {
                    ink
                },
                400,
                "Segoe UI",
                DT_LEFT,
            );
        }
        RestoreDC(dc, saved);
    }

    /// Every page as one document, each page starting on a new page.
    pub unsafe fn capture_notebook(&self, ext: &str) -> files::Result<Content> {
        let shown = self.edit.get().0;
        let mut docs = vec![];
        for p in self.notebook.borrow().iter().flat_map(|s| &s.pages) {
            docs.push(match p.editor {
                Some(e) if e.0 == shown => Self::capture_editor(e, &self.objects.borrow())?,
                Some(e) => Self::capture_editor(e, &p.objects)?,
                None => p.blocks.clone(),
            });
        }
        let doc = onenote::combine(&docs);
        if matches!(ext, "docx" | "odt") {
            return Ok(Content::Document(doc));
        }
        // RTF and text come from Rich Edit: convert through a hidden one.
        let (e, _) = Self::make_editor(self.hwnd, &doc)?;
        let out = e.export_for(ext);
        DestroyWindow(e.0);
        out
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
