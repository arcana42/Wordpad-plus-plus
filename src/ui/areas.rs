//! Notebook text outlines. Each has its own Rich Edit control and undo
//! stack. Coordinates use the same page origin and twips as placed pictures.
use super::*;

#[derive(Clone, Copy)]
pub(crate) struct Area {
    pub page: HWND,
    pub editor: Editor,
    at: (i32, i32),
}

impl Area {
    pub(super) unsafe fn load(
        parent: HWND,
        page: HWND,
        areas: Vec<onenote::TextArea>,
    ) -> files::Result<Vec<Self>> {
        let mut result = Vec::new();
        for (at, blocks) in areas {
            match Editor::create(parent, Content::Document(blocks.clone())) {
                Ok(editor) => {
                    floats::attach_area(editor);
                    anchors::follow(editor, &blocks);
                    result.push(Self { page, editor, at })
                }
                Err(err) => {
                    for a in result {
                        DestroyWindow(a.editor.0);
                    }
                    return Err(err);
                }
            }
        }
        Ok(result)
    }
}

impl App {
    pub(crate) fn area(&self, h: HWND) -> Option<Area> {
        if h.is_null() {
            return None;
        }
        self.areas
            .borrow()
            .iter()
            .find(|a| a.editor.0 == h)
            .copied()
    }

    pub(crate) unsafe fn typing_editor(&self) -> Editor {
        let page = self.edit.get();
        let focus = GetFocus();
        // The search controls borrow focus from the active outline.
        let target = if focus == self.search || focus == self.replace {
            self.search_origin.get()
        } else {
            focus
        };
        self.area(target)
            .filter(|a| a.page == page.0)
            .map_or(page, |a| a.editor)
    }

    pub(crate) fn page_areas(&self, page: HWND) -> Vec<Area> {
        self.areas
            .borrow()
            .iter()
            .filter(|a| a.page == page)
            .copied()
            .collect()
    }

    pub(super) unsafe fn capture_areas(
        &self,
        page: Editor,
        doc: &mut odt::Text,
    ) -> files::Result<()> {
        for a in self.page_areas(page.0) {
            if GetWindowTextLengthW(a.editor.0) == 0 {
                continue;
            }
            if let Content::Document(mut blocks) = a.editor.export_for("odt")? {
                anchors::give(a.editor, &mut blocks);
                onenote::append_area(doc, a.at, blocks);
            }
        }
        Ok(())
    }

    /// Do not steal clicks on glyphs, paragraph ends, tables or pictures.
    /// Rich Edit otherwise moves the caret to the closest line even when
    /// the pointer is in a large expanse of empty paper.
    pub(super) unsafe fn click_paper(&self, e: Editor, p: POINT) -> bool {
        if e.0 != self.edit.get().0 || self.job.borrow().is_some() || !self.in_notebook() {
            return false;
        }
        let nearest = e.msg(0xd7, 0, ptr(&p)).max(0);
        let mut pos: POINT = zeroed();
        e.msg(0xd6, mut_ptr(&mut pos) as _, nearest);
        let (k, origin) = floats::mapping(e);
        let pad = (k * 210.).round().max(6.) as i32;
        let line = (k * 330.).round().max(10.) as i32;
        let below = p.y > pos.y + line;
        if !below && (p.x - pos.x).abs() <= pad {
            return false;
        }
        let Ok(raw) = e.raw_text() else { return false };
        let i = (nearest as usize).min(raw.len());
        let first = raw[..i].iter().rposition(|u| *u == 13).map_or(0, |n| n + 1);
        let last = raw[i..]
            .iter()
            .position(|u| *u == 13)
            .map_or(raw.len(), |n| i + n);
        // A table cell's empty interior belongs to the table.
        let past_row = raw.get(i) == Some(&0xfffb) && p.x > pos.x + pad;
        if !below
            && !past_row
            && raw[first..last]
                .iter()
                .any(|v| matches!(*v, 7 | 0xfff9 | 0xfffb))
        {
            return false;
        }
        if !below && i > first && i + 1 < last {
            return false;
        }
        let at = (
            ((p.x - origin.x).max(0) as f64 / k).round() as i32,
            ((p.y - origin.y).max(0) as f64 / k).round() as i32,
        );
        self.start_area(e, at)
    }

    pub(crate) unsafe fn click_page_margin(&self, mut p: POINT) -> bool {
        if !self.in_notebook() {
            return false;
        }
        let (w, h) = self.dimensions();
        let b = self.page(w, h);
        if !b.inside(p.x * 96 / self.dpi, p.y * 96 / self.dpi)
            || self.on_track(p)
        {
            return false;
        }
        ClientToScreen(self.hwnd, &mut p);
        ScreenToClient(self.edit.get().0, &mut p);
        self.click_paper(self.edit.get(), p)
    }

    unsafe fn start_area(&self, page: Editor, at: (i32, i32)) -> bool {
        // Reuse an empty, unmodified insertion point. Clicking alone must
        // never change the page or create empty outlines on disk.
        let blank = self
            .page_areas(page.0)
            .into_iter()
            .find(|a| GetWindowTextLengthW(a.editor.0) == 0 && !a.editor.dirty());
        let editor = if let Some(a) = blank {
            self.areas
                .borrow_mut()
                .iter_mut()
                .find(|v| v.editor.0 == a.editor.0)
                .unwrap()
                .at = at;
            a.editor
        } else {
            let Ok(editor) = Editor::create(self.hwnd, Content::Plain(String::new())) else {
                return false;
            };
            floats::attach_area(editor);
            self.areas.borrow_mut().push(Area {
                page: page.0,
                editor,
                at,
            });
            editor
        };
        self.position_areas(true);
        SetWindowPos(
            editor.0,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        SetFocus(editor.0);
        self.redraw();
        true
    }

    pub(crate) unsafe fn position_areas(&self, configure: bool) {
        if self.areas.borrow().is_empty() || self.placing_areas.replace(true) {
            return;
        }
        let page = self.edit.get();
        let (k, mut origin) = floats::mapping(page);
        ClientToScreen(page.0, &mut origin);
        ScreenToClient(self.hwnd, &mut origin);
        let (w, h) = self.dimensions();
        let paper = self.page(w, h);
        let right = self.px(w - if self.scrollbar.get() { 18 } else { 1 });
        let top = self.px(paper.1);
        let bottom = self.px(paper.1 + paper.3);
        let left = self.px(paper.0);
        let scale = |twips: i32| (k * twips as f64).round() as i32;
        let line = scale(310).max(10);
        let areas = self.areas.borrow().clone();
        for a in areas {
            let e = a.editor;
            if a.page != page.0 {
                if configure {
                    ShowWindow(e.0, SW_HIDE);
                }
                continue;
            }
            if configure {
                theme::apply(self, e.0);
                e.msg(WM_USER + 225, self.zoom.get() as usize, 100);
            }
            let x = origin.x.saturating_add(scale(a.at.0)).min(right - 2 * line);
            let y = origin.y.saturating_add(scale(a.at.1));
            // Never pin subsequent notes to the bottom edge of a long page.
            // If the main text is short, keep the insertion point accessible
            // when the window shrinks or the user zooms in.
            let last_y = bottom - line - 4;
            if x < left || y < top - 1 || (y >= bottom && self.scroll_thumb().2) {
                ShowWindow(e.0, SW_HIDE);
                continue;
            }
            let y = y.min(last_y);
            let text = window_text(e.0);
            let hide = text.is_empty() && GetFocus() != e.0;
            let fs = e
                .format()
                .point()
                .parse::<f64>()
                .unwrap_or(12.)
                .clamp(8., 144.);
            let font = font((k * fs * 20.).ceil() as i32, 400, "Calibri");
            let dc = GetDC(e.0);
            let old = SelectObject(dc, font);
            let mut rect: RECT = zeroed();
            let mut buf = wide(&(text + "  "));
            DrawTextW(
                dc,
                buf.as_mut_ptr(),
                -1,
                &mut rect,
                DT_CALCRECT | DT_NOPREFIX | DT_EXPANDTABS,
            );
            let width = (rect.right + line)
                .max(line * 2)
                .min(scale(5760))
                .min(right - x)
                .max(1);
            rect.right = (width - 6).max(1);
            DrawTextW(
                dc,
                buf.as_mut_ptr(),
                -1,
                &mut rect,
                DT_CALCRECT | DT_NOPREFIX | DT_WORDBREAK,
            );
            SelectObject(dc, old);
            DeleteObject(font);
            ReleaseDC(e.0, dc);
            let height = (rect.bottom.max(line) + 5).min(bottom - y).max(1);
            let mut old_rect: RECT = zeroed();
            GetWindowRect(e.0, &mut old_rect);
            let mut pt = POINT {
                x: old_rect.left,
                y: old_rect.top,
            };
            ScreenToClient(self.hwnd, &mut pt);
            if configure
                || pt.x != x
                || pt.y != y
                || old_rect.right - old_rect.left != width
                || old_rect.bottom - old_rect.top != height
                || IsWindowVisible(e.0) == 0
            {
                let show = if hide { SWP_HIDEWINDOW } else { SWP_SHOWWINDOW };
                SetWindowPos(
                    e.0,
                    HWND_TOP,
                    x,
                    y.max(top),
                    width,
                    height,
                    SWP_NOACTIVATE | show,
                );
            }
        }
        self.placing_areas.set(false);
    }
}
