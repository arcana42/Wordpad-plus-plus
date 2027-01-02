//! A PDF in the main window: its pages where the text of a document is, and its
//! pages by number in the side bar that a notebook has its own in. Its tools are
//! in the ribbon.
use super::*;
use crate::pdf::view::{keyed, Cmd, Do, Entry, Slot, View, Tool, DRAFT, KEEPS_OLD, PAGE, PENS, RIBBON};
use std::{rc::Rc, sync::atomic::{AtomicBool, Ordering}};
use windows_sys::Win32::{
    Storage::Xps::*,
    System::{DataExchange::*, Memory::*},
    UI::Shell::ShellExecuteW,
};

/// Posted by the threads that draw and search.
const NEWS: u32 = WM_APP + 1;
const TYPED: u16 = 301;
/// The widths of the pen, by their number, and the commands for a page.
pub const PEN_FIRST: u16 = 8100;
const PAGE_MENU: u16 = 8150;
const PAGE_ROW: i32 = 32;
/// The heading above the pages stays there.
const PAGES_TOP: i32 = 33;
/// The tools of the ribbon that are others for a PDF, with their names there
/// and, where it is another one, their icon.
const SLOTS: [(u16, &str, &str); 26] = [
    (CUT, "cut", "\u{e75c}"),
    (COPY, "copy", ""),
    (FONT, "font", ""),
    (SIZE, "size", ""),
    (BOLD, "bold", ""),
    (ITALIC, "italic", ""),
    (UNDER, "underline", ""),
    (STRIKE, "strike", ""),
    (COLOR, "color", ""),
    (MARK, "mark", ""),
    (OUTDENT, "outdent", "\u{e80d}"),
    (INDENT, "indent", "\u{e80c}"),
    (LIST, "list", "\u{e74a}"),
    (SPACING, "spacing", "\u{e74b}"),
    (ALIGN_MENU, "align", "\u{e74d}"),
    (UNDO, "undo", ""),
    (REDO, "redo", ""),
    (PICTURE, "picture", "\u{e8d2}"),
    (DRAW, "draw", ""),
    (TABLE, "table", "\u{e8ac}"),
    (DATE, "date", "\u{e9a6}"),
    (LINK, "link", "\u{e7c3}"),
    (OBJECTS, "object", "\u{e71e}"),
    (FIND, "find", ""),
    (REPLACE_OPEN, "replace", "\u{e70d}"),
    (ALL, "all", ""),
];
/// Where the tools of the ribbon are for a PDF.
pub(super) fn tools(out: &mut Vec<(u16, Box2)>, w: i32) {
    crate::shared::pdf_ribbon_boxes(w, |name, x, y, width, h| {
        out.extend(SLOTS.iter().find(|s| s.1 == name).map(|s| (s.0, Box2(x, y, width - 1, h))));
    });
}
/// What a tool of the ribbon is for a PDF, with its icon if that is another.
pub(super) fn slot(id: u16) -> Option<(&'static Slot, &'static str)> {
    let (_, name, icon) = SLOTS.iter().find(|s| s.0 == id)?;
    Some((RIBBON.iter().find(|s| s.0 == *name)?, icon))
}
pub struct Pane {
    /// It lives as long as the window, and so longer than this.
    app: *const App,
    hwnd: HWND,
    pub pages: HWND,
    pub view: RefCell<View>,
    typing: Cell<HWND>,
    letters: Cell<HFONT>,
    waiting: Arc<AtomicBool>,
    /// Inside of `refresh`, which windows answer to.
    placing: Cell<bool>,
    dpi: i32,
    /// What was chosen for the last print.
    printer: (Cell<HGLOBAL>, Cell<HGLOBAL>),
    /// The page that the side bar shows as this one.
    at: Cell<usize>,
    /// The colors of the ribbon for the document before.
    before: (Option<u32>, Option<u32>),
}
impl Drop for Pane {
    fn drop(&mut self) {
        unsafe {
            GlobalFree(self.printer.0.take());
            GlobalFree(self.printer.1.take());
            DeleteObject(self.letters.get());
        }
    }
}
/// Sends pages to a printer, or to a file if there is one.
pub(crate) unsafe fn print_pages(dc: HDC, name: &str, range: std::ops::Range<usize>, file: *const u16, mut page: impl FnMut(usize, (f32, f32), f32) -> files::Result<(tiny_skia::Pixmap, [f32; 4])>) -> files::Result<()> {
    let title = wide(name);
    let info = DOCINFOW { cbSize: size_of::<DOCINFOW>() as _, lpszDocName: title.as_ptr(), lpszOutput: file, ..zeroed() };
    let cap = |i| GetDeviceCaps(dc, i as i32);
    let (dx, dy) = (cap(LOGPIXELSX).max(1) as f32, cap(LOGPIXELSY).max(1) as f32);
    let room = (cap(HORZRES) as f32 * 72. / dx, cap(VERTRES) as f32 * 72. / dy);
    if StartDocW(dc, &info) <= 0 {
        return Err("The printer doesn't answer, or printing was canceled.".into());
    }
    let all = || {
        for i in range {
            let (map, area) = page(i, room, dx.min(300.))?;
            let (w, h) = (map.width() as i32, map.height() as i32);
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as _, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 24, ..zeroed() };
            // Three bytes for a dot, as not every printer takes four.
            let line = (w as usize * 3).next_multiple_of(4);
            let mut data = vec![0u8; line * h as usize];
            for (to, from) in data.chunks_exact_mut(line).zip(map.data().chunks_exact(w as usize * 4)) {
                to.chunks_exact_mut(3).zip(from.chunks_exact(4)).for_each(|(t, f)| t.copy_from_slice(&f[..3]));
            }
            drop(map);
            let [x, y, right, bottom] = [area[0] * dx / 72., area[1] * dy / 72., area[2] * dx / 72., area[3] * dy / 72.].map(|v| v.round() as i32);
            let stop = "The printer stopped, or printing was canceled.";
            if StartPage(dc) <= 0 {
                return Err(stop.into());
            }
            SetStretchBltMode(dc, HALFTONE);
            let lines = StretchDIBits(dc, x, y, right - x, bottom - y, 0, 0, w, h, data.as_ptr().cast(), &info, DIB_RGB_COLORS, SRCCOPY);
            if lines == 0 || lines == -1 || EndPage(dc) <= 0 {
                return Err(stop.into());
            }
        }
        Ok(())
    };
    let done: files::Result<()> = all();
    if done.is_ok() && EndDoc(dc) > 0 {
        return Ok(());
    }
    AbortDoc(dc);
    done.and(Err("The printer stopped.".into()))
}

/// Opens a PDF in place of the document of `app`, once its password is known.
pub unsafe fn open(app: &App, path: &std::path::Path) {
    let inst = GetModuleHandleW(null());
    let class = w!("WordpadPlusPlusPdfPages");
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(pages_proc), hInstance: inst, lpszClassName: class, hCursor: LoadCursorW(null_mut(), IDC_ARROW), style: CS_DBLCLKS, ..zeroed() });
    let pages = CreateWindowExW(0, class, null(), WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN | WS_HSCROLL, 0, 0, 10, 10, app.hwnd, null_mut(), inst, null());
    if pages.is_null() {
        app.message("Could not create a window.", MB_ICONERROR);
        return;
    }
    let waiting = Arc::new(AtomicBool::new(false));
    let notify = {
        let (waiting, to) = (waiting.clone(), pages as isize);
        Arc::new(move || {
            // Many pages can be ready before they are looked at once.
            if !waiting.swap(true, Ordering::AcqRel) {
                PostMessageW(to as HWND, NEWS, 0, 0);
            }
        })
    };
    let mut password = None;
    let view = loop {
        match View::open(path, password.as_ref(), notify.clone()) {
            Ok(view) => break view,
            Err(e) if e == crypt::LOCKED || e == crypt::WRONG => {
                password = app.unlock_password(path, &e);
                if password.is_none() {
                    DestroyWindow(pages);
                    return;
                }
            }
            Err(e) => {
                app.message(&e, MB_ICONERROR);
                DestroyWindow(pages);
                return;
            }
        }
    };
    app.show_pdf(path, Rc::new(Pane {
        app,
        hwnd: app.hwnd,
        pages,
        view: RefCell::new(view),
        typing: Cell::new(null_mut()),
        letters: Cell::new(null_mut()),
        waiting,
        placing: Cell::new(false),
        dpi: app.dpi,
        printer: Default::default(),
        at: Cell::new(0),
        before: (app.ink.get(), app.marker.get()),
    }));
}
/// The PDF that a window shows. It stays while something is done with it.
unsafe fn state(h: HWND) -> Option<Rc<Pane>> {
    let app = (GetWindowLongPtrW(h, GWLP_USERDATA) as *const App).as_ref()?;
    app.pdf().filter(|p| p.pages == h)
}
fn point(l: isize) -> (f32, f32) {
    (l as i16 as f32, (l >> 16) as i16 as f32)
}
unsafe extern "system" fn pages_proc(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    let Some(app) = state(h) else { return DefWindowProcW(h, msg, w, l) };
    // The window's scroll bar comes over the pages when the pointer is there.
    let on_track = |x: i32, y: i32| {
        let mut p = POINT { x, y };
        MapWindowPoints(h, app.hwnd, &mut p, 1);
        app.app().on_track(p).then_some(p)
    };
    let here = || on_track(l as i16 as i32, (l >> 16) as i16 as i32);
    match msg {
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP | WM_POINTERCAPTURECHANGED => {
            if !app.app().track_pointer(msg, w, l) {
                return DefWindowProcW(h, msg, w, l);
            }
        }
        WM_MOUSELEAVE => {
            if app.app().track_hover.replace(false) {
                app.app().redraw_track();
            }
        }
        NEWS => {
            app.waiting.store(false, Ordering::Release);
            app.refresh();
        }
        WM_TIMER => {
            let news = app.view.borrow_mut().keep(false);
            if news {
                app.refresh();
            }
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = zeroed();
            let dc = BeginPaint(h, &mut ps);
            let map = app.view.borrow_mut().paint();
            let (wide, high) = (map.width() as i32, map.height() as i32);
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as _, biWidth: wide, biHeight: -high, biPlanes: 1, biBitCount: 32, ..zeroed() };
            let mem = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, wide, high);
            let before = SelectObject(mem, bitmap);
            SetDIBitsToDevice(mem, 0, 0, wide as _, high as _, 0, 0, 0, high as _, map.data().as_ptr().cast(), &info, DIB_RGB_COLORS);
            if app.app().track_visible() && !app.app().scrollbar.get() {
                let mut at = POINT { x: 0, y: 0 };
                MapWindowPoints(h, app.hwnd, &mut at, 1);
                SetViewportOrgEx(mem, -at.x, -at.y, null_mut());
                app.app().draw_track(mem);
                SetViewportOrgEx(mem, 0, 0, null_mut());
            }
            BitBlt(dc, 0, 0, wide, high, mem, 0, 0, SRCCOPY);
            SelectObject(mem, before);
            DeleteObject(bitmap);
            DeleteDC(mem);
            EndPaint(h, &ps);
        }
        WM_SIZE => {
            if !app.placing.get() {
                app.end(true);
                app.refresh();
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            app.end(true);
            SetFocus(h);
            if let Some(p) = here() {
                // The window goes on with it.
                app.app().begin_scroll(p);
                return 0;
            }
            SetCapture(h);
            app.view.borrow_mut().press(point(l), msg == WM_LBUTTONDBLCLK);
            app.refresh();
        }
        WM_MOUSEMOVE => {
            let hot = GetCapture() != h && here().is_some();
            if app.app().track_hover.replace(hot) != hot {
                app.app().redraw_track();
            }
            TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as _, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 });
            let moved = app.view.borrow_mut().moved(point(l));
            if moved {
                InvalidateRect(h, null(), 0);
            }
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            app.view.borrow_mut().release();
            app.refresh();
        }
        WM_SETCURSOR if l as u16 == HTCLIENT as u16 && w as HWND == h => {
            let mut p = zeroed();
            GetCursorPos(&mut p);
            ScreenToClient(h, &mut p);
            if on_track(p.x, p.y).is_some() {
                SetCursor(LoadCursorW(null_mut(), IDC_ARROW));
                return 1;
            }
            let (link, text, tool) = {
                let mut v = app.view.borrow_mut();
                let (link, text) = v.over((p.x as f32, p.y as f32));
                (link, text, v.tool)
            };
            let kind = if link { IDC_HAND } else if tool == Tool::Draw { IDC_CROSS } else if text { IDC_IBEAM } else { IDC_ARROW };
            SetCursor(LoadCursorW(null_mut(), kind));
            return 1;
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            app.end(true);
            let turn = (w >> 16) as i16 as f32 / 120.;
            let step = turn * 96. * app.dpi as f32 / 96.;
            if w & 8 /* MK_CONTROL */ != 0 {
                let mut p = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
                ScreenToClient(h, &mut p);
                app.view.borrow_mut().zoom_by(1.1f32.powf(turn), Some((p.x as f32, p.y as f32)));
            } else if msg == WM_MOUSEHWHEEL {
                app.view.borrow_mut().scroll_by((step, 0.));
            } else if w & 4 /* MK_SHIFT */ != 0 {
                app.view.borrow_mut().scroll_by((-step, 0.));
            } else {
                app.view.borrow_mut().scroll_by((0., -step));
            }
            app.refresh();
        }
        WM_HSCROLL => {
            app.end(true);
            let mut info = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as _, fMask: SIF_ALL, ..zeroed() };
            GetScrollInfo(h, SB_HORZ, &mut info);
            let page = info.nPage as i32;
            let to = match w as u16 as i32 {
                SB_LINEUP => info.nPos - 48,
                SB_LINEDOWN => info.nPos + 48,
                SB_PAGEUP => info.nPos - page * 9 / 10,
                SB_PAGEDOWN => info.nPos + page * 9 / 10,
                SB_TOP => 0,
                SB_BOTTOM => info.nMax,
                SB_THUMBTRACK | SB_THUMBPOSITION => info.nTrackPos,
                _ => return 0,
            } as f32;
            {
                let mut v = app.view.borrow_mut();
                let y = v.scrolled().1;
                v.scroll_to((to, y));
            }
            app.refresh();
        }
        // An item was picked from a list.
        WM_COMMAND if w as u16 == TYPED && (w >> 16) as u32 == CBN_SELENDOK => {
            PostMessageW(h, WM_COMMAND, TYPED as usize | (CBN_CLOSEUP as usize) << 20, 0);
        }
        WM_COMMAND if w == TYPED as usize | (CBN_CLOSEUP as usize) << 20 => {
            app.end(true);
            app.refresh();
        }
        _ => return DefWindowProcW(h, msg, w, l),
    }
    0
}

impl Pane {
    fn app(&self) -> &App {
        // SAFETY: see the field.
        unsafe { &*self.app }
    }
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }
    /// Puts the pages where there is room for them.
    pub unsafe fn place(&self, r: RECT) {
        MoveWindow(self.pages, r.left, r.top, r.right - r.left, r.bottom - r.top, 1);
        SetWindowTheme(self.pages, if self.app().dark.get() { w!("DarkMode_Explorer") } else { w!("Explorer") }, null());
        ShowWindow(self.pages, SW_SHOWNA);
        self.refresh();
    }
    /// How long all pages are, how much of that is seen, and where it is.
    pub fn reach(&self) -> (i32, i32, i32) {
        let v = self.view.borrow();
        (v.extent().1 as i32, v.height() as i32, v.scrolled().1 as i32)
    }
    pub unsafe fn scroll_to(&self, y: i32) {
        self.end(true);
        {
            let mut v = self.view.borrow_mut();
            let x = v.scrolled().0;
            v.scroll_to((x, y as f32));
        }
        self.refresh();
    }
    pub unsafe fn focus(&self) {
        SetFocus(self.pages);
    }
    /// Shows everything as it is now.
    pub unsafe fn refresh(&self) {
        if self.placing.replace(true) {
            return;
        }
        // A scroll bar that comes or goes changes the room for the pages.
        for _ in 0..2 {
            let mut r: RECT = zeroed();
            GetClientRect(self.pages, &mut r);
            let (all, at) = {
                let mut v = self.view.borrow_mut();
                v.update();
                v.resize((r.right as f32, r.bottom as f32), self.dpi as f32 / 96., if self.app().dark.get() { 0x141414 } else { 0x8d97a6 });
                (v.extent(), v.scrolled())
            };
            let info = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as _, fMask: SIF_RANGE | SIF_PAGE | SIF_POS, nMin: 0, nMax: all.0 as i32 - 1, nPage: r.right as _, nPos: at.0 as _, nTrackPos: 0 };
            SetScrollInfo(self.pages, SB_HORZ, &info, 1);
        }
        let todo = {
            let mut v = self.view.borrow_mut();
            let (color, highlighter, _) = v.colors();
            let at = v.current();
            if self.at.replace(at) != at {
                self.app().show_pdf_page(at, v.count());
            }
            self.app().ink.set(Some(color));
            self.app().marker.set(Some(highlighter));
            std::mem::take(&mut v.todo)
        };
        InvalidateRect(self.pages, null(), 0);
        if self.app().scrollbar.get() {
            self.app().redraw();
        }
        self.placing.set(false);
        self.app().update();
        if !todo.is_empty() {
            // What it is about can be seen behind it.
            UpdateWindow(self.hwnd);
            UpdateWindow(self.pages);
        }
        for t in todo {
            match t {
                Do::Say(text) => drop(self.message(&text, MB_OK)),
                Do::Enter(entry) => self.enter(entry),
                Do::Link(url) => self.link(&url),
                Do::Ask(text, yes) => {
                    if self.message(&format!("{yes} this form?\n\n{text}"), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) == IDYES {
                        self.view.borrow_mut().agreed();
                        self.refresh();
                    }
                }
                Do::Draft => {
                    let path = self.view.borrow().path.clone();
                    let mut why = DRAFT.to_owned();
                    loop {
                        let password = self.app().unlock_password(&path, &why);
                        let done = self.view.borrow_mut().open_draft(password.as_ref());
                        let Err(e) = done else { break };
                        why = e;
                    }
                    self.refresh();
                }
            }
        }
    }
    unsafe fn message(&self, text: &str, flags: u32) -> i32 {
        ReleaseCapture();
        self.app().message(text, flags)
    }
    unsafe fn told(&self, done: files::Result<()>) {
        if let Err(e) = done {
            self.message(&e, MB_ICONERROR);
        }
    }
    unsafe fn link(&self, url: &str) {
        if !links::valid(url) || self.message(&format!("Open this web address in your browser?\n\n{url}"), MB_YESNO | MB_DEFBUTTON2) != IDYES {
            return;
        }
        if ShellExecuteW(self.hwnd, w!("open"), wide(url).as_ptr(), null(), null(), SW_SHOWNORMAL) as isize <= 32 {
            self.message("Windows could not open this web address.", MB_ICONWARNING);
        }
    }
    pub fn is_typing(&self) -> bool {
        !self.typing.get().is_null()
    }
    /// What a key does. None for one that the window may know.
    pub unsafe fn key(&self, key: u16) -> Option<bool> {
        let held = |k: u16| GetKeyState(k as _) < 0;
        let typing = self.is_typing();
        if key == VK_ESCAPE {
            if typing {
                self.end(false);
            } else {
                self.view.borrow_mut().escape();
            }
            self.focus();
            self.refresh();
            return Some(true);
        }
        if held(VK_CONTROL) {
            let name = match key {
                VK_OEM_PLUS | VK_ADD => "+".into(),
                VK_OEM_MINUS | VK_SUBTRACT => "-".into(),
                0x30..=0x39 | 0x41..=0x5a if held(VK_SHIFT) => format!("Shift+{}", key as u8 as char),
                0x30..=0x39 | 0x41..=0x5a => (key as u8 as char).to_string(),
                _ => return None,
            };
            let cmd = keyed(&name);
            if typing {
                // Not every version of Windows has this for them.
                if cmd == Some(Cmd::SelectAll) {
                    SendMessageW(self.typing.get(), EM_SETSEL, 0, -1);
                    return Some(true);
                }
                // What is typed in has these itself.
                if matches!(cmd, Some(Cmd::Copy | Cmd::Undo | Cmd::Redo)) || matches!(key, 0x56 | 0x58) {
                    return Some(false);
                }
            }
            // The ribbon's keys for what these tools do in a document.
            if cmd.is_none() && matches!(key, 0x44 | 0x4b) {
                return Some(true);
            }
            // The window opens the box for it.
            return cmd.filter(|c| *c != Cmd::Find).map(|c| {
                self.run(c);
                true
            });
        }
        if key == VK_F3 && !window_text(self.app().search).is_empty() {
            self.run(if held(VK_SHIFT) { Cmd::FindBack } else { Cmd::FindNext });
            return Some(true);
        }
        if key == VK_RETURN && typing && GetWindowLongW(self.typing.get(), GWL_STYLE) & ES_MULTILINE == 0 {
            self.end(true);
            self.focus();
            self.refresh();
            return Some(true);
        }
        if typing {
            return if key == VK_F3 { None } else { Some(false) };
        }
        let mut r: RECT = zeroed();
        GetClientRect(self.pages, &mut r);
        let (step, page) = (self.px(48) as f32, r.bottom as f32 * 0.9);
        {
            let mut v = self.view.borrow_mut();
            match key {
                VK_DELETE | VK_BACK => v.command(Cmd::Delete),
                VK_UP => v.scroll_by((0., -step)),
                VK_DOWN => v.scroll_by((0., step)),
                VK_LEFT => v.scroll_by((-step, 0.)),
                VK_RIGHT => v.scroll_by((step, 0.)),
                VK_PRIOR => v.scroll_by((0., -page)),
                VK_NEXT | VK_SPACE => v.scroll_by((0., page)),
                VK_HOME => v.scroll_to((0., 0.)),
                VK_END => v.scroll_to((0., f32::MAX)),
                _ => return None,
            }
        }
        self.refresh();
        Some(true)
    }
    /// To the page after or before this one.
    unsafe fn step(&self, on: bool) {
        self.end(true);
        {
            let mut v = self.view.borrow_mut();
            let i = v.current();
            v.go_page(if on { i + 1 } else { i.saturating_sub(1) });
        }
        self.refresh();
    }
    /// Does a command for a page of the side bar, or goes there.
    unsafe fn run_at(&self, cmd: Option<Cmd>, i: usize) {
        self.end(true);
        match cmd {
            Some(cmd) => self.view.borrow_mut().command_at(cmd, i),
            None => self.view.borrow_mut().go_page(i),
        }
        self.refresh();
    }
    pub unsafe fn run(&self, cmd: Cmd) {
        self.end(true);
        match cmd {
            Cmd::Save => drop(self.save(None)),
            Cmd::SaveAs => {
                if let Some(path) = self.choose() {
                    self.save(Some(&path));
                }
            }
            Cmd::Copy => {
                let text = self.view.borrow_mut().copied();
                if let Some(text) = text {
                    self.copy(&text);
                }
            }
            Cmd::Find => return self.app().command(FIND),
            Cmd::FindNext | Cmd::FindBack => {
                let text = window_text(self.app().search);
                if text.is_empty() {
                    return self.app().command(FIND);
                }
                self.view.borrow_mut().find(&text, cmd == Cmd::FindBack);
            }
            Cmd::Print => {
                let done = self.print();
                self.told(done);
            }
            _ => self.view.borrow_mut().command(cmd),
        }
        self.refresh();
    }
    unsafe fn copy(&self, text: &str) {
        let data = wide(text);
        if OpenClipboard(self.hwnd) == 0 {
            return;
        }
        EmptyClipboard();
        let mem = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
        if !mem.is_null() {
            let to = GlobalLock(mem) as *mut u16;
            if !to.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
                GlobalUnlock(mem);
            }
            if to.is_null() || SetClipboardData(13 /* CF_UNICODETEXT */, mem as _).is_null() {
                GlobalFree(mem);
            }
        }
        CloseClipboard();
    }

    unsafe fn print(&self) -> files::Result<()> {
        let pages = self.view.borrow().printable()?;
        let mut dialog: PRINTDLGW = zeroed();
        dialog.lStructSize = size_of::<PRINTDLGW>() as _;
        dialog.hwndOwner = self.hwnd;
        dialog.Flags = PD_RETURNDC | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE;
        dialog.nCopies = 1;
        let last = pages.min(u16::MAX as usize) as u16;
        (dialog.nMinPage, dialog.nMaxPage, dialog.nFromPage, dialog.nToPage) = (1, last, 1, last);
        dialog.hDevMode = self.printer.0.take();
        dialog.hDevNames = self.printer.1.take();
        let ok = PrintDlgW(&mut dialog);
        self.printer.0.set(dialog.hDevMode);
        self.printer.1.set(dialog.hDevNames);
        if ok == 0 {
            return if CommDlgExtendedError() == 0 { Ok(()) } else { Err("Printing is unavailable. Check your printer settings.".into()) };
        }
        let range = if dialog.Flags & PD_PAGENUMS != 0 { (dialog.nFromPage.max(1) as usize - 1)..(dialog.nToPage as usize).min(pages) } else { 0..pages };
        let name = self.view.borrow().path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        SetCursor(LoadCursorW(null_mut(), IDC_WAIT));
        let done = print_pages(dialog.hDC, &name, range, null(), |i, room, dpi| self.view.borrow_mut().printed(i, room, dpi));
        DeleteDC(dialog.hDC);
        SetCursor(LoadCursorW(null_mut(), IDC_ARROW));
        done.map_err(|e| format!("The PDF was not printed.\n\n{e}"))
    }

    // ----- Files ------------------------------------------------------------------

    unsafe fn save(&self, to: Option<&std::path::Path>) -> bool {
        let signed = self.view.borrow().signed(to.is_some());
        let (ask, why) = self.view.borrow().sign_question(to.is_some());
        if signed && self.message(&format!("{ask}\n\n{why}"), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
            return false;
        }
        let mut done = self.view.borrow_mut().save(to);
        if done.as_ref().is_err_and(|e| e == KEEPS_OLD) {
            // Nothing is written before the user knows that.
            if self.message(&format!("Save with what was deleted?\n\n{KEEPS_OLD}"), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
                return false;
            }
            self.view.borrow_mut().allow_old();
            done = self.view.borrow_mut().save(to);
        }
        let ok = done.is_ok();
        self.told(done);
        self.refresh();
        if let (Some(path), true) = (to, ok) {
            self.app().recent.borrow_mut().remember(path);
        }
        ok
    }
    /// Whether this PDF can be closed: its changes are saved, or not wanted.
    pub unsafe fn may_close(&self) -> bool {
        self.end(true);
        let done = self.view.borrow_mut().finish();
        let Err(why) = done else { return true };
        let name = self.view.borrow().name();
        // The question says it already.
        let old = why.as_deref() == Some(KEEPS_OLD);
        self.refresh();
        let why = why.map_or(String::new(), |e| format!("\n\n{e}"));
        match self.message(&format!("Save changes to {name}?{why}"), MB_YESNOCANCEL | MB_ICONWARNING) {
            IDYES => {
                if old {
                    self.view.borrow_mut().allow_old();
                }
                self.save(None)
            }
            IDNO => {
                self.view.borrow_mut().discard();
                true
            }
            _ => false,
        }
    }
    /// Whether nothing is lost if the computer is turned off now.
    pub unsafe fn session_ends(&self) -> bool {
        self.end(true);
        let mut v = self.view.borrow_mut();
        v.keep(true);
        v.safe()
    }
    /// Asks for a name to save as.
    unsafe fn choose(&self) -> Option<PathBuf> {
        let path = self.view.borrow().path.clone();
        let mut buf = [0u16; 32768];
        let name = format!("{}.pdf", path.file_stem().unwrap_or_default().to_string_lossy());
        for (c, v) in buf.iter_mut().take(32767).zip(name.encode_utf16()) {
            *c = v;
        }
        let filter = wide("PDF document (*.pdf)\0*.pdf\0");
        let folder = path.parent().filter(|p| p.is_dir()).map(|p| wide(&p.to_string_lossy()));
        let mut ofn: OPENFILENAMEW = zeroed();
        ofn.lStructSize = size_of::<OPENFILENAMEW>() as _;
        ofn.hwndOwner = self.hwnd;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrInitialDir = folder.as_ref().map_or(null(), |f| f.as_ptr());
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as _;
        ofn.lpstrDefExt = w!("pdf");
        ofn.Flags = OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT;
        let ok = GetSaveFileNameW(&mut ofn);
        let n = buf.iter().position(|v| *v == 0)?;
        (ok != 0).then(|| std::ffi::OsString::from_wide(&buf[..n]).into())
    }

    // ----- Typing ------------------------------------------------------------------

    unsafe fn enter(&self, entry: Entry) {
        ReleaseCapture();
        let [x, y, right, bottom] = entry.area.map(|v| v.round() as i32);
        let list = !entry.options.is_empty();
        let style = WS_CHILD | WS_VISIBLE | WS_VSCROLL * (list || entry.lines) as u32
            | if list { CBS_DROPDOWNLIST } else if entry.lines { ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL } else { ES_AUTOHSCROLL } as u32
            | if list { 0 } else { WS_BORDER };
        let high = if list { self.px(300) } else { (bottom - y).max(self.px(14)) };
        let text = wide(&entry.text.replace('\n', "\r\n"));
        let h = CreateWindowExW(0, if list { w!("COMBOBOX") } else { w!("EDIT") }, if list { null() } else { text.as_ptr() }, style, x, y, (right - x).max(self.px(40)), high, self.pages, TYPED as usize as _, GetModuleHandleW(null()), null());
        let (face, bold, italic) = &entry.face;
        let high = if list { self.px(14) } else { (entry.size.round() as i32).clamp(6, 300) };
        let font = CreateFontW(-high, 0, 0, 0, if *bold { 700 } else { 400 }, *italic as u32, 0, 0, 1, 0, 0, 5, 0, wide(face).as_ptr());
        DeleteObject(self.letters.replace(font));
        SendMessageW(h, WM_SETFONT, font as _, 1);
        if list {
            for option in &entry.options {
                SendMessageW(h, CB_ADDSTRING, 0, wide(option).as_ptr() as _);
            }
            if let Some(i) = entry.at {
                SendMessageW(h, CB_SETCURSEL, i, 0);
            }
        } else {
            SendMessageW(h, EM_SETLIMITTEXT, 0, 0);
            SendMessageW(h, EM_SETSEL, 0x7fff_ffff, 0x7fff_ffff);
        }
        self.typing.set(h);
        SetFocus(h);
        if list {
            SendMessageW(h, CB_SHOWDROPDOWN, 1, 0);
        }
    }
    pub unsafe fn commit(&self) {
        self.end(true);
    }
    /// Takes what was typed, or leaves it.
    unsafe fn end(&self, keep: bool) {
        let h = self.typing.replace(null_mut());
        if h.is_null() {
            return;
        }
        let list = SendMessageW(h, CB_GETCOUNT, 0, 0) > 0 && GetWindowLongW(h, GWL_STYLE) & WS_BORDER as i32 == 0;
        // The answer to a list is a number, if something was chosen.
        let chosen = SendMessageW(h, CB_GETCURSEL, 0, 0);
        let text = (keep && !(list && chosen < 0)).then(|| if list { chosen.to_string() } else { window_text(h) });
        DestroyWindow(h);
        self.view.borrow_mut().entered(text.as_deref());
    }
}

// ----- In the window ------------------------------------------------------------------

impl App {
    pub fn pdf(&self) -> Option<Rc<Pane>> {
        self.pdf.borrow().clone()
    }
    /// What has the keys when nothing else does.
    pub unsafe fn page_window(&self) -> HWND {
        self.pdf().map_or_else(|| self.typing_editor().0, |p| p.pages)
    }
    /// Shows a PDF in place of the document, with its pages in the side bar.
    unsafe fn show_pdf(&self, path: &std::path::Path, pane: Rc<Pane>) {
        // The document before is saved or kept by now.
        self.install(None, Content::Plain(String::new()), None);
        self.recent.borrow_mut().remember(path);
        SetWindowLongPtrW(pane.pages, GWLP_USERDATA, ptr(self));
        ShowWindow(self.edit.get().0, SW_HIDE);
        self.pdf.replace(Some(pane.clone()));
        self.page_scroll.set(0);
        SetTimer(pane.pages, 1, 3000, None);
        self.fit_sidebar();
        self.layout();
        pane.focus();
    }
    pub unsafe fn close_pdf(&self) {
        let Some(p) = self.pdf.take() else { return };
        self.ink.set(p.before.0);
        self.marker.set(p.before.1);
        self.finding.set(false);
        DestroyWindow(p.pages);
    }
    /// What a command of the window is for a PDF.
    fn pdf_cmd(id: u16) -> Option<Cmd> {
        Some(match id {
            SAVE => Cmd::Save,
            AS | PDF => Cmd::SaveAs,
            PRINT => Cmd::Print,
            NEXT => Cmd::FindNext,
            PLUS => Cmd::Larger,
            MINUS => Cmd::Smaller,
            RESET => Cmd::FitWidth,
            AUTO_COLOR => Cmd::Color(0),
            100..=113 => Cmd::Font(FONTS[(id - 100) as usize]),
            200..=216 => Cmd::Size(SIZES[(id - 200) as usize] as u8),
            PEN_FIRST..PAGE_MENU => Cmd::Pen((id - PEN_FIRST) as u8),
            _ => return Some(slot(id)?.0.1),
        })
    }
    /// Does a command for the open PDF. False for one that is the same for
    /// every document.
    pub unsafe fn pdf_command(&self, id: u16) -> bool {
        let Some(p) = self.pdf() else { return false };
        match id {
            FOLD | FILE | VIEW | COLOR | FONT | SIZE | DARK | NEW | NEW_NOTEBOOK | OPEN | EXIT | FIND | HIDE | AUTO_SAVE | SYNC | SYNC_CONNECT | SYNC_FOLDER | STATUS | SHOW_SCROLL | ABOUT | ENCRYPT => return false,
            SHOW_SIDEBAR => self.toggle_sidebar(),
            NEXT_PAGE | PREVIOUS_PAGE => p.step(id == NEXT_PAGE),
            PAGE_FIRST..=PAGE_LAST => p.run_at(None, self.pdf_row(id)),
            // The color that is chosen marks what is selected.
            MARK if p.view.borrow().can(Cmd::Copy) => self.flyout(MARK),
            _ => {
                let Some(cmd) = Self::pdf_cmd(id).filter(|c| p.view.borrow().can(*c)) else { return true };
                p.run(cmd);
                if matches!(id, MARK | DRAW) && p.view.borrow().is_on(cmd) {
                    self.flyout(id);
                }
            }
        }
        if IsWindow(self.hwnd) != 0 && !matches!(id, NEXT | REPLACE_OPEN) && self.pdf().is_some() && !p.is_typing() {
            p.focus();
        }
        true
    }
    /// Whether a button has no use for the open PDF now, and whether it is on.
    pub(super) fn pdf_state(&self, id: u16) -> Option<(bool, bool)> {
        let p = self.pdf()?;
        let v = p.view.borrow();
        Some(match id {
            MINIMIZE | MAXIMIZE | FOLD | FILE | VIEW | COLOR | FONT | SIZE | EXIT | HIDE => (false, false),
            FIND => (false, self.finding.get()),
            _ => Self::pdf_cmd(id).map_or((true, false), |c| (!v.can(c), v.is_on(c))),
        })
    }
    /// The rows of the pages that are seen, and where those are.
    pub(super) fn pdf_boxes(&self, page: Box2) -> Vec<(u16, Box2)> {
        let count = self.pdf().map_or(0, |p| p.view.borrow().count()) as i32;
        let scroll = self.page_scroll.get();
        let first = scroll / PAGE_ROW;
        (first..count)
            .map(|i| (PAGE_FIRST + (i - first) as u16, Box2(8, page.1 + PAGES_TOP + i * PAGE_ROW - scroll, SIDEBAR - 16, PAGE_ROW - 2)))
            .take_while(|(id, b)| *id < PAGE_LAST && b.1 < page.1 + page.3)
            .collect()
    }
    /// The page of a row.
    fn pdf_row(&self, id: u16) -> usize {
        (self.page_scroll.get() / PAGE_ROW) as usize + (id - PAGE_FIRST) as usize
    }
    /// How many pages there are, how far apart their rows are and how far
    /// these can be scrolled.
    pub(super) fn pdf_side(&self, page: Box2) -> (i32, i32) {
        let count = self.pdf().map_or(0, |p| p.view.borrow().count()) as i32;
        (PAGE_ROW, (PAGES_TOP + count * PAGE_ROW + 8 - page.3).max(0))
    }
    /// Scrolls the row of a page into view.
    unsafe fn show_pdf_page(&self, at: usize, count: usize) {
        let (w, h) = self.dimensions();
        let room = self.page(w, h).3 - PAGES_TOP - 8;
        let y = at as i32 * PAGE_ROW;
        let most = (count as i32 * PAGE_ROW - room).max(0);
        self.page_scroll.set(self.page_scroll.get().clamp((y + PAGE_ROW - room).max(0), y).min(most));
    }
    /// The commands for the page of a row, at `point`.
    pub(super) unsafe fn pdf_menu(&self, id: u16, point: POINT) {
        let Some(p) = self.pdf().filter(|_| (PAGE_FIRST..=PAGE_LAST).contains(&id)) else { return };
        let i = self.pdf_row(id);
        p.run_at(None, i);
        let rows: Vec<(u16, &str)> = {
            let v = p.view.borrow();
            PAGE.iter().enumerate().filter(|(_, c)| v.can_at(c.0, i)).map(|(n, c)| (PAGE_MENU + n as u16, c.1)).collect()
        };
        let choice = self.popup_rows(&rows, point);
        if let Some(c) = choice.checked_sub(PAGE_MENU).and_then(|n| PAGE.get(n as usize)) {
            p.run_at(Some(c.0), i);
        }
        p.focus();
    }
    /// The icon for a page command in its menu.
    pub(super) fn pdf_icon(id: u16) -> &'static str {
        let icons = [OUTDENT, INDENT, LIST, SPACING, ALIGN_MENU];
        id.checked_sub(PAGE_MENU).and_then(|n| slot(*icons.get(n as usize)?)).map_or("", |s| s.1)
    }
    pub(super) fn pdf_pens(&self) -> Option<Vec<(u16, &'static str, u8, bool)>> {
        let p = self.pdf()?;
        let v = p.view.borrow();
        Some(PENS.iter().map(|(w, name)| (PEN_FIRST + *w as u16, *name, *w, v.is_on(Cmd::Pen(*w)))).collect())
    }
    /// A color that was chosen for the text, the highlighter or the pen.
    pub(super) unsafe fn pdf_color(&self, id: u16, color: u32) -> bool {
        let Some(p) = self.pdf() else { return false };
        p.run(match id {
            DRAW => Cmd::Ink(color),
            MARK => Cmd::Marker(color),
            _ => Cmd::Color(color),
        });
        p.focus();
        true
    }
    pub(super) unsafe fn draw_pdf_side(&self, c: &Canvas, page: Box2) {
        let Some(p) = self.pdf() else { return };
        let at = p.view.borrow().current();
        let dark = self.dark.get();
        let pick = |a, b| if dark { a } else { b };
        let ink = pick(0xf5f5f5, 0xe9f0fc);
        let hover = pick(crate::shared::DARK_ROW, 0x26334b);
        let corner = pick(3, 5) as i32;
        c.fill(Box2(SIDEBAR - 1, page.1, 1, page.3), pick(0x2a2a2a, 0x26334b));
        c.text(Box2(20, page.1 + 9, SIDEBAR - 30, 18), "Pages", 11, pick(0xa8a8a8, 0x9aabc3), 600, "Segoe UI", DT_LEFT);
        let saved = SaveDC(c.dc);
        let clip = c.rect(Box2(0, page.1 + PAGES_TOP, SIDEBAR, page.3 - PAGES_TOP));
        IntersectClipRect(c.dc, clip.left, clip.top, clip.right, clip.bottom);
        for (id, b) in self.pdf_boxes(page) {
            let i = self.pdf_row(id);
            if i == at && dark {
                // As the page of a notebook that is shown.
                c.round(b, 0x76caff, corner);
                c.round(Box2(b.0 + 3, b.1, b.2 - 3, b.3), hover, corner);
                c.fill(Box2(b.0 + 3, b.1, 5, b.3), hover);
            } else if i == at || self.hover.get() == id {
                c.round(b, hover, corner);
            }
            c.text(Box2(b.0 + 12, b.1, b.2 - 20, b.3), &format!("Page {}", i + 1), 12, ink, 400, "Segoe UI", DT_LEFT);
        }
        RestoreDC(c.dc, saved);
    }
}
