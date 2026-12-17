//! Dialog chrome shares the ribbon palette. Native controls retain input,
//! keyboard navigation, accessibility and the dialog's default command.
use super::*;
use windows_sys::Win32::{
    Graphics::Dwm::*,
    UI::Shell::{DefSubclassProc, SetWindowSubclass},
};

thread_local! {
    static OWNER:Cell<HWND>=const{Cell::new(null_mut())};
    static DARK_MODE:Cell<bool>=const{Cell::new(false)};
    static MESSAGE:Cell<bool>=const{Cell::new(false)};
}
/// Subclass data: bit 0 is dark mode, bit 1 marks a message box, which is
/// painted entirely in the dialog color (Windows paints a light band
/// behind its buttons).
const DARK_FLAG: usize = 1;
const MESSAGE_BOX: usize = 2;

/// A message box in the Wordpad++ colors, without an icon. Returns the
/// button chosen, as MessageBoxW does.
pub unsafe fn message_box(owner: HWND, text: &str, title: &str, flags: u32) -> i32 {
    let previous = MESSAGE.replace(true);
    let answer = MessageBoxW(owner, wide(text).as_ptr(), wide(title).as_ptr(), flags & !MB_ICONMASK);
    MESSAGE.set(previous);
    answer
}
pub fn set_mode(dark: bool) {
    DARK_MODE.set(dark)
}
pub struct Watch(HHOOK);
impl Drop for Watch {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                UnhookWindowsHookEx(self.0);
            }
        }
        OWNER.set(null_mut());
    }
}
pub unsafe fn watch(app: &App) -> Watch {
    OWNER.set(app.hwnd);
    set_mode(app.dark.get());
    let thread = GetWindowThreadProcessId(app.hwnd, null_mut());
    Watch(if thread == 0 {
        null_mut()
    } else {
        SetWindowsHookExW(WH_CBT, Some(activate), null_mut(), thread)
    })
}

unsafe fn class(h: HWND) -> String {
    let mut buf = [0u16; 64];
    GetClassNameW(h, buf.as_mut_ptr(), 64);
    unwide(&buf)
}
unsafe extern "system" fn activate(code: i32, w: usize, l: isize) -> isize {
    let h = w as HWND;
    if code == HCBT_ACTIVATE as i32
        && GetAncestor(h, GA_ROOTOWNER) == OWNER.get()
        && class(h) == "#32770"
    {
        let dark = DARK_MODE.get();
        // Explorer hosts its own nested file views. Keep the system's
        // controls and their own contrast settings inside those views.
        if !FindWindowExW(h, null_mut(), w!("DirectUIHWND"), null()).is_null() {
            caption(h, dark);
        } else {
            style_with(h, dark, MESSAGE.get());
        }
    }
    CallNextHookEx(null_mut(), code, w, l)
}
pub fn background(dark: bool) -> u32 {
    menu_colors(dark).panel
}
pub unsafe fn caption(h: HWND, dark: bool) {
    let c = menu_colors(dark);
    for (attr, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, 1u32),
        (DWMWA_CAPTION_COLOR, rgb(c.panel)),
        (DWMWA_TEXT_COLOR, rgb(c.ink)),
        (DWMWA_BORDER_COLOR, rgb(c.line)),
    ] {
        DwmSetWindowAttribute(h, attr as _, &value as *const _ as _, 4);
    }
}
pub unsafe fn control_colors(dc: HDC, dark: bool, field: bool) -> isize {
    let colors = menu_colors(dark);
    let bg = rgb(if field { colors.side } else { colors.panel });
    SetTextColor(dc, rgb(colors.ink));
    SetBkColor(dc, bg);
    SetDCBrushColor(dc, bg);
    GetStockObject(DC_BRUSH) as _
}
pub unsafe fn style(h: HWND, dark: bool) {
    style_with(h, dark, false)
}
unsafe fn style_with(h: HWND, dark: bool, message: bool) {
    caption(h, dark);
    let mode = if dark { DARK_FLAG } else { 0 } | if message { MESSAGE_BOX } else { 0 };
    SetWindowSubclass(h, Some(dialog_proc), 1, mode);
    let mut child = GetWindow(h, GW_CHILD);
    while !child.is_null() {
        let kind = class(child);
        if kind.eq_ignore_ascii_case("button") {
            let flags = GetWindowLongW(child, GWL_STYLE);
            if matches!(flags & BS_TYPEMASK, BS_PUSHBUTTON | BS_DEFPUSHBUTTON)
                && flags & (BS_BITMAP | BS_ICON | BS_MULTILINE) == 0
            {
                SetWindowSubclass(child, Some(button_proc), 1, dark as usize);
            } else {
                SetWindowTheme(child, w!("DarkMode_Explorer"), null());
            }
        }
        child = GetWindow(child, GW_HWNDNEXT);
    }
    InvalidateRect(h, null(), 1);
}
unsafe extern "system" fn dialog_proc(
    h: HWND,
    msg: u32,
    w: usize,
    l: isize,
    _: usize,
    mode: usize,
) -> isize {
    let dark = mode & DARK_FLAG != 0;
    match msg {
        WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            control_colors(w as _, dark, false)
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => control_colors(w as _, dark, true),
        // A message box is one color, its button band included.
        WM_ERASEBKGND if mode & MESSAGE_BOX != 0 => {
            let mut r = zeroed();
            GetClientRect(h, &mut r);
            SetDCBrushColor(w as HDC, rgb(menu_colors(dark).panel));
            FillRect(w as HDC, &r, GetStockObject(DC_BRUSH) as _);
            1
        }
        WM_PAINT if mode & MESSAGE_BOX != 0 => {
            let mut ps = zeroed();
            let dc = BeginPaint(h, &mut ps);
            SetDCBrushColor(dc, rgb(menu_colors(dark).panel));
            FillRect(dc, &ps.rcPaint, GetStockObject(DC_BRUSH) as _);
            EndPaint(h, &ps);
            0
        }
        _ => DefSubclassProc(h, msg, w, l),
    }
}
unsafe extern "system" fn button_proc(
    h: HWND,
    msg: u32,
    w: usize,
    l: isize,
    _: usize,
    mode: usize,
) -> isize {
    match msg {
        WM_PAINT | WM_PRINTCLIENT => {
            let mut ps = zeroed();
            let dc = if msg == WM_PAINT {
                BeginPaint(h, &mut ps)
            } else {
                w as HDC
            };
            let saved = SaveDC(dc);
            let colors = menu_colors(mode != 0);
            let mut r = zeroed();
            GetClientRect(h, &mut r);
            let pressed = SendMessageW(h, BM_GETSTATE, 0, 0) & BST_PUSHED as isize != 0;
            let focused = GetFocus() == h;
            let enabled = IsWindowEnabled(h) != 0;
            let primary = GetDlgCtrlID(h) == IDOK
                || GetWindowLongW(h, GWL_STYLE) & BS_TYPEMASK == BS_DEFPUSHBUTTON;
            let fill = if pressed {
                colors.hover
            } else if primary && enabled {
                colors.accent
            } else {
                colors.side
            };
            let brush = GetStockObject(DC_BRUSH);
            SetDCBrushColor(dc, rgb(colors.panel));
            FillRect(dc, &r, brush);
            SetDCBrushColor(dc, rgb(fill));
            SetDCPenColor(dc, rgb(if focused { colors.ink } else { colors.line }));
            SelectObject(dc, brush);
            SelectObject(dc, GetStockObject(DC_PEN));
            let radius = GetDpiForWindow(h) as i32 / 10;
            RoundRect(dc, 0, 0, r.right, r.bottom, radius, radius);
            SelectObject(dc, SendMessageW(h, WM_GETFONT, 0, 0) as _);
            SetBkMode(dc, TRANSPARENT as _);
            SetTextColor(
                dc,
                rgb(if !enabled {
                    colors.dim
                } else if primary && !pressed {
                    0x101722
                } else {
                    colors.ink
                }),
            );
            DrawTextW(
                dc,
                wide(&window_text(h)).as_ptr(),
                -1,
                &mut r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            RestoreDC(dc, saved);
            if msg == WM_PAINT {
                EndPaint(h, &ps);
            }
            0
        }
        WM_SETFOCUS | WM_KILLFOCUS | BM_SETSTATE | BM_SETSTYLE | WM_ENABLE => {
            let result = DefSubclassProc(h, msg, w, l);
            InvalidateRect(h, null(), 0);
            result
        }
        _ => DefSubclassProc(h, msg, w, l),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    thread_local! {static RESULT:Cell<Option<(u32,u32,u32)>>=const{Cell::new(None)};}
    unsafe extern "system" fn check(owner: HWND, _: u32, id: usize, _: u32) {
        let h = GetWindow(owner, GW_ENABLEDPOPUP);
        if h.is_null() || h == owner {
            return;
        }
        KillTimer(owner, id);
        let dc = GetDC(h);
        SendMessageW(h, WM_CTLCOLORSTATIC, dc as _, 0);
        let bg = GetBkColor(dc);
        let ink = GetTextColor(dc);
        SendMessageW(h, WM_CTLCOLOREDIT, dc as _, 0);
        RESULT.set(Some((bg, ink, GetBkColor(dc))));
        ReleaseDC(h, dc);
        PostMessageW(h, WM_CLOSE, 0, 0);
    }
    #[test]
    fn modal_dialog_palette() {
        unsafe {
            crate::scroll::with_editor(|app| {
                let _watch = watch(app);
                for dark in [false, true] {
                    if dark != app.dark.get() {
                        app.command(DARK);
                    }
                    let colors = menu_colors(dark);
                    for cmd in [LINK, PARAGRAPH, DRAW, ABOUT] {
                        assert_ne!(SetTimer(app.hwnd, 79, 80, Some(check)), 0);
                        app.command(cmd);
                        assert_eq!(
                            RESULT.take(),
                            Some((rgb(colors.panel), rgb(colors.ink), rgb(colors.side))),
                            "command {cmd}"
                        );
                    }
                }
            })
        }
    }
}
