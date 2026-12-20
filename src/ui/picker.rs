//! A keyboard-accessible table size picker anchored below the formatting toolbar.
use super::*;
const COLS: i32 = 10;
const ROWS: i32 = 8;
const STEP: i32 = 23;
const WIDTH: i32 = 254;
const HEIGHT: i32 = 302;
const CREATE: Box2 = Box2(166, 255, 76, 33);

struct Picker<'a> {
    app: &'a App,
    fields: [HWND; 2],
    size: Cell<(i32, i32)>,
    error: Cell<bool>,
}
fn grid(x: i32, y: i32) -> Option<(i32, i32)> {
    if (12..12 + COLS * STEP).contains(&x) && (40..40 + ROWS * STEP).contains(&y) {
        Some(((x - 12) / STEP + 1, (y - 40) / STEP + 1))
    } else {
        None
    }
}

impl Picker<'_> {
    unsafe fn select(&self, hwnd: HWND, cols: i32, rows: i32) {
        let pair = (cols.clamp(1, COLS), rows.clamp(1, ROWS));
        self.size.set(pair);
        self.error.set(false);
        for (h, v) in self.fields.into_iter().zip([pair.0, pair.1]) {
            SetWindowTextW(h, wide(&v.to_string()).as_ptr());
        }
        InvalidateRect(hwnd, null(), 0);
    }
    unsafe fn confirm(&self, hwnd: HWND) -> Option<(usize, usize)> {
        let [x, y] = self
            .fields
            .map(|h| window_text(h).parse::<usize>().unwrap_or(0));
        if (1..=63).contains(&x) && (1..=500).contains(&y) {
            Some((x, y))
        } else {
            self.error.set(true);
            InvalidateRect(hwnd, null(), 0);
            None
        }
    }
    unsafe fn draw(&self, dc: HDC) {
        let c = Canvas { app: self.app, dc };
        let dark = self.app.dark.get();
        let MenuColors {
            panel,
            line,
            ink,
            accent,
            hover: highlight,
            side,
            ..
        } = menu_colors(dark);
        SetBkMode(dc, TRANSPARENT as _);
        c.fill(Box2(0, 0, WIDTH, HEIGHT), line);
        c.fill(Box2(1, 1, WIDTH - 2, HEIGHT - 2), panel);
        let (x, y) = self.size.get();
        let title = if self.error.get() {
            "Use 1–63 columns, 1–500 rows".into()
        } else if x > 0 {
            format!("{x} × {y} table")
        } else {
            "Insert table".into()
        };
        c.text(
            Box2(14, 2, 226, 36),
            &title,
            14,
            ink,
            600,
            "Segoe UI",
            DT_LEFT,
        );
        for col in 0..COLS {
            for row in 0..ROWS {
                let b = Box2(13 + col * STEP, 41 + row * STEP, 20, 20);
                let on = col < x && row < y;
                c.round(b, if on { accent } else { line }, 3);
                c.round(
                    Box2(b.0 + 1, b.1 + 1, 18, 18),
                    if on { highlight } else { panel },
                    2,
                );
            }
        }
        c.fill(Box2(12, 230, 230, 1), line);
        for (x, label) in [(12, "Columns"), (89, "Rows")] {
            c.text(
                Box2(x, 233, 70, 22),
                label,
                12,
                ink,
                400,
                "Segoe UI",
                DT_LEFT,
            );
            c.round(Box2(x, 255, 68, 33), line, 4);
            c.round(Box2(x + 1, 256, 66, 31), side, 3);
        }
        c.round(CREATE, 0x1254b8, 5);
        c.label(CREATE, "Create", 14, 0xffffff);
    }
}
unsafe extern "system" fn proc(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    let state = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Picker;
    if !state.is_null() && msg == WM_CTLCOLOREDIT {
        let colors = menu_colors((*state).app.dark.get());
        SetTextColor(w as _, rgb(colors.ink));
        SetBkColor(w as _, rgb(colors.side));
        SetDCBrushColor(w as _, rgb(colors.side));
        return GetStockObject(DC_BRUSH) as _;
    }
    if !state.is_null() && msg == WM_PAINT {
        let mut ps = zeroed();
        let dc = BeginPaint(h, &mut ps);
        let mem = CreateCompatibleDC(dc);
        let app = (*state).app;
        let (width, height) = (app.px(WIDTH), app.px(HEIGHT));
        let bmp = CreateCompatibleBitmap(dc, width, height);
        let old = SelectObject(mem, bmp);
        (*state).draw(mem);
        BitBlt(dc, 0, 0, width, height, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        EndPaint(h, &ps);
        return 0;
    }
    DefWindowProcW(h, msg, w, l)
}

pub(super) unsafe fn choose(app: &App, anchor: Box2) -> Option<(usize, usize)> {
    let target = app.typing_editor();
    let class = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: GetModuleHandleW(null()),
        lpszClassName: w!("WordpadPlusPlusTablePicker"),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..zeroed()
    };
    RegisterClassW(&class);
    let px = |x| app.px(x);
    let x = anchor.0.min(app.dimensions().0 - WIDTH - 8);
    let h = CreateWindowExW(
        0,
        class.lpszClassName,
        w!("Insert table"),
        WS_CHILD | WS_CLIPCHILDREN,
        px(x),
        px(82),
        px(WIDTH),
        px(HEIGHT),
        app.hwnd,
        null_mut(),
        class.hInstance,
        null(),
    );
    if h.is_null() {
        return None;
    }
    let fields = [18, 95].map(|x| {
        let f = CreateWindowExW(
            0,
            w!("EDIT"),
            w!("2"),
            WS_CHILD | WS_VISIBLE | ES_NUMBER as u32,
            px(x),
            px(262),
            px(54),
            px(20),
            h,
            null_mut(),
            class.hInstance,
            null(),
        );
        SendMessageW(f, WM_SETFONT, app.small_font as _, 0);
        SendMessageW(f, EM_SETLIMITTEXT, 3, 0);
        f
    });
    let picker = Picker {
        app,
        fields,
        size: Cell::new((0, 0)),
        error: Cell::default(),
    };
    SetWindowLongPtrW(h, GWLP_USERDATA, ptr(&picker));
    SetWindowPos(
        h,
        HWND_TOP,
        0,
        0,
        0,
        0,
        SWP_NOSIZE | SWP_NOMOVE | SWP_SHOWWINDOW,
    );
    SetFocus(h);
    let mut result = None;
    let mut m: MSG = zeroed();
    while IsWindow(h) != 0 {
        let status = GetMessageW(&mut m, null_mut(), 0, 0);
        if status <= 0 {
            if status == 0 {
                PostQuitMessage(m.wParam as _);
            }
            break;
        }
        let field = fields.contains(&m.hwnd);
        let inside = m.hwnd == h || field;
        if !inside
            && matches!(
                m.message,
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_NCLBUTTONDOWN | WM_CLOSE
            )
        {
            if m.message == WM_CLOSE {
                PostMessageW(m.hwnd, WM_CLOSE, 0, 0);
            }
            break;
        }
        if m.hwnd == h && matches!(m.message, WM_MOUSEMOVE | WM_LBUTTONDOWN) {
            let x = (m.lParam as i16 as i32) * 96 / app.dpi;
            let y = ((m.lParam >> 16) as i16 as i32) * 96 / app.dpi;
            if let Some((col, row)) = grid(x, y) {
                if picker.size.get() != (col, row) {
                    picker.select(h, col, row);
                }
                if m.message == WM_LBUTTONDOWN {
                    result = Some((col as _, row as _));
                    break;
                }
            } else if m.message == WM_LBUTTONDOWN && CREATE.inside(x, y) {
                result = picker.confirm(h);
                if result.is_some() {
                    break;
                }
            }
            continue;
        }
        if inside && m.message == WM_KEYDOWN {
            let (x, y) = picker.size.get();
            match m.wParam as u16 {
                VK_ESCAPE => break,
                VK_RETURN => {
                    result = picker.confirm(h);
                    if result.is_some() {
                        break;
                    }
                    continue;
                }
                VK_TAB => {
                    let f = if m.hwnd == fields[0] {
                        fields[1]
                    } else {
                        fields[0]
                    };
                    SetFocus(f);
                    SendMessageW(f, EM_SETSEL, 0, -1);
                    continue;
                }
                VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN if !field => {
                    let (dx, dy) = match m.wParam as u16 {
                        VK_LEFT => (-1, 0),
                        VK_RIGHT => (1, 0),
                        VK_UP => (0, -1),
                        _ => (0, 1),
                    };
                    picker.select(h, x + dx, y + dy);
                    continue;
                }
                _ => {}
            }
        }
        if field && m.message == WM_CHAR {
            picker.size.set((0, 0));
            picker.error.set(false);
            InvalidateRect(h, null(), 0);
        }
        TranslateMessage(&m);
        DispatchMessageW(&m);
        if GetFocus() != h && !fields.contains(&GetFocus()) {
            break;
        }
    }
    DestroyWindow(h);
    if IsWindow(app.hwnd) != 0 {
        if IsWindow(target.0) != 0 {
            SetFocus(target.0);
        }
    }
    result
}
#[test]
fn grid_bounds() {
    for col in 0..COLS {
        for row in 0..ROWS {
            assert_eq!(grid(12 + col * STEP + STEP / 2, 40 + row * STEP + STEP / 2),
                Some((col + 1, row + 1)));
        }
    }
    assert_eq!(grid(12, 40), Some((1, 1)));
    assert_eq!(grid(241, 223), Some((10, 8)));
    assert_eq!(grid(242, 40), None);
    assert_eq!(grid(35, 63), Some((2, 2)));
}
