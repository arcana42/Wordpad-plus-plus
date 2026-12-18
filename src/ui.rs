use super::*;
pub(crate) mod dialogs;
pub(crate) mod floats;
mod flyout;
pub(crate) mod notebook;
use notebook::{SIDEBAR, TABS_HEIGHT};
mod picker;
mod ribbon;

const ICON: &str = "Segoe MDL2 Assets";
/// Dark mode's glass: the top of the title bar, where it meets the ribbon,
/// and the ribbon's foot, which is the panel color. The same as on Linux.
const SHEEN: [u32; 3] = [0x262626, 0x1f1f1f, 0x141414];

pub unsafe fn font(height: i32, weight: i32, name: &str) -> HFONT {
    CreateFontW(
        -height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        wide(name).as_ptr(),
    )
}
#[derive(Clone, Copy)]
struct Box2(i32, i32, i32, i32);
impl Box2 {
    fn inside(self, x: i32, y: i32) -> bool {
        x >= self.0 && x < self.0 + self.2 && y >= self.1 && y < self.1 + self.3
    }
}
struct Canvas<'a> {
    dc: HDC,
    app: &'a App,
}
impl Canvas<'_> {
    fn rect(&self, b: Box2) -> RECT {
        let p = |n| self.app.px(n);
        RECT {
            left: p(b.0),
            top: p(b.1),
            right: p(b.0 + b.2),
            bottom: p(b.1 + b.3),
        }
    }
    unsafe fn fill(&self, b: Box2, c: u32) {
        let brush = CreateSolidBrush(rgb(c));
        FillRect(self.dc, &self.rect(b), brush);
        DeleteObject(brush);
    }
    unsafe fn round(&self, b: Box2, c: u32, r: i32) {
        let dc = self.dc;
        let brush = CreateSolidBrush(rgb(c));
        let old = SelectObject(dc, brush);
        let pen = SelectObject(dc, GetStockObject(NULL_PEN));
        let a = self.rect(b);
        RoundRect(
            dc,
            a.left,
            a.top,
            a.right + 1,
            a.bottom + 1,
            self.app.px(r * 2),
            self.app.px(r * 2),
        );
        SelectObject(dc, pen);
        SelectObject(dc, old);
        DeleteObject(brush);
    }
    unsafe fn text(
        &self,
        b: Box2,
        s: &str,
        size: i32,
        c: u32,
        weight: i32,
        face: &str,
        align: u32,
    ) {
        let f = font(self.app.px(size), weight, face);
        let old = SelectObject(self.dc, f);
        SetTextColor(self.dc, rgb(c));
        DrawTextW(
            self.dc,
            wide(s).as_ptr(),
            -1,
            &mut self.rect(b),
            align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(self.dc, old);
        DeleteObject(f);
    }
    /// Text in italic Segoe UI, as for sub-pages.
    unsafe fn italic(&self, b: Box2, s: &str, size: i32, c: u32, align: u32) {
        let f = CreateFontW(-self.app.px(size), 0, 0, 0, 400, 1, 0, 0, 1, 0, 0, 5, 0, w!("Segoe UI"));
        let old = SelectObject(self.dc, f);
        SetTextColor(self.dc, rgb(c));
        DrawTextW(
            self.dc,
            wide(s).as_ptr(),
            -1,
            &mut self.rect(b),
            align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(self.dc, old);
        DeleteObject(f);
    }
    /// A vertical sheen: `top` at the top, `middle` where the title bar
    /// meets the ribbon, 42 pixels down, and `foot` at the bottom.
    unsafe fn sheen(&self, b: Box2, [top, middle, foot]: [u32; 3]) {
        let mix = |a: u32, z: u32, t: i32, n: i32| {
            let ch = |s: u32| {
                let (x, y) = ((a >> s & 255) as i32, (z >> s & 255) as i32);
                ((x + (y - x) * t / n.max(1)) as u32) << s
            };
            ch(16) | ch(8) | ch(0)
        };
        let split = 42.min(b.3);
        for y in 0..b.3 {
            let color = if y < split { mix(top, middle, y, split) } else { mix(middle, foot, y - split, b.3 - split) };
            self.fill(Box2(b.0, b.1 + y, b.2, 1), color);
        }
    }
    unsafe fn label(&self, b: Box2, s: &str, size: i32, c: u32) {
        self.text(b, s, size, c, 400, "Segoe UI", DT_CENTER);
    }
    unsafe fn glyph(&self, b: Box2, s: &str, size: i32, c: u32) {
        self.text(b, s, size, c, 400, ICON, DT_CENTER);
    }
}

struct MenuColors {
    panel: u32,
    side: u32,
    ink: u32,
    dim: u32,
    line: u32,
    accent: u32,
    hover: u32,
}
fn menu_colors(dark: bool) -> MenuColors {
    if dark {
        MenuColors {
            panel: 0x1b1b1b,
            side: 0x161616,
            ink: 0xf5f5f5,
            dim: 0xbdbdbd,
            line: 0x333333,
            accent: 0x76caff,
            hover: 0x26343e,
        }
    } else {
        MenuColors {
            panel: 0x101722,
            side: 0x152136,
            ink: 0xf0f5ff,
            dim: 0xaebed7,
            line: 0x334765,
            accent: 0x88b8ff,
            hover: 0x234577,
        }
    }
}
const ALIGN_ITEMS: &[(u16, &str)] = &[
    (LEFT, "Align left"),
    (CENTER, "Center"),
    (RIGHT, "Align right"),
    (JUSTIFY, "Justify"),
];
const HEADING_ITEMS: &[(u16, &str)] = &[
    (HEADING_FIRST, "Normal text"),
    (HEADING_FIRST + 1, "Heading 1"),
    (HEADING_FIRST + 2, "Heading 2"),
    (HEADING_FIRST + 3, "Heading 3"),
    (HEADING_FIRST + 4, "Heading 4"),
    (HEADING_FIRST + 5, "Heading 5"),
    (HEADING_FIRST + 6, "Heading 6"),
];
const OBJECT_ITEMS: &[(u16, &str)] = &[(BROWSE_OBJECT, "Browse for file…")];
const PICTURE_ITEMS: &[(u16, &str)] = &[
    (FLOAT_SIDE, "Switch picture side"),
    (SHRINK_PIC, "Smaller picture"),
    (GROW_PIC, "Larger picture"),
    (REMOVE_PIC, "Remove picture"),
];
fn menu_icon(id: u16) -> &'static str {
    match id {
        FLOAT_SIDE => "\u{e8ab}",
        NEW_PAGE => "\u{e7c3}",
        NEW_SUBPAGE => "\u{e710}",
        RENAME_TAB => "\u{e8ac}",
        SHRINK_PIC => "\u{e71f}",
        GROW_PIC => "\u{e8a3}",
        REMOVE_PIC | DELETE_TABLE | DELETE_ROW | DELETE_COL => "\u{e74d}",
        PASTE | PASTE_TEXT => "\u{e77f}",
        CUT => "\u{e8c6}",
        COPY => "\u{e8c8}",
        OBJECT_FIRST..=u16::MAX => "\u{e8a5}",
        BROWSE_OBJECT => "\u{e8e5}",
        LINK => "\u{e71b}",
        ALL | SELECT_CELL | SELECT_ROW | SELECT_TABLE => "\u{e8b3}",
        DIALOG => "\u{e8d2}",
        PARAGRAPH => "\u{e8e4}",
        AFTER => "\u{e8b7}",
        DATE_FIRST..=DATE_LAST => "\u{e787}",
        ROW_ABOVE | ROW_BELOW | COL_LEFT | COL_RIGHT | NESTED => "\u{e710}",
        FIT_TABLE => "\u{e9a6}",
        SCROLL_HERE => "\u{e7c9}",
        SCROLL_TOP | PAGE_UP | LINE_UP => "\u{e74a}",
        SCROLL_BOTTOM | PAGE_DOWN | LINE_DOWN => "\u{e74b}",
        UNDO | REDO | FIND => tool(id).0,
        _ => "",
    }
}
fn tool(id: u16) -> (&'static str, &'static str) {
    match id {
        FILE => ("File", "File"),
        VIEW => ("View", "View"),
        EXIT => ("", "Close window"),
        TABLE => ("", "Table"),
        PREVIEW => ("Page preview", "Ctrl+Shift+P"),
        SAVE => ("Save", "Save   Ctrl+S"),
        OPEN => ("", "Open   Ctrl+O"),
        NEW => ("\u{e710}", "New   Ctrl+N"),
        FIND => ("\u{e721}", "Find and replace   Ctrl+F"),
        UNDO => ("\u{e7a7}", "Undo   Ctrl+Z"),
        REDO => ("\u{e7a6}", "Redo   Ctrl+Y"),
        FONT => ("", "Font family"),
        SIZE => ("", "Font size"),
        BOLD => ("\u{e8dd}", "Bold   Ctrl+B"),
        ITALIC => ("\u{e8db}", "Italic   Ctrl+I"),
        UNDER => ("\u{e8dc}", "Underline   Ctrl+U"),
        STRIKE => ("S", "Strikethrough"),
        COLOR => ("A", "Text color"),
        MARK => ("\u{e7e6}", "Highlight color"),
        HEADING => ("H1", "Heading style"),
        CLEAR_FORMAT => ("\u{e75c}", "Clear formatting"),
        LEFT => ("\u{e8e4}", "Align left   Ctrl+L"),
        ALIGN_MENU => ("\u{e8e3}", "Paragraph alignment"),
        CENTER => ("\u{e8e3}", "Center   Ctrl+E"),
        RIGHT => ("\u{e8e2}", "Align right   Ctrl+R"),
        JUSTIFY => ("☰", "Justify   Ctrl+J"),
        BULLET => ("\u{e8fd}", "Bulleted list"),
        FOLD => ("\u{e70e}", "Show or hide ribbon   Ctrl+F1"),
        GROW => ("A", "Increase font size   Ctrl+]"),
        SHRINK => ("A", "Decrease font size   Ctrl+["),
        SUB => ("x₂", "Subscript"),
        SUPER => ("x²", "Superscript"),
        PASTE => ("", "Paste   Ctrl+V"),
        PASTE_MENU => ("\u{e70d}", "Paste options"),
        CUT => ("", "Cut   Ctrl+X"),
        COPY => ("", "Copy   Ctrl+C"),
        LIST => ("\u{e8fd}", "List style"),
        SPACING => ("", "Line spacing"),
        PARAGRAPH => ("\u{e8a7}", "Paragraph and tabs"),
        PICTURE => ("", "Insert picture"),
        DRAW => ("", "Draw a picture"),
        LINK => ("", "Insert or edit link   Ctrl+K"),
        DATE => ("", "Date and time"),
        REPLACE_OPEN => ("", "Replace   Ctrl+H"),
        ALL => ("", "Select all   Ctrl+A"),
        REPLACE_ALL => ("Replace all", "Replace all matches"),
        RULER => ("", "Ruler"),
        STATUS => ("", "Status bar"),
        DARK => ("", "Dark mode"),
        PDF => ("", "Export PDF"),
        ABOUT => ("", "About Wordpad++"),
        INDENT => ("", "Increase indent"),
        OUTDENT => ("", "Decrease indent"),
        OBJECTS => ("\u{e7b8}", "Embedded objects"),
        MINUS => ("\u{e738}", "Zoom out"),
        PLUS => ("\u{e710}", "Zoom in"),
        RESET => ("", "Reset zoom"),
        NEXT => ("Find next", "Find next   Enter"),
        REPLACE => ("Replace", "Replace selection and find next"),
        HIDE => ("\u{e711}", "Close search   Esc"),
        _ => ("", ""),
    }
}

impl App {
    unsafe fn dimensions(&self) -> (i32, i32) {
        let mut r = zeroed();
        GetClientRect(self.hwnd, &mut r);
        (
            (r.right * 96 + self.dpi - 1) / self.dpi,
            (r.bottom * 96 + self.dpi - 1) / self.dpi,
        )
    }
    fn ribbon_bottom(&self) -> i32 {
        if self.folded.get() {
            42
        } else {
            RIBBON_BOTTOM
        }
    }
    pub unsafe fn track_bounds(&self) -> (i32, i32) {
        let (w, h) = self.dimensions();
        let b = self.page(w, h);
        (self.px(b.1), self.px(b.3))
    }
    pub unsafe fn on_track(&self, pt: POINT) -> bool {
        let (w, h) = self.dimensions();
        let page = self.page(w, h);
        pt.x >= self.px(w - 18)
            && pt.x < self.px(w)
            && pt.y >= self.px(page.1)
            && pt.y < self.px(page.1 + page.3)
    }
    fn page(&self, w: i32, h: i32) -> Box2 {
        // A OneNote notebook shows section tabs where the ruler goes, and
        // page tabs on the left when the section has more than one page.
        let (tabs, side) = self.bars();
        let top = self.ribbon_bottom()
            + if tabs {
                TABS_HEIGHT
            } else if self.ruler_shown() {
                28
            } else {
                0
            }
            + if self.finding.get() { 46 } else { 0 };
        let left = if side { SIDEBAR } else { 0 };
        Box2(left, top, w - left, h - top - if self.status.get() { 30 } else { 0 })
    }
    unsafe fn buttons(&self) -> Vec<(u16, Box2)> {
        let (w, h) = self.dimensions();
        let mut v = vec![
            (MINIMIZE, Box2(w - 138, 0, 46, 36)),
            (MAXIMIZE, Box2(w - 92, 0, 46, 36)),
            (EXIT, Box2(w - 46, 0, 46, 36)),
            (FILE, Box2(6, 5, 46, 32)),
            (VIEW, Box2(52, 5, 52, 32)),
            (FOLD, Box2(w - 174, 5, 30, 32)),
        ];
        if self.status.get() {
            v.extend([
                (MINUS, Box2(w - 121, h - 29, 30, 28)),
                (RESET, Box2(w - 91, h - 29, 48, 28)),
                (PLUS, Box2(w - 43, h - 29, 30, 28)),
            ]);
            if w >= 740 {
                v.push((PREVIEW, Box2(w - 251, h - 28, 112, 26)));
            }
        }
        if !self.folded.get() {
            ribbon::add(&mut v, w);
        }
        v.extend(self.notebook_buttons(w, self.page(w, h)));
        let row = self.ribbon_bottom() + 7;
        if self.finding.get() {
            v.extend([
                (NEXT, Box2(206, row, 76, 32)),
                (REPLACE, Box2(479, row, 78, 32)),
                (REPLACE_ALL, Box2(559, row, 87, 32)),
                (HIDE, Box2(w - 50, row, 32, 32)),
            ]);
        }
        v
    }
    pub unsafe fn hit(&self, p: POINT) -> u16 {
        self.buttons()
            .into_iter()
            .find(|(_, b)| b.inside(p.x * 96 / self.dpi, p.y * 96 / self.dpi))
            .map_or(0, |(id, _)| id)
    }
    pub unsafe fn ruler_click(&self, point: POINT) {
        if !self.ruler_shown() || self.job.borrow().is_some() {
            return;
        }
        let (w, h) = self.dimensions();
        let page = self.page(w, h);
        let margin = 18;
        let x = point.x * 96 / self.dpi - page.0 - margin;
        let y = point.y * 96 / self.dpi;
        let step = 96 * self.zoom.get() / 100;
        if (page.1 - 27..page.1 - 1).contains(&y)
            && x >= -margin
            && x < page.2 - margin * 2 - step / 2
        {
            let unit = match self.units.get() {
                CM => 1440. / 2.54 / 5.,
                POINTS => 180.,
                PICAS => 240.,
                _ => 180.,
            };
            let twips = x.max(0) as f64 * 1440. / step as f64;
            self.edit
                .get()
                .indent(((twips / unit).round() * unit).round() as i32);
            self.redraw();
        }
    }
    pub unsafe fn layout(&self) {
        self.place_rename();
        let (w, h) = self.dimensions();
        let b = self.page(w, h);
        let e = self.edit.get();
        let p = |v| self.px(v);
        let header = if self.objects.borrow().header.is_some() {
            32
        } else {
            0
        };
        let side = 18;
        let width = (b.2 - 2 * side).max(1);
        theme::apply(self, e.0);
        MoveWindow(
            e.0,
            p(b.0 + side),
            p(b.1 + 14 + header),
            p(if self.wrap.get() == PAGE_WRAP {
                width.min(634 * self.zoom.get() / 100)
            } else {
                width
            }),
            p((b.3 - 24 - header).max(40)),
            1,
        );
        e.msg(WM_USER + 72, 0, isize::from(self.wrap.get() == NOWRAP));
        e.msg(WM_USER + 225, self.zoom.get() as usize, 100);
        ShowWindow(e.0, SW_SHOWNA);
        for (h, x) in [(self.search, 26), (self.replace, 300)] {
            MoveWindow(h, p(x), p(self.ribbon_bottom() + 14), p(166), p(20), 1);
            ShowWindow(
                h,
                if self.finding.get() {
                    SW_SHOWNA
                } else {
                    SW_HIDE
                },
            );
        }
        self.redraw();
    }
    pub unsafe fn paint(&self) {
        let mut ps = zeroed();
        let dc = BeginPaint(self.hwnd, &mut ps);
        let (w, h) = self.dimensions();
        if w > 0 && h > 0 {
            let mem = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, self.px(w), self.px(h));
            let prev = SelectObject(mem, bitmap);
            self.draw(mem, w, h);
            BitBlt(dc, 0, 0, self.px(w), self.px(h), mem, 0, 0, SRCCOPY);
            SelectObject(mem, prev);
            DeleteObject(bitmap);
            DeleteDC(mem);
        }
        EndPaint(self.hwnd, &ps);
    }
    unsafe fn draw(&self, dc: HDC, w: i32, h: i32) {
        let c = Canvas { dc, app: self };
        SetBkMode(dc, TRANSPARENT as _);
        let dark = self.dark.get();
        let pick = |a, b| if dark { a } else { b };
        // Dark mode is glassy black, like OneNote and Notepad's title bar.
        let panel = pick(0x141414, 0x101722);
        let paper = pick(0x1f1f1f, 0xffffff);
        let ink = pick(0xf5f5f5, 0xe9f0fc);
        let dim = pick(0xbdbdbd, 0x9aabc3);
        let line = pick(0x2a2a2a, 0x26334b);
        let accent = pick(0x76caff, 0x71a7ff);
        let hover = pick(0x2c2c2c, 0x26334b);
        let caption = Caption {
            background: panel,
            foreground: ink,
            hover,
        };
        let editor = self.edit.get();
        let (f, p) = self
            .ribbon_snapshot
            .get()
            .unwrap_or_else(|| (editor.format(), editor.para()));
        let page = self.page(w, h);
        c.fill(Box2(0, 0, w, h), panel);
        c.fill(Box2(0, 0, w, 42), caption.background);
        if dark {
            // The sheen runs from the top of the title bar down the ribbon,
            // with a faint highlight along the top edge.
            c.sheen(Box2(0, 0, w, self.ribbon_bottom()), SHEEN);
            c.fill(Box2(0, 0, w, 1), 0x2e2e2e);
        }
        c.fill(page, paper);
        if self.scrollbar.get() {
            let (top, size, enabled) = self.scroll_thumb();
            let tint = pick(0x999999, 0x8194ad);
            c.fill(Box2(w - 18, page.1, 18, page.3), pick(0x1a1a1a, 0xf5f7fa));
            c.glyph(Box2(w - 18, page.1, 14, 16), "\u{e70e}", 9, tint);
            c.glyph(
                Box2(w - 18, page.1 + page.3 - 16, 14, 16),
                "\u{e70d}",
                9,
                tint,
            );
            if enabled {
                c.round(Box2(w - 14, top, 6, size), tint, 6);
            }
        }
        // Under notebook tabs the edge is the tab strip's border, as on
        // Linux; the page tabs' strip has no light edge.
        let tabs_shown = self.bars().0;
        c.fill(Box2(0, page.1 - 1, w, 1), if tabs_shown { line } else { pick(0x0c0c0c, 0xdddddd) });
        let margins = self.objects.borrow();
        if let Some((text, align)) = &margins.header {
            let y = page.1;
            let col = pick(0xc2ccdc, 0x425775);
            c.fill(Box2(18, y + 31, w - 36, 1), pick(0x394351, 0xd8e0ec));
            let visible = text.replace(
                margins::TOTAL,
                &margins
                    .page_count
                    .map_or_else(|| "…".into(), |v| v.to_string()),
            );
            c.text(
                Box2(18, y, w - 36, 31),
                &visible,
                13,
                col,
                400,
                "Segoe UI",
                match align {
                    2 => DT_RIGHT,
                    3 => DT_CENTER,
                    _ => DT_LEFT,
                },
            );
        }
        drop(margins);
        let title = self.title();
        c.label(Box2(109, 0, w - 288, 42), &title, 13, caption.foreground);
        c.fill(Box2(0, 41, w, 1), line);
        let bottom = self.ribbon_bottom();
        if !self.folded.get() {
            ribbon::separators(&c, w, line);
            c.fill(Box2(0, bottom - 1, w, 1), line);
        }
        if self.finding.get() {
            c.fill(Box2(0, bottom, w, 1), line);
            for (x, field) in [(18, self.search), (292, self.replace)] {
                let b = Box2(x, bottom + 7, 182, 32);
                c.round(b, pick(0x232323, 0xffffff), 5);
                c.fill(
                    Box2(x + 3, bottom + 37, 176, 2),
                    if GetFocus() == field { accent } else { line },
                );
            }
        }
        self.draw_notebook(&c, w, page);
        if self.ruler_shown() {
            let y = page.1 - 27;
            let step = 96 * self.zoom.get() / 100;
            let (major, ticks, label) = match self.units.get() {
                CM => (step as f64 / 2.54, 5, 1),
                POINTS => (step as f64 / 2., 4, 36),
                PICAS => (step as f64 / 2., 3, 3),
                _ => (step as f64, 8, 1),
            };
            for i in 0..=((w - 36) as f64 * ticks as f64 / major) as i32 {
                let x = 18 + (i as f64 * major / ticks as f64).round() as i32;
                if i % ticks == 0 {
                    c.label(
                        Box2(x - 16, y, 32, 21),
                        &(i / ticks * label).to_string(),
                        11,
                        dim,
                    );
                } else {
                    let k = if i * 2 % ticks == 0 { 8 } else { 4 };
                    c.fill(Box2(x, y + 21 - k, 1, k), line);
                }
            }
            c.round(
                Box2(15 + (p.left * step / 1440).clamp(0, w - 36), y + 15, 7, 9),
                accent,
                2,
            );
        }
        if self.status.get() {
            c.fill(Box2(0, h - 30, w, 1), line);
            let caret = editor.msg(EM_LINEFROMCHAR, usize::MAX, 0) + 1;
            c.text(
                Box2(18, h - 30, 82, 30),
                &format!("Ln {caret}"),
                12,
                dim,
                400,
                "Segoe UI",
                DT_LEFT,
            );
            c.fill(Box2(98, h - 23, 1, 16), line);
            c.text(
                Box2(117, h - 30, w / 2 - 112, 30),
                &self.stats.borrow(),
                12,
                dim,
                400,
                "Segoe UI",
                DT_LEFT,
            );
            let status = if let Some(j) = self.job.borrow().as_ref() {
                match j.task {
                    Task::Read => "Opening…",
                    Task::Pdf => "Exporting…",
                    _ => "Saving…",
                }
                .into()
            } else if !self.note.borrow().is_empty() {
                self.note.borrow().clone()
            } else if let Some(name) = self.tab_name(self.hover.get()) {
                name
            } else if self.hover.get() != 0 {
                tool(self.hover.get()).1.into()
            } else {
                let path = self.path.borrow();
                if self.vault.borrow().is_some() {
                    "Obsidian vault".into()
                } else if self.in_notebook() && path.as_deref().is_none_or(onenote::is_path) {
                    "OneNote".into()
                } else {
                    path.as_deref().map(extension).unwrap_or_else(|| "New document".into())
                }
                .to_uppercase()
            };
            c.text(
                Box2(w / 2, h - 30, w / 2 - if w >= 740 { 265 } else { 146 }, 30),
                &status,
                12,
                dim,
                400,
                "Segoe UI",
                DT_RIGHT,
            );
            c.fill(Box2(w - 131, h - 23, 1, 16), line);
        }
        let buttons = self.buttons();
        let hovered = self.hover.get();
        for (id, b) in buttons {
            // Notebook tabs are drawn above.
            if (SECTION_FIRST..=PAGE_LAST).contains(&id) || (TOC_TAB..=TOC_LAST).contains(&id) {
                continue;
            }
            let hot = hovered == id;
            let header = b.1 < 42;
            let hover = if header { caption.hover } else { hover };
            let ink = if header { caption.foreground } else { ink };
            let active = match id {
                BOLD => f.active(edit::BOLD),
                ITALIC => f.active(edit::ITALIC),
                UNDER => f.active(edit::UNDERLINE),
                STRIKE => f.active(edit::STRIKE),
                LEFT => p.align == 1,
                CENTER => p.align == 3,
                RIGHT => p.align == 2,
                LIST => p.numbering != 0,
                JUSTIFY => p.align == 4,
                SUB => f.active(edit::SUBSCRIPT),
                SUPER => f.active(edit::SUPERSCRIPT),
                RULER => self.ruler.get(),
                STATUS => self.status.get(),
                DARK => self.dark.get(),
                FIND => self.finding.get(),
                _ => false,
            };
            let color = if hot && id == EXIT {
                0xffffff
            } else if active {
                accent
            } else {
                ink
            };
            if matches!(id, FONT | SIZE) {
                c.round(b, pick(0x232323, 0x1a273a), 4);
            }
            if hot || active {
                if matches!(id, MINIMIZE | MAXIMIZE | EXIT) {
                    c.fill(b, if id == EXIT { 0xc42b1c } else { hover });
                } else {
                    c.round(
                        b,
                        if active {
                            pick(0x22333f, 0x19345f)
                        } else {
                            hover
                        },
                        5,
                    );
                }
            }
            if !self.folded.get()
                && b.1 >= 42
                && b.1 < RIBBON_BOTTOM
                && ribbon::button(&c, id, b, color, accent)
            {
                continue;
            }
            let s = tool(id).0;
            match id {
                MINIMIZE => c.glyph(b, "\u{e921}", 10, color),
                MAXIMIZE => c.glyph(
                    b,
                    if IsZoomed(self.hwnd) != 0 {
                        "\u{e923}"
                    } else {
                        "\u{e922}"
                    },
                    10,
                    color,
                ),
                EXIT => c.glyph(b, "\u{e8bb}", 10, color),
                INDENT | OUTDENT | SPACING | JUSTIFY => {
                    let x = b.0 + (b.2 - 18) / 2;
                    let y = b.1 + 9;
                    let pad = if id == JUSTIFY { 0 } else { 7 };
                    for j in 0..=3 {
                        c.fill(Box2(x + pad, y + j * 4, 18 - pad, 1), color);
                    }
                    if id == SPACING {
                        c.label(Box2(x - 3, b.1, 11, b.3), "↕", 16, color);
                    }
                    if matches!(id, INDENT | OUTDENT) {
                        c.label(
                            Box2(x - 3, b.1, 10, b.3),
                            if id == INDENT { "›" } else { "‹" },
                            18,
                            accent,
                        );
                    }
                }
                FOLD => c.glyph(
                    b,
                    if self.folded.get() {
                        "\u{e70d}"
                    } else {
                        "\u{e70e}"
                    },
                    12,
                    color,
                ),
                HEADING => {
                    c.text(
                        Box2(b.0, b.1, b.2 - 10, b.3),
                        s,
                        14,
                        color,
                        400,
                        "Segoe UI",
                        DT_CENTER,
                    );
                    c.glyph(Box2(b.0 + b.2 - 17, b.1, 14, b.3), "\u{e70d}", 10, accent);
                }
                SUPER | SUB => c.label(b, s, 17, color),
                PASTE_MENU => c.glyph(b, s, 10, color),
                ALIGN_MENU => c.glyph(b, s, 16, color),
                FILE | VIEW => c.label(b, s, 14, ink),
                NEXT | REPLACE | REPLACE_ALL => c.label(b, s, 14, accent),
                FONT | SIZE => {
                    let value = if id == FONT { f.name() } else { f.point() };
                    c.text(
                        Box2(b.0 + 8, b.1, b.2 - 26, b.3),
                        &value,
                        14,
                        ink,
                        400,
                        "Segoe UI",
                        DT_LEFT,
                    );
                    c.glyph(Box2(b.0 + b.2 - 21, b.1, 18, b.3), "\u{e70d}", 9, dim);
                }
                STRIKE => {
                    c.label(b, "S", 16, color);
                    c.fill(Box2(b.0 + b.2 / 2 - 7, b.1 + 16, 14, 1), color);
                }
                COLOR | MARK => {
                    let top = Box2(b.0, b.1 - 2, b.2, b.3);
                    if id == COLOR {
                        c.text(top, "A", 16, color, 600, "Segoe UI", DT_CENTER);
                    } else {
                        c.glyph(top, s, 15, color);
                    }
                    let chosen = if id == MARK {
                        self.marker.get()
                    } else {
                        self.ink.get()
                    };
                    let x = b.0 + b.2 / 2 - 8;
                    if let Some(value) = chosen {
                        c.fill(Box2(x - 1, b.1 + 23, 18, 5), dim);
                        c.fill(Box2(x, b.1 + 24, 16, 3), value);
                    }
                }
                PREVIEW => {
                    c.glyph(Box2(b.0 + 2, b.1, 21, b.3), "\u{e8a5}", 13, accent);
                    c.label(Box2(b.0 + 21, b.1, b.2 - 21, b.3), s, 12, ink);
                }
                RESET => c.label(b, &format!("{}%", self.zoom.get()), 12, dim),
                _ => c.glyph(
                    b,
                    s,
                    if matches!(id, MINUS | PLUS | NEW) {
                        12
                    } else {
                        15
                    },
                    color,
                ),
            }
        }
    }

    pub unsafe fn measure_item(&self, m: &mut MEASUREITEMSTRUCT) -> isize {
        if m.CtlType != ODT_MENU {
            return 0;
        }
        let rows = self.popup.borrow();
        let Some((label, _)) = rows.get(m.itemData.wrapping_sub(1)) else {
            return 0;
        };
        m.itemWidth = self.px(if label.chars().count() > 21 {
            304
        } else if label.len() < 4 {
            70
        } else {
            213
        }) as _;
        m.itemHeight = self.px(if label.is_empty() { 9 } else { 31 }) as _;
        1
    }
    pub unsafe fn draw_item(&self, m: &DRAWITEMSTRUCT) -> isize {
        if m.CtlType != ODT_MENU {
            return 0;
        }
        let rows = self.popup.borrow();
        let Some((label, on)) = rows.get(m.itemData.wrapping_sub(1)) else {
            return 0;
        };
        let c = Canvas {
            dc: m.hDC,
            app: self,
        };
        let n = |px: i32| (px * 96 + self.dpi / 2) / self.dpi;
        let r = m.rcItem;
        let (x, y, w, h) = (
            n(r.left),
            n(r.top),
            n(r.right - r.left),
            n(r.bottom - r.top),
        );
        let MenuColors {
            panel,
            ink,
            line,
            hover,
            accent,
            ..
        } = menu_colors(self.dark.get());
        let old = SetBkMode(m.hDC, TRANSPARENT as _);
        c.fill(Box2(x, y, w, h), panel);
        if label.is_empty() {
            c.fill(Box2(x + 7, y + 4, w - 14, 1), line);
        } else {
            if m.itemState & ODS_SELECTED != 0 {
                c.round(Box2(x + 3, y + 1, w - 6, h - 2), hover, 5);
            }
            if *on {
                c.glyph(Box2(x + 5, y, 24, h), "\u{e73e}", 12, accent);
            } else if m.itemID == RULE as u32 {
                c.fill(Box2(x + 10, y + h / 2 - 1, 17, 2), accent);
            } else {
                let icon = menu_icon(m.itemID as u16);
                if !icon.is_empty() {
                    c.glyph(Box2(x + 6, y, 24, h), icon, 15, accent);
                }
            }
            let level = (m.itemID as u16).wrapping_sub(HEADING_FIRST);
            let heading = (1..=6).contains(&level);
            c.text(
                Box2(x + 32, y, w - 44, h),
                label,
                if heading { 22 - level as i32 } else { 14 },
                ink,
                if heading { 600 } else { 400 },
                "Segoe UI",
                DT_LEFT,
            );
        }
        SetBkMode(m.hDC, old);
        1
    }
    pub unsafe fn nested_size(&self) -> Option<(usize, usize)> {
        let b = self.buttons().into_iter().find(|(k, _)| *k == TABLE)?.1;
        picker::choose(self, b)
    }
    pub unsafe fn menu(&self, id: u16) {
        if let Some((_, b)) = self.buttons().into_iter().find(|(k, _)| *k == id) {
            if id == TABLE && !self.edit.get().inside_table() {
                if let Some((cols, rows)) = picker::choose(self, b) {
                    if self.edit.get().insert_table(cols, rows) {
                        self.update();
                    }
                }
                self.hover.set(0);
                self.redraw();
                return;
            }
            self.menu_at(
                id,
                POINT {
                    x: self.px(if id == OBJECTS { b.0 + b.2 } else { b.0 }),
                    y: self.px(b.1 + b.3 + 3),
                },
            );
        }
    }
    pub unsafe fn menu_at(&self, id: u16, mut point: POINT) {
        let menu = CreatePopupMenu();
        let bg = CreateSolidBrush(rgb(menu_colors(self.dark.get()).panel));
        let info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as _,
            fMask: MIM_BACKGROUND,
            hbrBack: bg,
            ..zeroed()
        };
        SetMenuInfo(menu, &info);
        self.popup.borrow_mut().clear();
        let item = |id: u16, label: &str, on: bool| {
            let i = {
                let mut popup = self.popup.borrow_mut();
                popup.push((label.replace('&', ""), on));
                popup.len()
            };
            AppendMenuW(
                menu,
                MF_OWNERDRAW
                    | if id == 0 {
                        MF_DISABLED
                    } else if on {
                        MF_CHECKED
                    } else {
                        0
                    },
                id as _,
                i as _,
            );
        };
        let rows: &[(u16, &str)] = match id {
            SCROLL_MENU => &[
                (SCROLL_HERE, "Scroll here"),
                (0, ""),
                (SCROLL_TOP, "Top"),
                (SCROLL_BOTTOM, "Bottom"),
                (0, ""),
                (PAGE_UP, "Page up"),
                (PAGE_DOWN, "Page down"),
                (0, ""),
                (LINE_UP, "Scroll up"),
                (LINE_DOWN, "Scroll down"),
            ],
            TEXT_CONTEXT => &[
                (UNDO, "&Undo"),
                (REDO, "&Redo"),
                (0, ""),
                (CUT, "Cu&t"),
                (COPY, "&Copy"),
                (PASTE, "&Paste"),
                (ALL, "Select &all"),
                (0, ""),
                (FIND, "&Find and replace…"),
                (DIALOG, "Font…"),
                (LINK, "Link…"),
                (RULE, "Horizontal line"),
            ],
            TABLE => &[
                (NESTED, "Nested table…"),
                (0, ""),
                (ROW_ABOVE, "Insert row above"),
                (ROW_BELOW, "Insert row below"),
                (COL_LEFT, "Insert column left"),
                (COL_RIGHT, "Insert column right"),
                (0, ""),
                (SELECT_CELL, "Select cell"),
                (SELECT_ROW, "Select row"),
                (SELECT_TABLE, "Select table"),
                (FIT_TABLE, "Fit columns to window"),
                (0, ""),
                (DELETE_ROW, "Delete row"),
                (DELETE_COL, "Delete column"),
                (DELETE_TABLE, "Delete table"),
            ],
            LIST => &[
                (LIST_NONE, "No list"),
                (311, "•   Bullets"),
                (312, "1.   Numbers"),
                (313, "a.   Lowercase"),
                (314, "A.   Uppercase"),
                (315, "i.   Lower Roman"),
                (316, "I.   Upper Roman"),
            ],
            ALIGN_MENU => ALIGN_ITEMS,
            SPACING => &[
                (SINGLE, "1.0"),
                (LINE_115, "1.15"),
                (LINE_150, "1.5"),
                (DOUBLE, "2.0"),
                (0, ""),
                (AFTER, "10 pt after paragraph"),
                (PARAGRAPH, "Paragraph and tabs…"),
            ],
            PASTE_MENU => &[(PASTE, "Paste"), (PASTE_TEXT, "Text only")],
            OBJECTS => OBJECT_ITEMS,
            HEADING => HEADING_ITEMS,
            _ => &[],
        };
        let para = self.edit.get().para();
        let objects = if id == OBJECTS {
            tools::embedded_objects(self)
        } else {
            Vec::new()
        };
        if id == DATE {
            for (i, value) in tools::dates().iter().enumerate() {
                item(DATE_FIRST + i as u16, value, false);
            }
        }
        for &(i, label) in rows {
            item(
                i,
                label,
                (id == ALIGN_MENU && para.alignment_id() == Some(i))
                    || (id == LIST && i == LIST_NONE + para.numbering)
                    || (id == SPACING
                        && (i == para.spacing_id() || i == AFTER && para.after == 200)),
            );
        }
        if id == OBJECTS {
            item(0, "", false);
            if objects.is_empty() {
                item(0, "No embedded objects", false);
            }
            for (i, obj) in objects.iter().enumerate() {
                item(OBJECT_FIRST + i as u16, &obj.label, false);
            }
        }
        if id == OBJECTS
            && self
                .objects
                .borrow()
                .get(self.edit.get().slot())
                .is_some_and(|p| !p.images.is_empty())
        {
            item(0, "", false);
            for &(cmd, title) in PICTURE_ITEMS {
                item(cmd, title, false);
            }
        }
        let f = self.edit.get().format();
        if id == FONT {
            for (n, name) in FONTS.iter().enumerate() {
                item(100 + n as u16, name, *name == f.name());
            }
            item(0, "", false);
            item(DIALOG, "All fonts…", false);
        }
        if id == SIZE {
            for (n, size) in SIZES.iter().enumerate() {
                item(200 + n as u16, &size.to_string(), *size * 20 == f.height);
            }
            item(0, "", false);
            item(DIALOG, "Custom…", false);
        }
        let client_y = point.y;
        ClientToScreen(self.hwnd, &mut point);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD
                | TPM_NONOTIFY
                | TPM_RIGHTBUTTON
                | if id == OBJECTS { TPM_RIGHTALIGN } else { 0 },
            point.x,
            point.y,
            0,
            self.hwnd,
            null(),
        ) as u16;
        DestroyMenu(menu);
        DeleteObject(bg);
        self.popup.borrow_mut().clear();
        self.hover.set(0);
        self.redraw();
        if id == SCROLL_MENU {
            self.scroll_command(choice, client_y);
        } else if let Some(obj) = choice
            .checked_sub(OBJECT_FIRST)
            .and_then(|i| objects.get(i as usize))
        {
            obj.show(self);
        } else if choice != 0 {
            self.command(choice);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evenly_spaced_formatting() {
        for width in [MIN_WIDTH, 816, 975, 1080, 1500] {
            let mut buttons = vec![];
            ribbon::add(&mut buttons, width);
            let centers = [BOLD, ITALIC, UNDER, STRIKE, SUB, SUPER, COLOR, MARK].map(|id| {
                let b = buttons.iter().find(|(i, _)| *i == id).unwrap().1;
                b.0 + b.2 / 2
            });
            let step = centers[1] - centers[0];
            assert!(step > 0 && centers.windows(2).all(|p| (p[1] - p[0] - step).abs() <= 1));
        }
    }
    #[test]
    fn alignment_check_tracks_paragraphs() {
        unsafe {
            crate::scroll::with_editor(|app| {
                let e = app.edit.get();
                SetWindowTextW(e.0, wide("First\r\nSecond").as_ptr());
                e.msg(EM_SETSEL, 0, 5);
                assert_eq!(e.para().alignment_id(), Some(LEFT));
                for &(command, _) in ALIGN_ITEMS {
                    app.command(command);
                    assert_eq!(e.para().alignment_id(), Some(command));
                    assert!(menu_icon(command).is_empty());
                }
                app.command(ALL);
                assert_eq!(e.para().alignment_id(), None);
                app.command(CENTER);
                assert_eq!(e.para().alignment_id(), Some(CENTER));
            })
        }
    }
    #[test]
    fn ribbon_alignment_and_history() {
        let mut buttons = vec![];
        ribbon::add(&mut buttons, 816);
        for id in [ALIGN_MENU, UNDO, REDO, CLEAR_FORMAT, MARK, COLOR] {
            assert!(buttons.iter().any(|(i, b)| *i == id && b.1 == 84));
        }
        assert!(!buttons
            .iter()
            .any(|(id, _)| matches!(*id, LEFT | CENTER | RIGHT | JUSTIFY | GROW | SHRINK)));
    }
    #[test]
    fn object_only_has_extra_commands() {
        let mut buttons = vec![];
        ribbon::add(&mut buttons, 816);
        for &(id, _) in OBJECT_ITEMS.iter().chain(PICTURE_ITEMS) {
            assert!(!buttons.iter().any(|(button, _)| *button == id));
            assert_ne!(id, RULE);
            assert!(!menu_icon(id).is_empty());
        }
    }
    #[test]
    #[ignore = "renders a preview using Windows fonts"]
    fn preview() {
        let _desktop = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            OleInitialize(null());
            LoadLibraryW(w!("Msftedit.dll"));
            let (width, height) = (LETTER_WIDTH, 900);
            let h = CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                width,
                height,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            let app = App::create(h).unwrap();
            app.autosave.enabled.set(true);
            let mut notes = structure::sample();
            let mut parts = margins::Parts::default();
            let margin = |label: &str, align: u16| {
                let mut p = odt::Paragraph::default();
                p.layout.align = align;
                p.runs.push((
                    odt::Font {
                        size: 200,
                        color: Some(0x315d9e),
                        ..Default::default()
                    },
                    label.to_owned(),
                ));
                Arc::new(vec![odt::Block::Para(p)])
            };
            parts.header[0] = Some(margin("Cedar Ridge   ·   Trail survey", 1));
            layout::head_mut(&mut notes[0]).unwrap().extra.margins = Some(parts.into());
            let sample = odt::encode(&notes).unwrap();
            std::fs::write("target/Field notes.docx", docx::encode(&notes).unwrap()).unwrap();
            std::fs::write("target/Field notes.odt", &sample).unwrap();
            app.install(
                Some(r"C:\Documents\Field notes.odt".into()),
                Content::Document(odt::decode(&sample).unwrap()),
                Some(sample),
            );
            let e = app.edit.get();
            e.msg(EM_SETSEL, 0, 0);
            app.update();
            assert_eq!(app.rules.borrow().len(), 2);
            for name in [
                r"C:\Documents\Cedar Ridge.docx",
                r"C:\Documents\Field notes.odt",
            ] {
                app.recent.borrow_mut().remember(std::path::Path::new(name));
            }
            let screen = GetDC(h);
            let dc = CreateCompatibleDC(screen);
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as _;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = null_mut();
            let bmp = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let old = SelectObject(dc, bmp);
            let (w, height) = app.dimensions();
            for (suffix, dark, id) in [
                ("", false, 0),
                ("-dark", true, 0),
                ("-file", false, FILE),
                ("-object", false, OBJECTS),
                ("-save", false, AS),
                ("-heading", false, HEADING),
                ("-alignment", false, ALIGN_MENU),
                ("-color", false, COLOR),
                ("-highlight", true, MARK),
                ("-dark-file", true, FILE),
                ("-view", false, VIEW),
            ] {
                app.hover.set(if id == AS { FILE } else { id });
                app.dark.set(dark);
                if id == VIEW {
                    e.msg(EM_SETSEL, usize::MAX, -1);
                    e.msg(EM_REPLACESEL, 0, wide(&"\r".repeat(120)).as_ptr() as _);
                    e.msg(EM_SETSEL, 0, 0);
                    e.msg(EM_SCROLLCARET, 0, 0);
                }
                app.scrollbar.set(id == VIEW);
                app.layout();
                SetViewportOrgEx(dc, 0, 0, null_mut());
                app.draw(dc, w, height);
                let mut r: RECT = zeroed();
                GetWindowRect(e.0, &mut r);
                SetViewportOrgEx(dc, r.left, r.top, null_mut());
                e.msg(WM_PRINTCLIENT, dc as _, PRF_CLIENT as _);
                if matches!(id, OBJECTS | HEADING | ALIGN_MENU) {
                    let anchor = app.buttons().into_iter().find(|a| a.0 == id).unwrap().1;
                    SetViewportOrgEx(
                        dc,
                        app.px(if id != OBJECTS {
                            anchor.0
                        } else {
                            anchor.0 + anchor.2 - 215
                        }),
                        app.px(anchor.1 + anchor.3 + 3),
                        null_mut(),
                    );
                    let canvas = Canvas { app: &app, dc };
                    let items = match id {
                        HEADING => HEADING_ITEMS.to_vec(),
                        ALIGN_MENU => ALIGN_ITEMS.to_vec(),
                        _ => [OBJECT_ITEMS, &[(0, ""), (0, "No embedded objects")]].concat(),
                    };
                    let menu_height = 2 + items
                        .iter()
                        .map(|(_, s)| if s.is_empty() { 9 } else { 31 })
                        .sum::<i32>();
                    canvas.fill(Box2(0, 0, 215, menu_height), menu_colors(dark).line);
                    let mut y = 1;
                    for (cmd, title) in items {
                        let checked = id == ALIGN_MENU && e.para().alignment_id() == Some(cmd);
                        app.popup.borrow_mut().push((title.into(), checked));
                        let mut row: DRAWITEMSTRUCT = zeroed();
                        row.CtlType = ODT_MENU;
                        row.hDC = dc;
                        row.itemID = cmd as _;
                        row.itemData = 1;
                        let height = if title.is_empty() { 9 } else { 31 };
                        row.rcItem = canvas.rect(Box2(1, y, 213, height));
                        y += height;
                        app.draw_item(&row);
                        app.popup.borrow_mut().clear();
                    }
                } else if id != 0 {
                    flyout::preview(&app, id, dc);
                }
                GdiFlush();
                let size = (width * height * 4) as usize;
                let mut data = b"BM".to_vec();
                data.extend(((54 + size) as u32).to_le_bytes());
                data.extend([0u8; 4]);
                data.extend(54u32.to_le_bytes());
                data.extend(std::slice::from_raw_parts(
                    &info.bmiHeader as *const _ as *const u8,
                    40,
                ));
                data.extend(std::slice::from_raw_parts(bits as *const u8, size));
                std::fs::write(format!("target/preview{suffix}.bmp"), data).unwrap();
            }
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            ReleaseDC(h, screen);
            DestroyWindow(h);
            DeleteObject(app.small_font);
            OleUninitialize();
        }
    }
}
