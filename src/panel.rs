//! The paragraph, link, drawing and password windows run modally on the editor's UI thread.
use super::*;
const APPLY: u16 = 1;
const CANCEL: u16 = 2;
/// Time to show what changed.
const TICK: u16 = 3;
const COLORS: [u32; 5] = [0x182337, 0x1654b8, 0xb93238, 0x15735e, 0xffffff];
const WIDTH: i32 = 540;
const HEIGHT: i32 = 300;
/// Where a control goes: left, top, width and height.
struct At(i32, i32, i32, i32);
struct Stroke {
    pen: usize,
    points: Vec<(i32, i32)>,
}
#[derive(Default)]
struct Sketch {
    pen: usize,
    strokes: Vec<Stroke>,
}
impl Sketch {
    unsafe fn paint(&self, dc: HDC, x: i32, y: i32, w: i32, h: i32) {
        let state = SaveDC(dc);
        IntersectClipRect(dc, x, y, x + w, y + h);
        FillRect(
            dc,
            &RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            GetStockObject(WHITE_BRUSH),
        );
        for s in &self.strokes {
            let size = if s.pen == 4 { 18 } else { 3 };
            let pen = CreatePen(PS_SOLID, (size * w / WIDTH).max(1), rgb(COLORS[s.pen]));
            let old = SelectObject(dc, pen);
            for (i, &(a, b)) in s.points.iter().enumerate() {
                let (a, b) = (x + a * w / WIDTH, y + b * h / HEIGHT);
                if i == 0 {
                    MoveToEx(dc, a, b, null_mut());
                    LineTo(dc, a + 1, b);
                } else {
                    LineTo(dc, a, b);
                }
            }
            SelectObject(dc, old);
            DeleteObject(pen);
        }
        RestoreDC(dc, state);
    }
    pub(super) unsafe fn png(&self) -> Result<Vec<u8>> {
        let (width, height) = (WIDTH * 2, HEIGHT * 2);
        raster::png(width, height, |dc| self.paint(dc, 0, 0, width, height))
    }
}

struct Panel {
    dpi: i32,
    drawing: bool,
    dark: bool,
    sketch: RefCell<Sketch>,
    /// This computer's ID for a phone to scan, in the Sync window.
    grid: RefCell<Option<(*const App,String)>>,
    square: RefCell<Option<(Vec<bool>, i32)>>,
}
/// Where the square goes: left, top and size.
const SQUARE: At = At(400, 24, 208, 208);
/// The field for a STUN server in the Sync window. Leaving it is a command.
const STUN: u16 = 103;
unsafe extern "system" fn proc(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Panel;
    if p.is_null() {
        return DefWindowProcW(h, msg, w, l);
    }
    let panel = &*p;
    let px = |v: i32| v * panel.dpi / 96;
    let bg = ui::dialogs::background(panel.dark);
    match msg {
        WM_CLOSE => {
            PostMessageW(h, WM_APP, CANCEL as _, 0);
            0
        }
        WM_COMMAND if (w >> 16) == 0 || w == (EN_KILLFOCUS as usize) << 16 | STUN as usize => {
            PostMessageW(h, WM_APP, w & 65535, 0);
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            ui::dialogs::control_colors(w as _, panel.dark, msg == WM_CTLCOLOREDIT)
        }
        WM_ERASEBKGND => 1,
        WM_TIMER => {
            PostMessageW(h, WM_APP, TICK as _, 0);
            0
        }
        WM_PAINT => {
            let mut ps = zeroed();
            let dc = BeginPaint(h, &mut ps);
            let mut r = zeroed();
            GetClientRect(h, &mut r);
            ui::buffered(dc, r.right, r.bottom, |dc| {
                let brush = CreateSolidBrush(rgb(bg));
                FillRect(dc, &ps.rcPaint, brush);
                DeleteObject(brush);
                if panel.drawing {
                    panel
                        .sketch
                        .borrow()
                        .paint(dc, px(12), px(52), px(WIDTH), px(HEIGHT));
                }
                if let Some((app, symbols)) = &*panel.grid.borrow() {
                    // The modal panel is destroyed before its owner returns.
                    ui::emoji::sync_grid(&**app, dc, symbols, panel.dark);
                }
                if let Some((dots, n)) = &*panel.square.borrow() {
                    paint_square(dc, dots, *n, px(SQUARE.0), px(SQUARE.1), px(SQUARE.2));
                }
            });
            EndPaint(h, &ps);
            0
        }
        WM_LBUTTONDOWN | WM_MOUSEMOVE if panel.drawing => {
            let x = l as i16 as i32 * 96 / panel.dpi - 12;
            let y = (l >> 16) as i16 as i32 * 96 / panel.dpi - 52;
            if msg == WM_LBUTTONDOWN && (0..WIDTH).contains(&x) && (0..HEIGHT).contains(&y) {
                SetCapture(h);
                let mut sketch = panel.sketch.borrow_mut();
                let pen = sketch.pen;
                sketch.strokes.push(Stroke {
                    pen,
                    points: vec![],
                });
            }
            if GetCapture() == h {
                if let Some(s) = panel.sketch.borrow_mut().strokes.last_mut() {
                    s.points.push((x, y));
                }
                InvalidateRect(h, null(), 0);
            }
            0
        }
        WM_LBUTTONUP if GetCapture() == h => {
            ReleaseCapture();
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}
/// Always dark on white, which phones need.
unsafe fn paint_square(dc: HDC, dots: &[bool], n: i32, x: i32, y: i32, size: i32) {
    let fill = |r: RECT, brush| FillRect(dc, &r, GetStockObject(brush));
    fill(RECT { left: x, top: y, right: x + size, bottom: y + size }, WHITE_BRUSH);
    // With an empty border of four dots, as the standard asks.
    let dot = size / (n + 8);
    let edge = (size - dot * n) / 2;
    for (i, _) in dots.iter().enumerate().filter(|d| *d.1) {
        let (left, top) = (x + edge + i as i32 % n * dot, y + edge + i as i32 / n * dot);
        fill(RECT { left, top, right: left + dot, bottom: top + dot }, BLACK_BRUSH);
    }
}
fn twips(s: &str) -> Option<i32> {
    let v = s.trim().parse::<f64>().ok()?;
    (v.is_finite() && v.abs() <= 1500.).then(|| (v * 20.).round() as i32)
}
unsafe fn apply_para(e: Editor, fields: &[HWND]) -> Result<()> {
    let mut values = [0; 5];
    for (i, value) in values.iter_mut().enumerate() {
        *value =
            twips(&window_text(fields[i])).ok_or("Enter point values between −1500 and 1500.")?;
        if i >= 3 && *value < 0 {
            return Err("Paragraph spacing must be positive or zero.".into());
        }
    }
    let mut tabs = vec![];
    for stop in window_text(fields[5]).split_whitespace() {
        tabs.push(
            twips(stop)
                .filter(|v| *v > 0)
                .ok_or("Enter positive tab positions separated by spaces.")?,
        );
    }
    tabs.sort_unstable();
    tabs.dedup();
    if tabs.len() > 32 {
        return Err("You can set up to 32 tabs.".into());
    }
    e.paragraph_settings(values, &tabs);
    Ok(())
}
/// A hidden tool window over the editor. `panel` must outlive it.
/// The window that these belong to.
#[derive(Clone, Copy)]
pub struct Host {
    pub hwnd: HWND,
    pub dpi: i32,
    pub dark: bool,
    pub font: HFONT,
}
impl Host {
    fn of(app: &App) -> Self {
        Self { hwnd: app.hwnd, dpi: app.dpi, dark: app.dark.get(), font: app.small_font }
    }
    fn px(&self, v: i32) -> i32 {
        (v * self.dpi + 48) / 96
    }
}
unsafe fn window(app: Host, title: &str, w: i32, hgt: i32, panel: &Panel) -> Result<HWND> {
    let inst = GetModuleHandleW(null());
    let class = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: inst,
        lpszClassName: w!("WordpadPlusPlusTools"),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..zeroed()
    };
    RegisterClassW(&class);
    let mut r: RECT = zeroed();
    GetWindowRect(app.hwnd, &mut r);
    let mut bounds = RECT { left: 0, top: 0, right: app.px(w), bottom: app.px(hgt) };
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
    AdjustWindowRect(&mut bounds, style, 0);
    let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
    let h = CreateWindowExW(
        WS_EX_DLGMODALFRAME,
        class.lpszClassName,
        wide(title).as_ptr(),
        style,
        (r.left + r.right - width) / 2,
        (r.top + r.bottom - height) / 2,
        width,
        height,
        app.hwnd,
        null_mut(),
        inst,
        null(),
    );
    if h.is_null() {
        return Err("Cannot open this tool.".into());
    }
    SetWindowLongPtrW(h, GWLP_USERDATA, ptr(panel));
    Ok(h)
}
unsafe fn child(app: Host, h: HWND, class: *const u16, text: &str, at: At, number: u16, flags: u32) -> HWND {
    let c = CreateWindowExW(
        0,
        class,
        wide(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | flags,
        app.px(at.0),
        app.px(at.1),
        app.px(at.2),
        app.px(at.3),
        h,
        number as usize as _,
        GetModuleHandleW(null()),
        null(),
    );
    SendMessageW(c, WM_SETFONT, app.font as _, 1);
    c
}
/// Shows the window and passes on its commands until `act` returns false.
/// Enter in a field is APPLY and Escape is CANCEL.
unsafe fn run(app: Host, h: HWND, fields: &[HWND], focus: HWND, mut act: impl FnMut(u16) -> bool) {
    ui::dialogs::style(h, app.dark);
    EnableWindow(app.hwnd, 0);
    ShowWindow(h, SW_SHOW);
    SetFocus(focus);
    loop {
        let mut m = zeroed();
        let code = GetMessageW(&mut m, null_mut(), 0, 0);
        if code <= 0 {
            if code == 0 {
                PostQuitMessage(m.wParam as _)
            }
            break;
        }
        let cmd = if m.message == WM_APP && m.hwnd == h {
            m.wParam as u16
        } else if m.message == WM_KEYDOWN && m.wParam as u16 == VK_ESCAPE {
            CANCEL
        } else if m.message == WM_KEYDOWN && m.wParam as u16 == VK_RETURN && fields.contains(&m.hwnd) {
            APPLY
        } else {
            if IsDialogMessageW(h, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            continue;
        };
        if !act(cmd) {
            break;
        }
        // `act` does that itself for what the time changed.
        if cmd != TICK {
            InvalidateRect(h, null(), 0);
        }
    }
    EnableWindow(app.hwnd, 1);
    DestroyWindow(h);
}
/// Asks for a password: a new one, typed twice, with `new`, or the one of
/// the encrypted document `about`. None when the window is canceled.
pub unsafe fn password(app: &App, new: bool, about: &str) -> Option<crypt::Password> {
    let answer = ask_password(Host::of(app), new, about);
    SetFocus(app.typing_editor().0);
    answer
}
pub unsafe fn ask_password(app: Host, new: bool, about: &str) -> Option<crypt::Password> {
    let panel = Panel { drawing: false, dpi: app.dpi, dark: app.dark, sketch: RefCell::default(), grid: RefCell::default(), square: RefCell::default() };
    let (w, hgt) = if new { (400, 262) } else { (400, 178) };
    let h = window(app, if new { "Encryption" } else { "Password" }, w, hgt, &panel).ok()?;
    let text = |t: &str, y, tall| child(app, h, w!("STATIC"), t, At(16, y, w - 32, tall), 0, 0x80 /* SS_NOPREFIX */);
    let field = |y, id| {
        let f = child(app, h, w!("EDIT"), "", At(16, y, w - 32, 28), id, WS_BORDER | WS_TABSTOP | (ES_AUTOHSCROLL | ES_PASSWORD) as u32);
        SendMessageW(f, EM_SETLIMITTEXT, 255, 0);
        f
    };
    let fields = if new {
        text("Password", 12, 21);
        text("Confirm password", 76, 21);
        text(about, 142, 64);
        vec![field(34, 100), field(98, 101)]
    } else {
        text(about, 12, 60);
        vec![field(80, 100)]
    };
    for (id, label, x) in [(APPLY, if new { "Encrypt" } else { "Open" }, w - 198), (CANCEL, "Cancel", w - 104)] {
        child(app, h, w!("BUTTON"), label, At(x, hgt - 41, 86, 29), id, WS_TABSTOP);
    }
    let mut answer = None;
    run(app, h, &fields, fields[0], |cmd| {
        if cmd != APPLY {
            return cmd != CANCEL;
        }
        let typed = |f: HWND| zeroize::Zeroizing::new(window_text(f));
        let first = typed(fields[0]);
        match if new { crypt::chosen(&first, &typed(fields[1])) } else { crypt::chosen(&first, &first) } {
            Ok(p) => {
                answer = Some(p);
                false
            }
            Err(msg) => {
                ui::dialogs::message_box(h, &msg, "Encryption", MB_OK);
                SetFocus(fields[0]);
                SendMessageW(fields[0], EM_SETSEL, 0, -1);
                true
            }
        }
    });
    answer
}
/// File → Sync: connects computers and phones.
pub unsafe fn sync(app: &App) {
    use crate::sync::{self, Shown};
    const CODE: u16 = 10;
    const MAKE: u16 = 14;
    const EMOJIS: u16 = 15;
    const COPY: u16 = 11;
    const ALLOW: u16 = 12;
    const NETWORK: u16 = 13;
    let panel = Panel { drawing: false, dpi: app.dpi, dark: app.dark.get(), sketch: RefCell::default(), grid: RefCell::default(), square: RefCell::default() };
    let (w, hgt) = (644, 566);
    let Ok(h) = window(Host::of(app), "Sync", w, hgt, &panel) else { return };
    sync::watch(true);
    let text = |t: &str, x, y, wide, tall| child(Host::of(app), h, w!("STATIC"), t, At(x, y, wide, tall), 0, 0x80 /* SS_NOPREFIX */);
    let button = |id, label, x, y, wide| child(Host::of(app), h, w!("BUTTON"), label, At(x, y, wide, 29), id, WS_TABSTOP);
    // Who `Allow` is for: the one whose name and ID can be read above it.
    let caller = RefCell::new(None);
    let field = |t: &str, y, wide, tall, id, flags| child(Host::of(app), h, w!("EDIT"), t, At(16, y, wide, tall), id, WS_BORDER | flags);
    let set = |c: HWND, t: &str| {
        // Only what changed, so nothing flickers.
        if window_text(c) != t {
            // A button would paint itself in the system's colors.
            SendMessageW(c, WM_SETREDRAW, 0, 0);
            SetWindowTextW(c, wide(t).as_ptr());
            SendMessageW(c, WM_SETREDRAW, 1, 0);
            InvalidateRect(c, null(), 1);
        }
    };
    text("Folder", 16, 12, 352, 20);
    let folder = field(&sync::usual_folder().to_string_lossy(), 34, 352, 28, 100, WS_TABSTOP | ES_AUTOHSCROLL as u32);
    let make = button(MAKE, "Create code", 190, 76, 178);
    let copy = button(COPY, "Copy full code", 190, 116, 178);
    let emojis = button(EMOJIS, "Copy emojis", 190, 156, 178);
    let cancel = button(CODE, "Cancel code", 190, 196, 178);
    let host = text("",16,218,172,22);
    text(sync::STUN, 16, 244, 352, 20);
    let stun = field(&sync::shown().stun, 268, 352, 28, STUN, WS_TABSTOP | ES_AUTOHSCROLL as u32);
    SendMessageW(stun, EM_SETCUEBANNER, 1, wide(sync::STUN_LIKE).as_ptr() as _);
    let had = RefCell::new(sync::shown().stun);
    let code = field("", 0, 1, 1, 101, ES_READONLY as u32);
    ShowWindow(code, SW_HIDE);
    let network = button(NETWORK, sync::KEEP_OUT, 16, 310, 180);
    text("Creating a code allows access on your local network.", 16, 352, 600, 24);
    text(sync::OTHER, 16, 394, 550, 20);
    let typed = field("", 416, 508, 28, 102, WS_TABSTOP | ES_AUTOHSCROLL as u32);
    let connect = button(APPLY, "Connect", 534, 415, 94);
    let below = text(sync::PHONE, 380, 248, 248, 88);
    let line = text("", 16, 456, w - 32, 60);
    let drawn = RefCell::new(String::new());
    let fixed = Cell::new(false);
    let allow = button(ALLOW, "Allow", 16, hgt - 41, 86);
    button(CANCEL, "Close", w - 104, hgt - 41, 88);
    let update = |s: &Shown| {
        let (words, said) = s.square();
        if *drawn.borrow() != words {
            panel.square.replace(sync::picture(&words));
            drawn.replace(words);
            InvalidateRect(h, null(), 0);
        }
        set(below, said);
        if let Some(at) = &s.folder {
            set(folder, &at.to_string_lossy());
        }
        // It paints itself again each time.
        if fixed.replace(s.folder.is_some()) != s.folder.is_some() {
            SendMessageW(folder, EM_SETREADONLY, s.folder.is_some() as _, 0);
        }
        let tiles = s.tiles();
        let symbols = if tiles.is_empty() { " ".repeat(13) } else { tiles };
        if panel.grid.borrow().as_ref().is_none_or(|v| v.1 != symbols) {
            panel.grid.replace(Some((app, symbols)));
            InvalidateRect(h, null(), 0);
        }
        set(make, if s.code.is_some() { "Refresh code" } else { "Create code" });
        let there = |c: HWND, yes: bool| ShowWindow(c, if yes { SW_SHOW } else { SW_HIDE });
        let suffix = s.tile_host();
        set(host,suffix.as_deref().unwrap_or(""));
        set(emojis,if s.reach==sync::Reach::Internet {"Copy 18 emojis"} else if suffix.as_ref().is_some_and(|v| !v.is_empty()) {"Copy emojis + IP"} else {"Copy emojis"});
        there(emojis, suffix.is_some());
        there(cancel, s.code.is_some());
        there(copy, s.code.as_ref().is_some_and(|c| !c.0.is_empty()));
        there(network, s.network);
        // One that is being typed, or can't be used, stays to be put right.
        if had.replace(s.stun.clone()) != s.stun {
            set(stun, &s.stun);
        }
        set(connect, if s.joining { "Stop" } else { "Connect" });
        if s.joining && GetFocus() == typed {
            // Keys go nowhere from a field that is off.
            SetFocus(connect);
        }
        EnableWindow(typed, !s.joining as _);
        set(line, &s.line());
        caller.replace(s.caller.clone());
        ShowWindow(allow, if s.caller.is_some() { SW_SHOW } else { SW_HIDE });
    };
    update(&sync::shown());
    SetTimer(h, 1, 400, None);
    let place = || PathBuf::from(window_text(folder).trim());
    run(Host::of(app), h, &[typed, stun], make, |cmd| {
        let s = sync::shown();
        match cmd {
            CANCEL => return false,
            CODE => sync::cancel_invite(),
            MAKE => sync::invite(window_text(stun), place()),
            COPY | EMOJIS => {
                let data = if cmd == EMOJIS { s.tile_copy() } else { s.code.map_or_else(String::new, |c| c.0) };
                SetWindowTextW(code, wide(&data).as_ptr());
                SendMessageW(code, EM_SETSEL, 0, -1);
                SendMessageW(code, WM_COPY, 0, 0);
            }
            NETWORK => sync::keep_out(),
            STUN => sync::stun(&window_text(stun)),
            APPLY if GetFocus() == stun => sync::invite(window_text(stun), place()),
            APPLY if s.joining => sync::stop_joining(),
            APPLY => sync::join(window_text(typed), place()),
            ALLOW => {
                if let Some((id, name)) = caller.take() {
                    sync::allow(id, name, place());
                }
            }
            _ => {}
        }
        if let Some(question) = &s.question {
            sync::answer(ui::dialogs::message_box(h, question, "Sync", MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES);
        }
        update(&sync::shown());
        true
    });
    sync::watch(false);
    SetFocus(app.typing_editor().0);
}
pub unsafe fn show(app: &App, id: u16) -> Result<()> {
    let draw = id == DRAW;
    let e = app.typing_editor();
    let on_page = (draw && app.in_notebook()).then(|| app.notebook_picture_point());
    let link = if id == LINK {
        Some(links::Selection::read(e, None)?)
    } else {
        None
    };
    let editing = link.as_ref().is_some_and(|l| !l.url.is_empty());
    if draw && on_page.is_none() && e.inside_table() {
        return Err("Place the cursor outside a table to anchor a drawing.".into());
    }
    let panel = Panel {
        drawing: draw,
        dpi: app.dpi,
        dark: app.dark.get(),
        sketch: RefCell::default(),
        grid: RefCell::default(), square: RefCell::default(),
    };
    let (w, hgt) = if draw {
        (564, 404)
    } else if id == LINK {
        (456, 194)
    } else {
        (412, 324)
    };
    let title = match id {
        DRAW => "Drawing — Wordpad++",
        LINK if editing => "Edit link",
        LINK => "Insert link",
        _ => "Paragraph and tabs — Wordpad++",
    };
    let h = window(Host::of(app), title, w, hgt, &panel)?;
    let child = |class, text: &str, x, y, w, hgt, number, flags| child(Host::of(app), h, class, text, At(x, y, w, hgt), number, flags);
    let button =
        |id, label, x, y, width| child(w!("BUTTON"), label, x, y, width, 29, id, WS_TABSTOP);
    let mut fields = vec![];
    if draw {
        for (i, name) in ["Black", "Blue", "Red", "Green", "Eraser", "Undo", "Clear"]
            .iter()
            .enumerate()
        {
            button(10 + i as u16, name, 12 + 78 * i as i32, 10, 74);
        }
    } else if let Some(sel) = &link {
        let address = if !editing && links::valid(&sel.text) {
            &sel.text
        } else {
            &sel.url
        };
        for (n, (name, text)) in [("Display text", &sel.text), ("Web address", address)]
            .into_iter()
            .enumerate()
        {
            let y = 10 + n as i32 * 64;
            child(w!("STATIC"), name, 16, y, 420, 21, 0, 0);
            let field = child(
                w!("EDIT"),
                text,
                16,
                y + 22,
                424,
                28,
                100 + n as u16,
                WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            );
            SendMessageW(field, EM_SETLIMITTEXT, if n == 0 { 32767 } else { 4096 }, 0);
            fields.push(field);
        }
        if editing {
            button(17, "Remove link", 16, hgt - 41, 110);
        }
    } else {
        let p = e.para();
        let pt = |n: i32| format!("{}", n as f64 / 20.);
        let stops = p.stops[..p.tabs.clamp(0, 32) as usize]
            .iter()
            .map(|v| pt(v & 0xffffff))
            .collect::<Vec<_>>()
            .join(" ");
        for (i, (label, value)) in [
            ("Left indent", pt(p.left + p.offset)),
            ("Right indent", pt(p.right)),
            ("First line (+/−)", pt(-p.offset)),
            ("Space before", pt(p.before)),
            ("Space after", pt(p.after)),
            ("Tab positions", stops),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 14 + 36 * i as i32;
            child(w!("STATIC"), label, 18, y + 4, 144, 24, 0, 0);
            fields.push(child(
                w!("EDIT"),
                &value,
                166,
                y,
                220,
                26,
                100 + i as u16,
                WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            ));
        }
        child(
            w!("STATIC"),
            "All values in points. Separate tab positions with spaces.",
            18,
            235,
            375,
            26,
            0,
            0,
        );
    }
    let apply = button(
        APPLY,
        if editing {
            "Save"
        } else if draw || id == LINK {
            "Insert"
        } else {
            "OK"
        },
        w - 198,
        hgt - 41,
        86,
    );
    button(CANCEL, "Cancel", w - 104, hgt - 41, 86);
    let focus = if link.as_ref().is_some_and(|l| !l.text.is_empty()) {
        fields[1]
    } else {
        fields.first().copied().unwrap_or(apply)
    };
    let mut insert = false;
    run(Host::of(app), h, &fields, focus, |cmd| {
        match cmd {
            CANCEL => return false,
            APPLY if draw => {
                insert = true;
                return false;
            }
            APPLY | 17 if link.is_some() => {
                match link.as_ref().unwrap().replace(
                    e,
                    &window_text(fields[0]),
                    &window_text(fields[1]),
                    cmd == 17,
                ) {
                    Ok(()) => return false,
                    Err(msg) => {
                        crate::ui::dialogs::message_box(h, &msg, "Link", MB_OK);
                    }
                }
            }
            APPLY => match apply_para(e, &fields) {
                Ok(()) => return false,
                Err(msg) => {
                    crate::ui::dialogs::message_box(h, &msg, "Paragraph", MB_OK);
                }
            },
            10..=14 => panel.sketch.borrow_mut().pen = (cmd - 10) as usize,
            15 => {
                panel.sketch.borrow_mut().strokes.pop();
            }
            16 => panel.sketch.borrow_mut().strokes.clear(),
            _ => {}
        }
        true
    });
    SetFocus(e.0);
    if insert {
        let data = panel.sketch.borrow().png()?;
        if let Some(point) = on_page {
            return app.insert_notebook_picture(app.edit.get(), point, pages::picture(data, false)?);
        }
        let mut entry = app
            .objects
            .borrow()
            .get(e.slot())
            .cloned()
            .unwrap_or_default();
        entry.images.push(pages::picture(data, true)?);
        app.update_pictures(entry)?;
        app.layout_command(PREVIEW)?;
    }
    Ok(())
}
