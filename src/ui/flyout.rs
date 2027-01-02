//! Shared layout and keyboard navigation for File, View and the two color palettes.
use super::*;
use windows_sys::Win32::UI::Input::Ime::ImmAssociateContext;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Choice {
    Expand(u16),
    SaveAs(u32),
    Command(u16),
    Recent(usize),
    Clear,
    /// The File menu's right pane: recent documents or version history.
    Versions(bool),
    /// A version, by its index in the document's history (newest first).
    Version(usize),
    /// A page of the version history.
    Page(usize),
    Color(u32),
    Custom,
    /// The state of Sync came in: show it.
    Refresh,
}
struct Item {
    rect: Box2,
    choice: Choice,
    title: String,
    icon: &'static str,
    detail: String,
    checked: bool,
    /// Grayed out.
    off: bool,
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
    /// The open document's versions, newest first, when the File menu
    /// shows version history.
    versions: Vec<crate::history::Version>,
    /// The versions of the page shown, in a OneNote notebook.
    history: Option<crate::onenote_write::History>,
    page: usize,
    /// Shown when the right pane has nothing to list.
    empty: Option<&'static str>,
    sync: Option<crate::sync::Status>,
}
use crate::shared::{MARKERS, STANDARD, THEME};
/// Versions listed per page of the File menu.
const VERSION_ROWS: usize = 7;

impl Item {
    /// A grayed row is passed over, unless it can say why.
    fn choosable(&self) -> bool {
        !self.off || self.detail.ends_with('?')
    }
}
impl<'a> Menu<'a> {
    unsafe fn new(app: &'a App, id: u16) -> Self {
        let (w, h) = app.dimensions();
        let (width, height) = match id {
            COLOR => (264, 313),
            MARK if app.pdf().is_none() => (204, 220),
            // The widths of the pen are below its colors.
            DRAW if app.pdf().is_some() => (204, 186 + 3 * 32 + 8),
            MARK | DRAW => (204, 186),
            // A notebook adds View, Sidebar.
            VIEW if app.pdf().is_some() => (206, 20 + 36 * 8),
            VIEW => {
                let step = if h < 495 { 30 } else { 36 };
                (206, 20 + step * if app.in_notebook() { 13 } else { 12 })
            }
            _ => (462, 380),
        };
        let anchor = app
            .buttons()
            .into_iter()
            .find(|v| v.0 == id)
            .map(|a| a.1)
            .unwrap_or(Box2(6, 5, 46, 32));
        let x = if matches!(id, COLOR | MARK | DRAW) {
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
            versions: vec![],
            history: None,
            page: 0,
            empty: None,
            sync: None,
        };
        match id {
            FILE => m.file(),
            VIEW => m.view(),
            _ => m.palette(),
        }
        if matches!(id, MARK | COLOR | DRAW) {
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
            off: false,
        });
    }
    fn file(&mut self) {
        use crate::sync::Status;
        self.sync = crate::sync::status();
        let syncs = self.sync == Some(Status::On);
        for (y, id, icon, label) in [
            (7, NEW, "\u{e8a5}", "New"),
            (43, OPEN, "\u{e8e5}", "Open"),
            (79, SAVE, "\u{e74e}", "Save"),
            (115, AS, "\u{e792}", "Save as"),
            (155, PRINT, "\u{e749}", "Print"),
            (195, AUTO_SAVE, "\u{e823}", "Auto save"),
            (231, ENCRYPT, "\u{e72e}", "Encryption"),
            (267, SYNC, "\u{e895}", "Sync"),
            (303, ABOUT, "\u{e946}", "About Wordpad++"),
            (339, EXIT, "\u{e8bb}", "Exit"),
        ] {
            // New, Save as and Print also open a pane of choices, and so does
            // Sync when it is on.
            let split = matches!(id, NEW | AS | PRINT) || (id == SYNC && syncs);
            self.row(
                Box2(6, y, if split { 163 } else { 194 }, 35),
                Choice::Command(id),
                icon,
                label,
                "",
                (id == AUTO_SAVE && self.app.autosave.enabled.get()) || (id == ENCRYPT && self.app.pdf().map_or(self.app.password.borrow().is_some(), |p| p.view.borrow().locked())) || (id == SYNC && syncs),
            );
            if id == SYNC {
                let item = self.items.last_mut().unwrap();
                match &self.sync {
                    None => item.off = true,
                    Some(Status::Unavailable(short, _)) => {
                        item.off = true;
                        item.detail = (*short).into();
                    }
                    Some(Status::Stopped) => item.detail = "start…".into(),
                    Some(Status::On) => item.detail = crate::sync::idle().into(),
                    Some(_) => {}
                }
            }
            if split {
                self.row(Box2(170, y, 30, 35), Choice::Expand(id), "", "", "", false);
            }
        }
        for y in [152, 192] {
            self.lines.push(Box2(15, y, 175, 1));
        }
        if self.pane != 0 {
            self.headings.push((
                Box2(222, 5, 228, 34),
                match self.pane {
                    NEW => "New",
                    AS => "Save as",
                    SYNC => "Sync",
                    _ => "Print",
                },
            ));
            self.lines.push(Box2(222, 39, 228, 1));
            let rows: &[(Choice, &str, &str)] = if self.pane == NEW {
                &[
                    (Choice::Command(NEW), "Document", ""),
                    (Choice::Command(NEW_NOTEBOOK), "Notebook", "OneNote"),
                ]
            } else if self.pane == AS && self.app.pdf().is_some() {
                &[(Choice::Command(AS), "PDF document", "PDF")]
            } else if self.pane == PRINT && self.app.pdf().is_some() {
                &[(Choice::Command(PRINT), "Print…", "")]
            } else if self.pane == AS {
                &[
                    (Choice::SaveAs(1), "Word document", "DOCX"),
                    (Choice::SaveAs(2), "OpenDocument text", "ODT"),
                    (Choice::SaveAs(3), "Rich text", "RTF"),
                    (Choice::SaveAs(4), "Plain text", "TXT"),
                    (Choice::SaveAs(6), "OneNote notebook", "ONETOC2"),
                    (Choice::SaveAs(7), "OneNote package", "ONEPKG"),
                    (Choice::Command(PDF), "Export PDF", "PDF"),
                ]
            } else if self.pane == SYNC {
                &[
                    (Choice::Command(SYNC_CONNECT), "Connect a device…", ""),
                    (Choice::Command(SYNC_FOLDER), "Open the synced folder", ""),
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
                    Box2(213, 46 + n as i32 * if rows.len() > 6 { 42 } else { 44 }, 242, 42),
                    choice,
                    match choice {
                        Choice::Command(PRINT) => "\u{e749}",
                        Choice::Command(PAGE_SETUP) => "\u{e8a4}",
                        Choice::Command(PREVIEW) => "\u{e8a1}",
                        Choice::Command(PDF) => "\u{ea90}",
                        Choice::Command(SYNC_CONNECT) => "\u{e710}",
                        Choice::Command(SYNC_FOLDER) => "\u{e8b7}",
                        Choice::Command(NEW_NOTEBOOK) | Choice::SaveAs(6 | 7) => "\u{e7bc}",
                        _ => "\u{e8a5}",
                    },
                    name,
                    detail,
                    false,
                );
            }
            self.row(
                Box2(213, 341, 242, 32),
                Choice::Expand(0),
                "\u{e72b}",
                "Recent documents",
                "",
                false,
            );
            return;
        }
        // A toggle between recent documents and the version history.
        let versions = crate::prefs::get().versions;
        self.row(Box2(218, 7, 115, 28), Choice::Versions(false), "", "Recent", "", !versions);
        self.row(Box2(337, 7, 115, 28), Choice::Versions(true), "", "Versions", "", versions);
        self.lines.push(Box2(222, 39, 228, 1));
        if versions {
            return self.version_rows();
        }
        self.empty = None;
        let r = self.app.recent.borrow();
        for (i, path) in r.paths.iter().enumerate() {
            let title = path.file_name().unwrap_or_default().to_string_lossy();
            let folder = path
                .parent()
                .unwrap_or(std::path::Path::new(""))
                .to_string_lossy();
            self.row(
                Box2(213, 44 + i as i32 * 42, 242, 42),
                Choice::Recent(i),
                "",
                &title,
                &folder,
                false,
            );
        }
        if !r.paths.is_empty() {
            self.row(
                Box2(213, 341, 242, 32),
                Choice::Clear,
                "\u{e894}",
                "Clear recent list",
                "",
                false,
            );
        }
    }
    /// The open document's versions, a page at a time.
    fn version_rows(&mut self) {
        let path = self.app.path.borrow().clone();
        self.versions = match &path {
            Some(p) if !self.app.in_notebook() && crate::history::applies(p) => crate::history::list(p),
            _ => vec![],
        };
        let notebook = self.app.in_notebook();
        if notebook && self.history.is_none() {
            self.history = unsafe { self.app.page_history() };
        }
        let mut listed: Vec<(String, String)> = self.versions.iter().map(|v| (crate::history::when(v), crate::history::detail(v))).collect();
        if let Some(h) = &self.history {
            listed = h.versions.iter().map(crate::history::page_row).collect();
        }
        self.empty = if self.app.pdf().is_some() {
            Some("PDF files have no version history: it would keep what you delete.")
        } else if self.app.vault.borrow().is_some() {
            Some("Vaults have no version history.")
        } else if path.is_none() && notebook {
            Some("Save the notebook to start its pages' version history.")
        } else if notebook && listed.is_empty() {
            Some("No versions of this page yet. Saving a changed page keeps the one before.")
        } else if path.is_none() {
            Some("Save the document to start its version history.")
        } else if listed.is_empty() {
            Some("No versions yet. Each save and auto save adds one.")
        } else {
            None
        };
        let pages = listed.len().div_ceil(VERSION_ROWS).max(1);
        self.page = self.page.min(pages - 1);
        let first = self.page * VERSION_ROWS;
        let rows = listed.into_iter().enumerate().skip(first).take(VERSION_ROWS);
        for (n, (i, (when, detail))) in rows.enumerate() {
            self.row(Box2(213, 44 + n as i32 * 42, 242, 42), Choice::Version(i), "", &when, &detail, false);
        }
        if pages > 1 {
            let (choice, label) = if self.page + 1 < pages {
                (Choice::Page(self.page + 1), "Older versions")
            } else {
                (Choice::Page(0), "Newest versions")
            };
            self.row(Box2(213, 341, 242, 32), choice, if self.page + 1 < pages { "\u{e70d}" } else { "\u{e70e}" }, label, "", false);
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
        let zoom = format!("{}%", app.shown_zoom());
        if app.pdf().is_some() {
            for (n, (id, icon, label, detail, on)) in [
                (PLUS, "\u{e8a3}", "Zoom in", "", false),
                (MINUS, "\u{e71f}", "Zoom out", "", false),
                (RESET, "\u{e9a6}", "Fit width", zoom.as_str(), false),
                (SHOW_SIDEBAR, "\u{e90c}", "Sidebar", "", app.show_pages.get()),
                (STATUS, "\u{e9e9}", "Status bar", "", app.status.get()),
                (SHOW_SCROLL, "\u{e8cb}", "Scroll bar", "", app.scrollbar.get()),
                (FOLD, "\u{e8a0}", "Ribbon", "", !app.folded.get()),
                (DARK, "\u{e708}", "Dark mode", "", app.dark.get()),
            ].into_iter().enumerate() {
                self.row(Box2(6, 7 + n as i32 * 36 + if n > 2 { 4 } else { 0 }, 194, 35), Choice::Command(id), icon, label, detail, on);
            }
            self.lines.push(Box2(15, 116, 175, 1));
            return;
        }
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
        // The pen colors for drawing are the highlighter's.
        let pen = self.id == DRAW;
        let mark = self.id == MARK || pen;
        let pdf = self.app.pdf().map(|p| p.view.borrow().colors());
        let current = if let Some((text, marker, ink)) = pdf {
            Some(if pen { ink } else if mark { marker } else { text })
        } else if pen {
            Some(self.app.pen.get())
        } else if mark {
            self.app.marker.get()
        } else {
            self.app.ink.get()
        };
        let Box2(_, _, w, h) = self.bounds;
        if pen {
            self.headings.push((Box2(13, 3, 178, 29), "Pen color"));
        } else if mark {
            self.headings
                .push((Box2(13, 3, 178, 29), "Text highlight color"));
            if pdf.is_none() {
                self.row(
                    Box2(6, 145, w - 12, 32),
                    Choice::Command(CLEAR_MARK),
                    "\u{e711}",
                    "No color",
                    "",
                    current.is_none(),
                );
            }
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
        if let Some(pens) = self.app.pdf_pens().filter(|_| pen) {
            self.lines.push(Box2(12, 147, w - 24, 1));
            for (i, (id, name, width, on)) in pens.into_iter().enumerate() {
                self.row(Box2(6, 151 + i as i32 * 32, w - 12, 32), Choice::Command(id), "", name, &format!("{width} pt"), on);
            }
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
        self.items.iter().position(|v| v.rect.inside(x, y) && v.choosable())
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
                if dx <= 0 || !item.choosable() {
                    return None;
                }
                if matches!(key, VK_UP | VK_DOWN)
                    && matches!(item.choice, Choice::Expand(NEW | AS | PRINT | SYNC))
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
        if self.id == FILE && self.pane == 0 {
            let versions = crate::prefs::get().versions;
            let empty = if versions {
                self.empty
            } else {
                self.app.recent.borrow().paths.is_empty().then_some("No recent documents")
            };
            if let Some(text) = empty {
                // Wrap at about 30 characters a line (the pane is 228 px wide).
                let mut lines = vec![String::new()];
                for word in text.split(' ') {
                    let line = lines.last_mut().unwrap();
                    if !line.is_empty() && line.chars().count() + word.chars().count() >= 30 {
                        lines.push(word.to_owned());
                    } else {
                        if !line.is_empty() {
                            line.push(' ');
                        }
                        line.push_str(word);
                    }
                }
                for (n, line) in lines.iter().enumerate() {
                    c.text(Box2(222, 50 + n as i32 * 22, 228, 22), line, 14, dim, 400, "Segoe UI", DT_LEFT);
                }
            }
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
            if let Choice::Expand(NEW | AS | PRINT | SYNC) = item.choice {
                c.fill(Box2(x, y + 4, 1, h - 8), line);
                c.glyph(item.rect, "\u{e76c}", 11, accent);
                continue;
            }
            if self.id == VIEW && matches!(item.choice, Choice::Expand(_)) {
                c.glyph(Box2(x + w - 30, y, 25, h), "\u{e76c}", 11, accent);
            }
            if let Choice::Versions(_) = item.choice {
                // The selected half of the Recent | Versions toggle.
                if item.checked {
                    c.round(item.rect, hover, 4);
                    c.fill(Box2(x + 30, y + h - 3, w - 60, 2), accent);
                }
                c.text(item.rect, &item.title, 14, if item.checked { accent } else { ink }, if item.checked { 600 } else { 400 }, "Segoe UI", DT_CENTER);
                continue;
            }
            if let Choice::Recent(_) | Choice::Version(_) = item.choice {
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
                if item.off { dim } else { accent },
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
                if item.off { dim } else { ink },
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
    let restore = app.page_window();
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
    // Drawing has started with the pen's menu open, so typing in any way
    // (keys, an input method, the touch keyboard) and any press on the page
    // close it. Only the arrow keys make Space and Enter pick a color.
    let pen = menu.id == DRAW;
    let mut picking = !pen;
    if pen {
        ImmAssociateContext(hwnd, null_mut());
    }
    SetFocus(hwnd);
    if menu.id == FILE {
        // For the state of Sync, which can take a moment.
        SetTimer(hwnd, 1, 100, None);
    }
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
        if pen && msg.hwnd != hwnd && matches!(msg.message, WM_POINTERDOWN | WM_NCPOINTERDOWN | WM_TOUCH) {
            // A pen or finger: the page gets the press.
            DispatchMessageW(&msg);
            break;
        }
        if pen && msg.message == WM_CHAR && msg.wParam >= 32 {
            PostMessageW(app.page_window(), msg.message, msg.wParam, msg.lParam);
            break;
        }
        if msg.message == WM_TIMER && msg.hwnd == hwnd {
            if menu.pane == 0 && crate::sync::status() != menu.sync {
                result = Some(Choice::Refresh);
                break;
            }
            continue;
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
                PostMessageW(app.page_window(), msg.message, msg.wParam, msg.lParam);
                break;
            }
            // The pen is already out: typing puts both away.
            let text = matches!(key, VK_BACK | VK_DELETE | 48..=90 | 96..=111 | 186..=226);
            if pen && (text || !picking && matches!(key, VK_SPACE | VK_RETURN)) {
                PostMessageW(app.page_window(), msg.message, msg.wParam, msg.lParam);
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
                                Choice::Command(NEW | AS | PRINT) | Choice::Expand(NEW | AS | PRINT | SYNC)
                            ) || menu.items[i].choice == Choice::Command(SYNC) && menu.items[i].checked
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
                    picking = true;
                    menu.hot.set(menu.navigate(key));
                    InvalidateRect(hwnd, null(), 0);
                }
                49..=55 if menu.id == FILE && menu.pane == 0 => {
                    let n = (key - 49) as usize;
                    if crate::prefs::get().versions {
                        let i = menu.page * VERSION_ROWS + n;
                        if i < menu.history.as_ref().map_or(menu.versions.len(), |h| h.versions.len()) {
                            result = Some(Choice::Version(i));
                            break;
                        }
                    } else if n < app.recent.borrow().paths.len() {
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
            SetFocus(if IsWindow(restore) != 0 { restore } else { app.page_window() });
        }
        InvalidateRect(app.edit.get().0, null(), 0);
    }
    result
}
impl App {
    pub(crate) unsafe fn set_color(&self, mark: bool, value: Option<u32>) {
        if self.pdf_color(if mark { MARK } else { COLOR }, value.unwrap_or(0)) {
            return;
        }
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
        if id == FILE {
            crate::sync::refresh();
        }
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
                // The toggle and the pages change the pane in place.
                Some(Choice::Versions(on)) if IsWindow(self.hwnd) != 0 => {
                    crate::prefs::update(|p| p.versions = on);
                    menu.page = 0;
                    menu.set_pane(0);
                    menu.hot.set(menu.items.iter().position(|i| i.choice == Choice::Versions(on)));
                }
                Some(Choice::Page(page)) if IsWindow(self.hwnd) != 0 => {
                    menu.page = page;
                    menu.set_pane(0);
                    menu.hot.set(menu.items.iter().position(|i| matches!(i.choice, Choice::Page(_))));
                }
                Some(Choice::Refresh) if IsWindow(self.hwnd) != 0 => {
                    let hot = menu.hot.get();
                    menu.set_pane(0);
                    menu.hot.set(hot.filter(|i| *i < menu.items.len()));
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
            Some(Choice::Version(i)) if menu.history.is_some() => {
                if let Some((h, v)) = menu.history.as_ref().and_then(|h| Some((h, h.versions.get(i)?))) {
                    self.show_page_version(h, v);
                }
            }
            Some(Choice::Version(i)) => {
                let path = self.path.borrow().clone();
                if let (Some(doc), Some(v)) = (path, menu.versions.get(i).cloned()) {
                    self.request(Action::OpenVersion(doc, v));
                }
            }
            Some(Choice::Versions(_) | Choice::Page(_) | Choice::Refresh) => {}
            Some(Choice::Color(value)) if id == DRAW => {
                if !self.pdf_color(DRAW, value) {
                    self.draw_with(value);
                }
            }
            Some(Choice::Color(value)) => self.set_color(id == MARK, Some(value)),
            Some(Choice::Custom) if id == DRAW => {
                let now = self.pdf().map_or(self.pen.get(), |p| p.view.borrow().colors().2);
                if let Some(value) = self.edit.get().choose_color(self.hwnd, now) {
                    if !self.pdf_color(DRAW, value) {
                        self.draw_with(value);
                    }
                }
            }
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
