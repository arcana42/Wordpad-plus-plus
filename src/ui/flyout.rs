//! Shared layout and keyboard navigation for File, View and the two color palettes.
use super::*;
#[cfg(test)]
#[path="audit/flyouts.rs"]
mod audit_flyouts;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Choice {
    Expand(u16),
    SaveAs(u32),
    Command(u16),
    Recent(usize),
    Clear,
    Color(u32),
    Custom,
}
struct Item {
    rect: Box2,
    choice: Choice,
    title: String,
    icon: &'static str,
    detail: String,
    checked: bool,
}
struct Menu<'a> {
    app: &'a App,
    id: u16,
    pane: u16,
    bounds: Box2,
    items: Vec<Item>,
    headings: Vec<(Box2, &'static str)>,
    lines: Vec<Box2>,
    hot: Cell<Option<usize>>,
}
const THEME: [u32; 60] = [
    0xffffff, 0x000000, 0xeeece1, 0x1f497d, 0x4f81bd, 0xc0504d, 0x9bbb59, 0x8064a2, 0x4bacc6,
    0xf79646, 0xf2f2f2, 0x808080, 0xddd9c3, 0xc6d9f1, 0xdbe5f1, 0xf2dcdb, 0xebf1de, 0xe4dfec,
    0xdbeef3, 0xfde9d9, 0xd9d9d9, 0x595959, 0xc4bd97, 0x8db3e2, 0xb8cce4, 0xe6b8b7, 0xd7e4bd,
    0xccc1da, 0xb7dee8, 0xfbd5b5, 0xbfbfbf, 0x404040, 0x948a54, 0x548dd4, 0x95b3d7, 0xd99694,
    0xc3d69b, 0xb2a2c7, 0x92cddc, 0xfac090, 0xa6a6a6, 0x262626, 0x494429, 0x17365d, 0x366092,
    0x953735, 0x76923c, 0x5f497a, 0x31859b, 0xe36c0a, 0x808080, 0x0d0d0d, 0x1d1b10, 0x0f243e,
    0x244062, 0x632523, 0x4f6128, 0x403152, 0x205867, 0x974806,
];
const STANDARD: [u32; 10] = [
    0xc00000, 0xff0000, 0xffc000, 0xffff00, 0x92d050, 0x00b050, 0x00b0f0, 0x0070c0, 0x002060,
    0x7030a0,
];
const MARKERS: [u32; 15] = [
    0x000000, 0x00ff00, 0x00ffff, 0xff00ff, 0x0000ff, 0xff0000, 0x000080, 0x008080, 0x008000,
    0x800080, 0x800000, 0x808000, 0x808080, 0xc0c0c0, 0xffff00,
];

impl<'a> Menu<'a> {
    unsafe fn new(app: &'a App, id: u16) -> Self {
        let (w, h) = app.dimensions();
        let (width, height) = match id {
            COLOR => (264, 313),
            MARK => (204, 220),
            // A notebook adds View, Sidebar.
            VIEW => {
                let step = if h < 495 { 30 } else { 36 };
                (206, 20 + step * if app.in_notebook() { 13 } else { 12 })
            }
            _ => (448, 380),
        };
        let anchor = app
            .buttons()
            .into_iter()
            .find(|v| v.0 == id)
            .map(|a| a.1)
            .unwrap_or(Box2(6, 5, 46, 32));
        let x = if matches!(id, COLOR | MARK) {
            anchor.0 - 26
        } else {
            anchor.0
        };
        let y = if matches!(id, FILE | VIEW) {
            41
        } else {
            anchor.1 + anchor.3 + 3
        };
        let mut m = Self {
            app,
            id,
            pane: 0,
            bounds: Box2(
                x.min(w - width - 3).max(0),
                y.min(h - height - 2).max(0),
                width,
                height,
            ),
            items: vec![],
            headings: vec![],
            lines: vec![],
            hot: Cell::new(None),
        };
        match id {
            FILE => m.file(),
            VIEW => m.view(),
            _ => m.palette(),
        }
        if matches!(id, MARK | COLOR) {
            m.items.sort_by_key(|p| (p.rect.1, p.rect.0));
        }
        m
    }
    fn row(
        &mut self,
        rect: Box2,
        choice: Choice,
        icon: &'static str,
        title: &str,
        detail: &str,
        checked: bool,
    ) {
        self.items.push(Item {
            rect,
            choice,
            title: title.into(),
            icon,
            detail: detail.into(),
            checked,
        });
    }
    fn file(&mut self) {
        for (y, id, icon, label) in [
            (7, NEW, "\u{e8a5}", "New"),
            (43, OPEN, "\u{e8e5}", "Open"),
            (79, SAVE, "\u{e74e}", "Save"),
            (115, AS, "\u{e792}", "Save as"),
            (155, PRINT, "\u{e749}", "Print"),
            (195, AUTO_SAVE, "\u{e823}", "Auto save"),
            (231, ABOUT, "\u{e946}", "About Wordpad++"),
            (267, EXIT, "\u{e8bb}", "Exit"),
        ] {
            // New, Save as and Print also open a pane of choices.
            let split = matches!(id, NEW | AS | PRINT);
            self.row(
                Box2(6, y, if split { 163 } else { 194 }, 35),
                Choice::Command(id),
                icon,
                label,
                "",
                id == AUTO_SAVE && self.app.autosave.enabled.get(),
            );
            if split {
                self.row(Box2(170, y, 30, 35), Choice::Expand(id), "", "", "", false);
            }
        }
        for y in [152, 192] {
            self.lines.push(Box2(15, y, 175, 1));
        }
        if self.pane != 0 {
            self.headings.push((
                Box2(222, 5, 214, 34),
                match self.pane {
                    NEW => "New",
                    AS => "Save as",
                    _ => "Print",
                },
            ));
            self.lines.push(Box2(222, 39, 214, 1));
            let rows: &[(Choice, &str, &str)] = if self.pane == NEW {
                &[
                    (Choice::Command(NEW), "Document", ""),
                    (Choice::Command(NEW_NOTEBOOK), "Notebook", "OneNote"),
                ]
            } else if self.pane == AS {
                &[
                    (Choice::SaveAs(1), "Word document", "DOCX"),
                    (Choice::SaveAs(2), "OpenDocument text", "ODT"),
                    (Choice::SaveAs(3), "Rich text", "RTF"),
                    (Choice::SaveAs(4), "Plain text", "TXT"),
                    (Choice::SaveAs(6), "OneNote", "ONETOC2"),
                    (Choice::Command(PDF), "Export PDF", "PDF"),
                ]
            } else {
                &[
                    (Choice::Command(PRINT), "Print…", ""),
                    (Choice::Command(PREVIEW), "Page preview", ""),
                    (Choice::Command(PAGE_SETUP), "Page setup…", ""),
                ]
            };
            for (n, &(choice, name, detail)) in rows.iter().enumerate() {
                self.row(
                    Box2(213, 46 + n as i32 * 44, 228, 42),
                    choice,
                    match choice {
                        Choice::Command(PRINT) => "\u{e749}",
                        Choice::Command(PAGE_SETUP) => "\u{e8a4}",
                        Choice::Command(PREVIEW) => "\u{e8a1}",
                        Choice::Command(PDF) => "\u{ea90}",
                        Choice::Command(NEW_NOTEBOOK) | Choice::SaveAs(6) => "\u{e7bc}",
                        _ => "\u{e8a5}",
                    },
                    name,
                    detail,
                    false,
                );
            }
            self.row(
                Box2(213, 341, 228, 32),
                Choice::Expand(0),
                "\u{e72b}",
                "Recent documents",
                "",
                false,
            );
            return;
        }
        self.headings
            .push((Box2(222, 5, 214, 34), "Recent documents"));
        self.lines.push(Box2(222, 39, 214, 1));
        let r = self.app.recent.borrow();
        for (i, path) in r.paths.iter().enumerate() {
            let title = path.file_name().unwrap_or_default().to_string_lossy();
            let folder = path
                .parent()
                .unwrap_or(std::path::Path::new(""))
                .to_string_lossy();
            self.row(
                Box2(213, 44 + i as i32 * 42, 228, 42),
                Choice::Recent(i),
                "",
                &title,
                &folder,
                false,
            );
        }
        if !r.paths.is_empty() {
            self.row(
                Box2(213, 341, 228, 32),
                Choice::Clear,
                "\u{e894}",
                "Clear recent list",
                "",
                false,
            );
        }
    }
    fn set_pane(&mut self, pane: u16) {
        self.pane = pane;
        self.items.clear();
        self.lines.clear();
        self.headings.clear();
        if self.id == VIEW {
            self.bounds.2 = if pane == 0 { 206 } else { 408 };
            self.view();
            self.hot.set(self.items.iter().position(|i| i.rect.0 > 206));
            return;
        }
        self.file();
        self.hot
            .set(self.items.iter().position(|item| item.rect.0 > 206));
    }
    fn view(&mut self) {
        let app = self.app;
        let zoom = format!("{}%", app.zoom.get());
        // In a notebook, Sidebar follows Tabs, and the rows below move down.
        let extra = app.in_notebook() as i32;
        let step = (self.bounds.3 - 20) / (12 + extra);
        let row = |n: i32| {
            7 + n * step
                + if n >= 8 + extra {
                    8
                } else if n >= 3 {
                    4
                } else {
                    0
                }
        };
        let sidebar = (extra == 1).then(|| (4, SHOW_SIDEBAR, "\u{e90c}", "Sidebar", "", app.show_pages.get()));
        let below = |n: i32| n + extra;
        let mut rows = vec![
            (0, PLUS, "\u{e8a3}", "Zoom in", "", false),
            (1, MINUS, "\u{e71f}", "Zoom out", "", false),
            (2, RESET, "\u{e9a6}", "Reset zoom", zoom.as_str(), false),
            // With a OneNote notebook open, section tabs take the ruler's place.
            if app.in_notebook() {
                (3, RULER, "\u{e8a9}", "Tabs", "", app.tabs.get())
            } else {
                (3, RULER, "\u{ed5e}", "Ruler", "", app.ruler.get())
            },
            (below(4), STATUS, "\u{e9e9}", "Status bar", "", app.status.get()),
            (
                below(5),
                SHOW_SCROLL,
                "\u{e8cb}",
                "Scroll bar",
                "",
                app.scrollbar.get(),
            ),
            (below(6), FOLD, "\u{e8a0}", "Ribbon", "", !app.folded.get()),
            (below(7), DARK, "\u{e708}", "Dark mode", "", app.dark.get()),
            (below(8), PARAGRAPH, "\u{e8e4}", "Paragraph and tabs", "", false),
        ];
        // Arrow keys follow the rows in order.
        if let Some(r) = sidebar {
            rows.insert(4, r);
        }
        for (n, id, icon, label, detail, on) in rows {
            self.row(
                Box2(6, row(n), 194, step - 1),
                Choice::Command(id),
                icon,
                label,
                detail,
                on,
            );
        }
        for y in [row(3) - 3, row(below(8)) - 3] {
            self.lines.push(Box2(15, y, 175, 1));
        }
        let mut y = row(below(9));
        for (title, first, selected, labels) in [
            (
                "Word wrap",
                NOWRAP,
                app.wrap.get(),
                &["No wrap", "Wrap to window", "Wrap to page"][..],
            ),
            (
                "Measurement units",
                INCHES,
                app.units.get(),
                &["Inches", "Centimeters", "Points", "Picas"][..],
            ),
            (
                "Columns",
                ONE_COLUMN,
                match app.objects.borrow().count() {
                    1 => ONE_COLUMN,
                    2 => TWO_COLUMNS,
                    3 => THREE_COLUMNS,
                    _ => 0,
                },
                &["One column", "Two columns", "Three columns"][..],
            ),
        ] {
            self.row(
                Box2(6, y, 194, step - 1),
                Choice::Expand(first),
                match first {
                    NOWRAP => "\u{e751}",
                    INCHES => "\u{ed5e}",
                    _ => "\u{e8fd}",
                },
                title,
                "",
                false,
            );
            if self.pane == first {
                let top = y.min(self.bounds.3 - 8 - labels.len() as i32 * 34);
                for (n, label) in labels.iter().enumerate() {
                    let cmd = first + n as u16;
                    self.row(
                        Box2(211, top + n as i32 * 34, 192, 34),
                        Choice::Command(cmd),
                        "",
                        label,
                        "",
                        cmd == selected,
                    );
                }
            }
            y += step;
        }
    }
    fn palette(&mut self) {
        let mark = self.id == MARK;
        let current = if mark {
            self.app.marker.get()
        } else {
            self.app.ink.get()
        };
        let Box2(_, _, w, h) = self.bounds;
        if mark {
            self.headings
                .push((Box2(13, 3, 178, 29), "Text highlight color"));
            self.row(
                Box2(6, 145, w - 12, 32),
                Choice::Command(CLEAR_MARK),
                "\u{e711}",
                "No color",
                "",
                current.is_none(),
            );
        } else {
            self.row(
                Box2(6, 5, w - 12, 33),
                Choice::Command(AUTO_COLOR),
                "\u{e739}",
                "Automatic",
                "",
                current.is_none(),
            );
            self.headings.push((Box2(13, 39, 225, 27), "Theme colors"));
            self.headings
                .push((Box2(13, 210, 225, 27), "Standard colors"));
        }
        let grid = |m: &mut Self, colors: &[u32], n: i32, top: i32, step: i32| {
            for (i, color) in colors.iter().enumerate() {
                let x = 12 + i as i32 % n * step;
                let y = top + i as i32 / n * step + if top == 66 && i >= 10 { 5 } else { 0 };
                m.row(
                    Box2(x, y, step, step),
                    Choice::Color(*color),
                    "",
                    "",
                    "",
                    current == Some(*color),
                );
            }
        };
        if mark {
            grid(self, &MARKERS, 5, 34, 36)
        } else {
            grid(self, &THEME, 10, 66, 24);
            grid(self, &STANDARD, 10, 238, 24);
        }
        self.lines.push(Box2(12, h - 41, w - 24, 1));
        self.row(
            Box2(6, h - 37, w - 12, 32),
            Choice::Custom,
            "\u{e790}",
            "More colors…",
            "",
            false,
        );
    }
    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.items.iter().position(|v| v.rect.inside(x, y))
    }
    fn navigate(&self, key: u16) -> Option<usize> {
        let Some(i) = self.hot.get() else {
            return Some(if matches!(key, VK_END | VK_UP) {
                self.items.len() - 1
            } else {
                0
            });
        };
        match key {
            VK_HOME => return Some(0),
            VK_END => return Some(self.items.len() - 1),
            VK_TAB => return Some((i + 1) % self.items.len()),
            _ => {}
        }
        let center = |b: Box2| (b.0 + b.2 / 2, b.1 + b.3 / 2);
        let (x, y) = center(self.items[i].rect);
        self.items
            .iter()
            .enumerate()
            .filter_map(|(j, item)| {
                let (a, b) = center(item.rect);
                let (dx, dy) = match key {
                    VK_RIGHT => (a - x, b - y),
                    VK_LEFT => (x - a, b - y),
                    VK_DOWN => (b - y, a - x),
                    _ => (y - b, a - x),
                };
                if dx <= 0 {
                    return None;
                }
                if matches!(key, VK_UP | VK_DOWN)
                    && matches!(item.choice, Choice::Expand(NEW | AS | PRINT))
                {
                    return None;
                }
                let vertical = matches!(key, VK_UP | VK_DOWN);
                let split = 206;
                if vertical && matches!(self.id, FILE | VIEW) && (a < split) != (x < split) {
                    return None;
                }
                if !vertical && matches!(self.id, COLOR | MARK) && dy != 0 {
                    return None;
                }
                Some((dx * 4 + dy.abs(), j))
            })
            .min()
            .map(|p| p.1)
            .or(Some(i))
    }

    fn view_extension(&self) -> Option<Box2> {
        if self.id != VIEW || self.pane == 0 {
            return None;
        }
        let mut rows = self.items.iter().filter(|i| i.rect.0 > 206);
        let first = rows.next()?.rect;
        let last = rows.next_back().map_or(first, |i| i.rect);
        let top = first.1 - 5;
        Some(Box2(206, top, self.bounds.2 - 206, last.1 + last.3 + 5 - top))
    }
    unsafe fn draw(&self, dc: HDC) {
        let c = Canvas { dc, app: self.app };
        SetBkMode(dc, TRANSPARENT as _);
        let glass_menu = matches!(self.id, FILE | VIEW);
        let mut colors = menu_colors(glass_menu || self.app.dark.get());
        if glass_menu {
            colors.hover = glass::MENU_HOVER;
            colors.line = glass::MENU_EDGE;
        }
        let MenuColors {
            panel,
            side,
            ink,
            dim,
            line,
            accent,
            hover,
        } = colors;
        let Box2(left, _, w, h) = self.bounds;
        c.fill(Box2(0, 0, w, h), line);
        let split = self.id == FILE || (self.id == VIEW && self.pane != 0);
        let body = Box2(1, 1, w - 2, h - 2);
        if glass_menu {
            // Use the title bar's coordinate system even when a pane opens.
            // Scaling the stops to the popup made its right half look navy.
            let saved = SaveDC(dc);
            let r = c.rect(body);
            IntersectClipRect(dc, r.left, r.top, r.right, r.bottom);
            let width = self.app.dimensions().0.max(left + w);
            c.glass(Box2(-left, 1, width, h - 2), &glass::TOP, true);
            RestoreDC(dc, saved);
            if let Some(Box2(x, y, width, height)) = self.view_extension() {
                for edge in [y, y + height - 1] {
                    c.fill(Box2(x, edge, width, 1), line);
                }
            }
        } else {
            c.fill(body, panel);
            if split {
                c.fill(Box2(206, 1, w - 207, h - 2), side);
            }
        }
        if split {
            c.fill(Box2(205, 1, 1, h - 2), line);
        }
        for b in &self.lines {
            c.fill(*b, line);
        }
        for (b, label) in &self.headings {
            c.text(*b, label, 14, accent, 600, "Segoe UI", DT_LEFT);
        }
        if self.id == FILE && self.pane == 0 && self.app.recent.borrow().paths.is_empty() {
            c.text(
                Box2(222, 50, 214, 34),
                "No recent documents",
                14,
                dim,
                400,
                "Segoe UI",
                DT_LEFT,
            );
        }
        for (i, item) in self.items.iter().enumerate() {
            let Box2(x, y, w, h) = item.rect;
            let hot = self.hot.get() == Some(i);
            if let Choice::Color(color) = item.choice {
                if hot || item.checked {
                    c.fill(item.rect, if hot { 0xffc153 } else { accent });
                }
                c.fill(
                    Box2(x + 2, y + 2, w - 4, h - 4),
                    if hot || item.checked { panel } else { line },
                );
                c.fill(Box2(x + 3, y + 3, w - 6, h - 6), color);
                if item.checked {
                    let light =
                        (color >> 16) * 299 + (color >> 8 & 255) * 587 + (color & 255) * 114
                            > 144000;
                    c.glyph(
                        item.rect,
                        "\u{e73e}",
                        11,
                        if light { 0x101010 } else { 0xffffff },
                    );
                }
                continue;
            }
            if hot || self.pane != 0 && item.choice == Choice::Expand(self.pane) {
                c.round(item.rect, hover, 4);
            }
            if let Choice::Expand(NEW | AS | PRINT) = item.choice {
                c.fill(Box2(x, y + 4, 1, h - 8), line);
                c.glyph(item.rect, "\u{e76c}", 11, accent);
                continue;
            }
            if self.id == VIEW && matches!(item.choice, Choice::Expand(_)) {
                c.glyph(Box2(x + w - 30, y, 25, h), "\u{e76c}", 11, accent);
            }
            if let Choice::Recent(_) = item.choice {
                c.text(
                    Box2(x + 10, y + 1, w - 20, 21),
                    &item.title,
                    14,
                    ink,
                    500,
                    "Segoe UI",
                    DT_LEFT,
                );
                c.text(
                    Box2(x + 10, y + 20, w - 20, 18),
                    &item.detail,
                    12,
                    dim,
                    400,
                    "Segoe UI",
                    DT_LEFT | DT_PATH_ELLIPSIS,
                );
                continue;
            }
            let icon = if item.icon.is_empty() && item.checked {
                "\u{e73e}"
            } else {
                item.icon
            };
            c.glyph(
                Box2(x, y, 38, h),
                icon,
                if h < 30 { 12 } else { 17 },
                accent,
            );
            let space = if item.detail.is_empty() {
                if item.checked && !item.icon.is_empty() {
                    30
                } else {
                    8
                }
            } else {
                51
            };
            c.text(
                Box2(x + 40, y, w - 40 - space, h),
                &item.title,
                14,
                ink,
                400,
                "Segoe UI",
                DT_LEFT,
            );
            if !item.detail.is_empty() {
                c.text(
                    Box2(x + w - 96, y, 86, h),
                    &item.detail,
                    12,
                    dim,
                    400,
                    "Segoe UI",
                    DT_RIGHT,
                );
            }
            if item.checked && !item.icon.is_empty() {
                let pos = if item.detail.is_empty() {
                    w - 32
                } else {
                    w - 85
                };
                c.glyph(Box2(x + pos, y, 22, h), "\u{e73e}", 13, accent);
            }
        }
    }
}
unsafe extern "system" fn proc(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    let state = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Menu;
    if !state.is_null() && msg == WM_PAINT {
        let menu = &*state;
        let mut ps = zeroed();
        let dc = BeginPaint(h, &mut ps);
        let mem = CreateCompatibleDC(dc);
        let (width, height) = (menu.app.px(menu.bounds.2), menu.app.px(menu.bounds.3));
        // A child popup straddles the DWM frame and the opaque editor.
        // Set alpha explicitly so Windows cannot tint only the upper rows.
        let mut bits = null_mut();
        let mut bmp = null_mut();
        if matches!(menu.id, FILE | VIEW) && menu.app.glass.get().is_some() {
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as _;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        }
        if bmp.is_null() {
            bits = null_mut();
            bmp = CreateCompatibleBitmap(dc, width, height);
        }
        let old = SelectObject(mem, bmp);
        menu.draw(mem);
        if !bits.is_null() {
            GdiFlush();
            for p in std::slice::from_raw_parts_mut(bits.cast::<u32>(), width as usize * height as usize) {
                *p |= 0xff000000;
            }
        }
        BitBlt(dc, 0, 0, width, height, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(h, &ps);
        return 0;
    }
    DefWindowProcW(h, msg, w, l)
}
unsafe fn choose(menu: &Menu) -> Option<Choice> {
    let app = menu.app;
    let restore = app.typing_editor().0;
    let class = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: GetModuleHandleW(null()),
        lpszClassName: w!("WordpadPlusPlusMenu"),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..zeroed()
    };
    RegisterClassW(&class);
    let Box2(x, y, w, h) = menu.bounds;
    let hwnd = CreateWindowExW(
        0,
        class.lpszClassName,
        wide(tool(menu.id).1).as_ptr(),
        WS_CHILD,
        app.px(x),
        app.px(y),
        app.px(w),
        app.px(h),
        app.hwnd,
        null_mut(),
        class.hInstance,
        null(),
    );
    if hwnd.is_null() {
        return None;
    }
    if let Some(Box2(_, top, _, height)) = menu.view_extension() {
        let region = CreateRectRgn(0, 0, app.px(206), app.px(h));
        let sub = CreateRectRgn(app.px(206), app.px(top), app.px(w), app.px(top + height));
        CombineRgn(region, region, sub, RGN_OR);
        DeleteObject(sub);
        if SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
        }
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr(menu));
    SetWindowPos(
        hwnd,
        HWND_TOP,
        0,
        0,
        0,
        0,
        SWP_NOSIZE | SWP_NOMOVE | SWP_SHOWWINDOW,
    );
    SetFocus(hwnd);
    let mut result = None;
    let mut msg: MSG = zeroed();
    while IsWindow(hwnd) != 0 && GetFocus() == hwnd {
        let status = GetMessageW(&mut msg, null_mut(), 0, 0);
        if status <= 0 {
            if status == 0 {
                PostQuitMessage(msg.wParam as _)
            }
            break;
        }
        if msg.message == WM_SYSKEYDOWN && matches!(msg.wParam, 70 | 86) {
            result = Some(Choice::Command(match msg.wParam {
                70 => FILE,
                _ => VIEW,
            }));
            break;
        }
        if msg.message == WM_CLOSE
            || msg.message == WM_NCLBUTTONDOWN
            || msg.message == WM_RBUTTONDOWN
            || msg.message == WM_MOUSEWHEEL
            || msg.message == WM_SYSKEYDOWN
            || (msg.message == WM_LBUTTONDOWN && msg.hwnd != hwnd)
        {
            if msg.hwnd != hwnd && msg.message != WM_RBUTTONDOWN {
                let same = msg.hwnd == app.hwnd
                    && msg.message == WM_LBUTTONDOWN
                    && app.hit(POINT {
                        x: msg.lParam as i16 as i32,
                        y: (msg.lParam >> 16) as i16 as i32,
                    }) == menu.id;
                if !same {
                    PostMessageW(msg.hwnd, msg.message, msg.wParam, msg.lParam);
                }
            }
            break;
        }
        if msg.hwnd == hwnd && matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN) {
            let index = menu.hit(
                msg.lParam as i16 as i32 * 96 / app.dpi,
                (msg.lParam >> 16) as i16 as i32 * 96 / app.dpi,
            );
            if menu.id == VIEW && msg.message == WM_MOUSEMOVE {
                if let Some(i) = index {
                    if let Choice::Expand(id) = menu.items[i].choice {
                        if menu.pane != id {
                            result = Some(Choice::Expand(id));
                            break;
                        }
                    }
                }
            }
            if msg.message == WM_LBUTTONDOWN {
                if let Some(i) = index {
                    result = Some(menu.items[i].choice);
                    break;
                }
            }
            if menu.hot.replace(index) != index {
                InvalidateRect(hwnd, null(), 0);
            }
            continue;
        }
        if msg.message == WM_KEYDOWN {
            let key = msg.wParam as u16;
            if GetKeyState(VK_CONTROL as i32) < 0 {
                PostMessageW(app.edit.get().0, msg.message, msg.wParam, msg.lParam);
                break;
            }
            match key {
                VK_LEFT if menu.id == VIEW && menu.pane != 0 => {
                    result = Some(Choice::Expand(0));
                    break;
                }
                VK_RIGHT if menu.id == VIEW => {
                    if let Some(Choice::Expand(id)) = menu.hot.get().map(|i| menu.items[i].choice) {
                        result = Some(Choice::Expand(id));
                        break;
                    }
                }
                VK_ESCAPE if menu.pane != 0 => {
                    result = Some(Choice::Expand(0));
                    break;
                }
                VK_ESCAPE => break,
                VK_RIGHT
                    if menu.id == FILE
                        && menu.hot.get().is_some_and(|i| {
                            matches!(
                                menu.items[i].choice,
                                Choice::Command(NEW | AS | PRINT) | Choice::Expand(NEW | AS | PRINT)
                            )
                        }) =>
                {
                    if let Choice::Command(id) | Choice::Expand(id) = menu.items[menu.hot.get().unwrap()].choice {
                        result = Some(Choice::Expand(id));
                    }
                    break;
                }
                VK_SPACE | VK_RETURN => {
                    if let Some(i) = menu.hot.get() {
                        result = Some(menu.items[i].choice);
                        break;
                    }
                }
                VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_TAB => {
                    menu.hot.set(menu.navigate(key));
                    InvalidateRect(hwnd, null(), 0);
                }
                49..=55 if menu.id == FILE && menu.pane == 0 => {
                    let n = (key - 49) as usize;
                    if n < app.recent.borrow().paths.len() {
                        result = Some(Choice::Recent(n));
                        break;
                    }
                }
                _ => {}
            }
            continue;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if IsWindow(hwnd) != 0 {
        DestroyWindow(hwnd);
    }
    if IsWindow(app.hwnd) != 0 {
        if GetActiveWindow() == app.hwnd {
            SetFocus(if IsWindow(restore) != 0 { restore } else { app.edit.get().0 });
        }
        InvalidateRect(app.edit.get().0, null(), 0);
    }
    result
}
impl App {
    pub(crate) unsafe fn set_color(&self, mark: bool, value: Option<u32>) {
        let editor = self.typing_editor();
        if mark {
            self.marker.set(value)
        } else {
            self.ink.set(value)
        }
        if let Some(rgb) = value {
            editor.paint_color(mark, rgb)
        } else {
            editor.format_command(if mark { CLEAR_MARK } else { AUTO_COLOR })
        }
        if editor.dirty() {
            self.schedule_draft()
        }
        self.redraw();
    }
    pub(crate) unsafe fn flyout(&self, id: u16) {
        let mut menu = Menu::new(self, id);
        self.hover.set(id);
        self.redraw();
        let choice = loop {
            match choose(&menu) {
                Some(Choice::Expand(pane)) if IsWindow(self.hwnd) != 0 => {
                    let old = menu.pane;
                    menu.set_pane(pane);
                    if pane == 0 && id == VIEW {
                        menu.hot.set(
                            menu.items
                                .iter()
                                .position(|i| i.choice == Choice::Expand(old)),
                        );
                    }
                }
                other => break other,
            }
        };
        self.hover.set(0);
        if IsWindow(self.hwnd) == 0 {
            return;
        }
        self.redraw();
        match choice {
            Some(Choice::Command(cmd)) => self.command(cmd),
            Some(Choice::SaveAs(index)) => self.save_as(true, false, None, Some(index)),
            Some(Choice::Expand(_)) => {}
            Some(Choice::Recent(n)) => {
                let path = self.recent.borrow().paths.get(n).cloned();
                if let Some(path) = path {
                    self.request(Action::Open(path));
                }
            }
            Some(Choice::Clear) => self.recent.borrow_mut().clear(),
            Some(Choice::Color(value)) => self.set_color(id == MARK, Some(value)),
            Some(Choice::Custom) => {
                let initial = if id == MARK {
                    self.marker.get().unwrap_or(0)
                } else {
                    self.ink.get().unwrap_or(0)
                };
                if let Some(value) = self.edit.get().choose_color(self.hwnd, initial) {
                    self.set_color(id == MARK, Some(value));
                }
            }
            None => {}
        }
    }
}
#[cfg(test)]
pub(super) unsafe fn preview(app: &App, id: u16, dc: HDC) {
    let mut menu = Menu::new(app, match id { AS => FILE, NOWRAP => VIEW, _ => id });
    if matches!(id, AS | NOWRAP) {
        menu.set_pane(id);
    }
    let saved = SaveDC(dc);
    SetViewportOrgEx(dc, app.px(menu.bounds.0), app.px(menu.bounds.1), null_mut());
    if let Some(Box2(x, y, width, height)) = menu.view_extension() {
        ExcludeClipRect(dc, app.px(x), 0, app.px(x + width), app.px(y));
        ExcludeClipRect(dc, app.px(x), app.px(y + height), app.px(x + width), app.px(menu.bounds.3));
    }
    menu.draw(dc);
    RestoreDC(dc, saved);
}

#[test]
fn menu_layout_and_keyboard() {
    unsafe {
        crate::scroll::with_editor(|app| {
            let e = app.edit.get();
            SetWindowTextW(e.0, wide("Sample").as_ptr());
            e.msg(EM_SETSEL, 0, 6);
            for n in 0..7 {
                app.recent
                    .borrow_mut()
                    .remember(&PathBuf::from(format!("{n}.odt")));
            }
            for id in [VIEW, FILE, COLOR, MARK] {
                let m = Menu::new(app, id);
                for (i, item) in m.items.iter().enumerate() {
                    assert!(!item.detail.contains("Ctrl+") && !item.detail.contains("Alt+"));
                    let Box2(x, y, w, h) = item.rect;
                    assert!(x >= 0 && y >= 0 && x + w <= m.bounds.2 && y + h <= m.bounds.3);
                    assert_eq!(m.hit(x + w / 2, y + h / 2), Some(i));
                    assert_eq!(m.hit(x + w - 1, y + h - 1), Some(i));
                }
            }
            let mut file = Menu::new(app, FILE);
            for (cmd, choice) in [(AS, Choice::SaveAs(1)), (PRINT, Choice::Command(PRINT))] {
                file.set_pane(cmd);
                assert_eq!(file.items[file.hot.get().unwrap()].choice, choice);
            }
            let mut view = Menu::new(app, VIEW);
            assert_eq!(view.bounds.2, 206);
            assert!(view
                .items
                .iter()
                .any(|i| i.choice == Choice::Command(SHOW_SCROLL)));
            assert!(!view
                .items
                .iter()
                .any(|i| matches!(i.choice, Choice::Command(PREVIEW | PDF | PAGE_SETUP))));
            for first in [NOWRAP, INCHES, ONE_COLUMN] {
                assert!(view.items.iter().any(|i| i.choice == Choice::Expand(first)));
                view.set_pane(first);
                assert_eq!(
                    view.items[view.hot.get().unwrap()].choice,
                    Choice::Command(first)
                );
            }
            let keys = |id, keys: &[u16]| {
                for key in keys {
                    PostMessageW(app.hwnd, WM_KEYDOWN, *key as _, 0);
                }
                app.command(id);
            };
            for id in [SAVE, UNDO, REDO] {
                assert!(!app.buttons().iter().any(|(i, b)| *i == id && b.1 < 42));
            }
            let down = MSG {
                hwnd: e.0,
                message: WM_KEYDOWN,
                wParam: VK_DOWN as usize,
                lParam: 1,
                ..zeroed()
            };
            assert!(shortcut(app, &down));
            assert!(app.ribbon_snapshot.get().is_some());
            e.msg(EM_SETSEL, 0, 6);
            keys(VIEW, &[VK_END, VK_RIGHT, VK_LEFT, VK_ESCAPE]);
            assert!(app.ribbon_snapshot.get().is_none());
            keys(VIEW, &[VK_DOWN, VK_RETURN]);
            assert_eq!(app.zoom.get(), 110);
            assert_eq!(app.marker.get(), Some(0));
            let initial = Menu::new(app, MARK);
            assert!(initial
                .items
                .iter()
                .any(|i| i.choice == Choice::Color(0) && i.checked));
            keys(MARK, &[VK_DOWN, VK_RETURN]);
            assert_eq!(e.format().back, 0);
            keys(MARK, &[VK_DOWN, VK_RIGHT, VK_RETURN]);
            assert_eq!(app.marker.get(), Some(MARKERS[1]));
            assert_eq!(e.msg(EM_GETSEL, 0, 0), 6 << 16);
            assert_eq!(e.format().back, rgb(MARKERS[1]));
            e.paint_color(true, 0x123456);
            keys(MARK, &[VK_ESCAPE]);
            assert_eq!(e.format().back, rgb(0x123456));
            assert_eq!(app.marker.get(), Some(MARKERS[1]));
            keys(COLOR, &[VK_DOWN, VK_DOWN, VK_RETURN]);
            assert_eq!(app.ink.get(), Some(rgb(e.format().color)));
            unsafe extern "system" fn click_color(hwnd: HWND, _: u32, id: usize, _: u32) {
                KillTimer(hwnd, id);
                let target = GetFocus();
                if GetParent(target) == hwnd {
                    let dpi = GetDpiForWindow(hwnd) as isize;
                    let x = 24 * dpi / 96;
                    let y = 250 * dpi / 96;
                    PostMessageW(target, WM_LBUTTONDOWN, 1, x | (y << 16));
                } else {
                    PostMessageW(hwnd, WM_KEYDOWN, VK_ESCAPE as _, 0);
                }
            }
            assert_ne!(SetTimer(app.hwnd, 72, 20, Some(click_color)), 0);
            app.command(COLOR);
            assert_eq!(app.ink.get(), Some(STANDARD[0]));
            assert_eq!(e.format().color, rgb(STANDARD[0]));
            app.command(AUTO_COLOR);
            assert_eq!(app.ink.get(), None);
            keys(
                FILE,
                &[
                    VK_DOWN, VK_DOWN, VK_DOWN, VK_DOWN, VK_RIGHT, VK_ESCAPE, VK_ESCAPE,
                ],
            );
            assert_eq!(app.recent.borrow().paths.len(), 7);
            keys(FILE, &[VK_END, VK_RETURN]);
            assert!(app.recent.borrow().paths.is_empty());
            assert_eq!(window_text(e.0), "Sample");
            MoveWindow(app.hwnd, 0, 0, app.px(MIN_WIDTH), app.px(MIN_HEIGHT), 0);
            let mut compact = Menu::new(app, VIEW);
            compact.set_pane(INCHES);
            assert!(compact.bounds.1 + compact.bounds.3 <= MIN_HEIGHT);
            assert!(compact
                .items
                .iter()
                .all(|item| item.rect.1 + item.rect.3 <= compact.bounds.3));
        })
    }
}
