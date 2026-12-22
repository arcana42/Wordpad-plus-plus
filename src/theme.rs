//! Dark mode only transforms the editor's display. Saved and printed colors are untouched.
use super::*;
use windows_sys::Win32::{
    Graphics::Dwm::*,
    UI::Shell::{DefSubclassProc, SetWindowSubclass},
};

// Only extend the frame under the ribbon and page rail. In particular,
// Rich Edit, the find controls and the document must never be translucent.
pub unsafe fn backdrop(app: &App, top: i32, left: i32) {
    let wanted = app.dark.get().then_some((top, left));
    if app.glass.get() == wanted {
        return;
    }
    let kind = if wanted.is_some() { DWMSBT_TABBEDWINDOW } else { DWMSBT_NONE };
    let ok = DwmSetWindowAttribute(
        app.hwnd, DWMWA_SYSTEMBACKDROP_TYPE as _, &kind as *const _ as _, 4,
    ) >= 0;
    let mut margins: MARGINS = zeroed();
    if ok && wanted.is_some() {
        margins.cyTopHeight = top;
        margins.cxLeftWidth = left;
    }
    let extended = DwmExtendFrameIntoClientArea(app.hwnd, &margins) >= 0;
    app.glass.set(if ok && extended { wanted } else { None });
}

pub unsafe fn apply(app: &App, edit: HWND) {
    let owner = app.hwnd;
    let dark = app.dark.get();
    // Both looks have dark chrome: the sapphire one and the glassy black one.
    let on = 1i32;
    DwmSetWindowAttribute(
        owner,
        DWMWA_USE_IMMERSIVE_DARK_MODE as _,
        &on as *const _ as _,
        4,
    );
    SetWindowSubclass(edit, Some(render), 1, ptr(app) as _);
    SetWindowTheme(
        edit,
        if dark {
            w!("DarkMode_Explorer")
        } else {
            w!("Explorer")
        },
        null(),
    );
    InvalidateRect(edit, null(), 0);
}

fn shade(pixel: u32) -> u32 {
    // Give antialiased edges a little more weight. Mix a small amount of
    // white into dark saturated inks, which otherwise stay dim on charcoal.
    let r = (pixel >> 16 & 255) as i32;
    let g = (pixel >> 8 & 255) as i32;
    let b = (pixel & 255) as i32;
    let hi = r.max(g).max(b);
    let lo = r.min(g).min(b);
    let delta = 255 - hi - lo;
    let ink = 255 - (hi + lo) / 2;
    let edge = ink * (255 - ink) / 750;
    let tint = (hi - lo) * (ink - 48).max(0) / 165;
    let channel = |v: i32| {
        let reflected = v + delta;
        let lighter = reflected + (255 - reflected) * tint / 255;
        (31 + ((lighter * 222 + edge * 64) / 255).min(222)) as u32
    };
    channel(r) << 16 | channel(g) << 8 | channel(b)
}

unsafe extern "system" fn render(
    h: HWND,
    msg: u32,
    w: usize,
    l: isize,
    _id: usize,
    data: usize,
) -> isize {
    // App is boxed and outlives its child controls.
    let app = &*(data as *const App);
    let main = h == app.edit.get().0;
    if !main && msg == WM_MOUSEWHEEL {
        return app.edit.get().msg(msg, w, l);
    }
    // Right-click opens the emoji picker. Rich Edit with an OLE callback
    // doesn't pass right-clicks on as WM_CONTEXTMENU, so ask the window
    // directly, after the click is done.
    if msg == WM_RBUTTONUP && (main || app.area(h).is_some()) {
        if GetCapture() == h {
            ReleaseCapture();
        }
        let mut at = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
        ClientToScreen(h, &mut at);
        PostMessageW(app.hwnd, WM_CONTEXTMENU, h as usize, (at.x as u16 as isize) | ((at.y as u16 as isize) << 16));
        return 0;
    }
    if msg == WM_CONTEXTMENU && (main || app.area(h).is_some()) {
        return SendMessageW(app.hwnd, WM_CONTEXTMENU, h as usize, l);
    }
    if msg == WM_LBUTTONDOWN && w & 8 != 0 && (main || app.area(h).is_some()) {
        let point = POINT {
            x: l as i16 as i32,
            y: (l >> 16) as i16 as i32,
        };
        let editor = Editor(h);
        let at = editor.msg(WM_USER + 39, 0, ptr(&point));
        if at >= 0 && links::follow(app, editor, at as usize) {
            return 0;
        }
    }
    if msg == WM_MOUSEWHEEL && (w & 0x0008/* MK_CONTROL */) == 0 {
        // Rich Edit ignores wheel messages without WS_VSCROLL. Accumulate
        // partial notches so precision wheels and touchpads work as well.
        let delta = app.wheel_delta.get() + (w >> 16) as i16 as i32;
        app.wheel_delta.set(delta % 120);
        let steps = delta / 120;
        if steps != 0 {
            let mut lines = 3u32;
            SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                (&mut lines as *mut u32).cast(),
                0,
            );
            if lines == u32::MAX {
                for _ in 0..steps.unsigned_abs() {
                    SendMessageW(
                        h,
                        WM_VSCROLL,
                        if steps > 0 { SB_PAGEUP } else { SB_PAGEDOWN } as usize,
                        0,
                    );
                }
            } else {
                SendMessageW(h, EM_LINESCROLL, 0, -steps as isize * lines as isize);
            }
        }
        return 0;
    }
    let dark = app.dark.get();
    if !matches!(msg, WM_PAINT | WM_PRINTCLIENT | WM_ERASEBKGND) {
        return DefSubclassProc(h, msg, w, l);
    }
    let custom = dark || (main && !app.rules.borrow().is_empty());
    // Emoji in view are drawn again in color after Rich Edit paints.
    let emoji = if msg == WM_ERASEBKGND || !(main || app.area(h).is_some()) {
        vec![]
    } else {
        crate::ui::color_emoji::visible(h)
    };
    if !custom && emoji.is_empty() {
        return DefSubclassProc(h, msg, w, l);
    }
    if msg == WM_ERASEBKGND {
        return if custom { 1 } else { DefSubclassProc(h, msg, w, l) };
    }
    let mut rect = zeroed();
    GetClientRect(h, &mut rect);
    let (width, height) = (rect.right, rect.bottom);
    if width <= 0 || height <= 0 {
        return DefSubclassProc(h, msg, w, l);
    }
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as _;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut bits = null_mut();
    let mem = CreateCompatibleDC(null_mut());
    let bitmap = CreateDIBSection(mem, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bitmap.is_null() || mem.is_null() {
        DeleteDC(mem);
        DeleteObject(bitmap);
        return DefSubclassProc(h, msg, w, l);
    }
    let mut ps = zeroed();
    let dst = if msg == WM_PAINT {
        BeginPaint(h, &mut ps)
    } else {
        w as HDC
    };
    let old = SelectObject(mem, bitmap);
    FillRect(mem, &rect, GetStockObject(WHITE_BRUSH));
    DefSubclassProc(h, WM_PRINTCLIENT, mem as _, PRF_CLIENT as _);
    if main { app.paint_rules(mem, width); }
    let spots = crate::ui::color_emoji::locate(app, h, emoji);
    GdiFlush();
    let area = if msg == WM_PAINT { ps.rcPaint } else { rect };
    let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, width as usize * height as usize);
    let x = area.left.max(0);
    let right = area.right.min(width);
    if right > x {
        if dark {
            // Rich Edit already drew pictures in their original colors. Exclude
            // their on-screen rectangles from the text contrast transform.
            let mut photos = vec![];
            for &(at, w, h) in app.pictures.borrow().iter().filter(|_| main) {
                let mut p: POINT = zeroed();
                app.edit
                    .get()
                    .msg(WM_USER + 38, mut_ptr(&mut p) as _, at as _);
                let scale = |v: i32| {
                    ((v as i64 * app.dpi as i64 * app.zoom.get() as i64 + 72000) / 144000) as i32
                };
                let bottom = p.y.saturating_add(scale(h));
                if p.y < height && bottom > 0 {
                    photos.push((p.x, p.y, p.x.saturating_add(scale(w)), bottom));
                }
            }
            photos.sort_unstable();
            for y in area.top.max(0)..area.bottom.min(height) {
                let start = y as usize * width as usize;
                let mut col = x;
                for &(left, top, end, bottom) in &photos {
                    if y >= top && y < bottom && end > col {
                        for p in &mut pixels
                            [start + col as usize..start + left.clamp(col, right) as usize]
                        {
                            *p = shade(*p)
                        }
                        col = end.min(right);
                    }
                }
                for p in &mut pixels[start + col as usize..start + right as usize] {
                    *p = shade(*p)
                }
            }
        }
        if !spots.is_empty() {
            crate::ui::color_emoji::draw(mem, width, height, pixels, &spots);
            GdiFlush();
        }
        BitBlt(
            dst,
            x,
            area.top,
            right - x,
            area.bottom - area.top,
            mem,
            x,
            area.top,
            SRCCOPY,
        );
    }
    SelectObject(mem, old);
    DeleteObject(bitmap);
    DeleteDC(mem);
    if msg == WM_PAINT {
        EndPaint(h, &ps);
    }
    0
}

// Windows Rich Edit persists paragraph borders but leaves them out of WM_PRINTCLIENT.
// Index its own stream after edits so painting never moves the selection or caret.
impl App {
    pub unsafe fn refresh_rules(&self) {
        let e = self.edit.get();
        let mut rules = Vec::new();
        let raw = e.raw_text().unwrap_or_default();
        let positions = raw
            .iter()
            .enumerate()
            .filter_map(|(n, &v)| (v == 0xfffc).then_some(n));
        let extents = self
            .objects
            .borrow()
            .entries
            .iter()
            .flat_map(|o| &o.images)
            .map(|p| p.display_size())
            .collect::<Vec<_>>();
        self.pictures.replace(
            positions
                .zip(extents)
                .map(|(n, (w, h))| (n, w, h))
                .collect(),
        );
        if let Ok(Content::Rich(rtf)) = e.rtf(3) {
            if rtf.windows(6).any(|v| v == br"\brdrb" || v == br"\brdrt") {
                rules = border_positions(&rtf, &raw);
            }
        }
        let repaint = !rules.is_empty() || !self.rules.borrow().is_empty();
        self.rules.replace(rules);
        if repaint {
            InvalidateRect(e.0, null(), 0);
        }
    }
    unsafe fn paint_rules(&self, dc: HDC, width: i32) {
        if self.rules.borrow().is_empty() {
            return;
        }
        let e = self.edit.get();
        let y = |offset: usize| {
            let mut pt: POINT = zeroed();
            e.msg(WM_USER + 38, mut_ptr(&mut pt) as _, offset as _);
            pt.y
        };
        let brush = CreateSolidBrush(rgb(0x000000));
        let right = width.min(self.px(600 * self.zoom.get() / 100));
        for &(start, end, sides) in self.rules.borrow().iter() {
            let top = y(start);
            let next = y(end + 1);
            let bottom = if next > top {
                next - 1
            } else {
                y(end) + self.px(18 * self.zoom.get() / 100)
            };
            for (mask, line) in [(1, top), (2, bottom)] {
                if sides & mask != 0 {
                    FillRect(
                        dc,
                        &RECT {
                            left: 1,
                            right,
                            top: line,
                            bottom: line + self.px(1),
                        },
                        brush,
                    );
                }
            }
        }
        DeleteObject(brush);
    }
}
fn border_positions(rtf: &[u8], raw: &[u16]) -> Vec<(usize, usize, u8)> {
    let mut result = Vec::new();
    let (mut i, mut pos, mut borders, mut table) = (0, 0, 0, false);
    while i < rtf.len() && pos <= raw.len() {
        if rtf[i] != b'\\' {
            i += 1;
            continue;
        }
        i += 1;
        let from = i;
        while i < rtf.len() && rtf[i].is_ascii_alphabetic() {
            i += 1;
        }
        if from == i {
            i += 1;
            continue;
        }
        match &rtf[from..i] {
            b"pard" => borders = 0,
            b"brdrt" => borders |= 1,
            b"brdrb" => borders |= 2,
            b"trowd" => table = true,
            b"row" if table => {
                table = false;
                borders = 0;
                let Some(offset) = raw[pos..].windows(2).position(|p| p == [0xfffb, 13]) else {
                    break;
                };
                pos += offset + 2;
            }
            b"par" if !table => {
                let end = raw[pos..]
                    .iter()
                    .position(|v| *v == 13)
                    .map_or(raw.len(), |n| pos + n);
                if borders != 0 {
                    result.push((pos, end, borders));
                }
                pos = end + 1;
            }
            _ => {}
        }
    }
    result
}
#[test]
fn dark_ink_stays_legible() {
    assert_eq!(shade(0xffffff), 0x1f1f1f);
    assert_eq!(shade(0), 0xfdfdfd);
    for ink in [0x1254b8, 0x1758a1, 0x20334c, 0x0000ff, 0x000000] {
        let c = shade(ink);
        let brightness = (c >> 16) * 299 + ((c >> 8) & 255) * 587 + (c & 255) * 114;
        assert!(brightness > 150000, "dark ink {ink:06x} became {c:06x}");
    }
}
