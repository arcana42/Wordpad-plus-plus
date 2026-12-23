//! Screen Clipping: Wordpad++ steps aside, the screen is shown frozen and
//! dimmed, and the area dragged across goes into the document as a picture.
use super::*;
use windows_sys::Win32::Graphics::Dwm::DwmFlush;

/// A copy of the whole desktop (every monitor), top-down 32-bit pixels.
pub(crate) struct Shot {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u32>,
}

impl Shot {
    pub(crate) unsafe fn take() -> Result<Self, String> {
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        let screen = GetDC(null_mut());
        let (mem, bitmap, bits) = dib(screen, width, height);
        if bitmap.is_null() {
            ReleaseDC(null_mut(), screen);
            DeleteDC(mem);
            return Err("There isn't enough memory to copy the screen.".into());
        }
        let old = SelectObject(mem, bitmap);
        let ok = BitBlt(mem, 0, 0, width, height, screen, left, top, SRCCOPY | CAPTUREBLT) != 0;
        GdiFlush();
        let pixels = std::slice::from_raw_parts(bits as *const u32, (width * height) as usize).to_vec();
        SelectObject(mem, old);
        DeleteObject(bitmap);
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
        if !ok {
            return Err("Windows didn't allow copying the screen.".into());
        }
        Ok(Shot { left, top, width, height, pixels })
    }

    /// The area `r` (pixels of the shot) as a PNG.
    pub(crate) fn png(&self, r: RECT) -> Result<Vec<u8>, String> {
        let r = clamp(r, self.width, self.height);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w < 2 || h < 2 {
            return Err("Drag across the area to clip.".into());
        }
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in r.top..r.bottom {
            let row = &self.pixels[(y * self.width + r.left) as usize..(y * self.width + r.right) as usize];
            for &p in row {
                rgba.extend([(p >> 16) as u8, (p >> 8) as u8, p as u8, 255]);
            }
        }
        let size = tiny_skia::IntSize::from_wh(w as u32, h as u32).ok_or("The clipping is empty.")?;
        tiny_skia::Pixmap::from_vec(rgba, size)
            .ok_or("The clipping is too large.")?
            .encode_png()
            .map_err(|e| e.to_string())
    }
}

/// A rectangle from two corners, inside `width` × `height`.
pub(crate) fn clamp(r: RECT, width: i32, height: i32) -> RECT {
    RECT {
        left: r.left.min(r.right).clamp(0, width),
        top: r.top.min(r.bottom).clamp(0, height),
        right: r.left.max(r.right).clamp(0, width),
        bottom: r.top.max(r.bottom).clamp(0, height),
    }
}

/// A memory DC with a top-down 32-bit DIB of `width` × `height`.
unsafe fn dib(like: HDC, width: i32, height: i32) -> (HDC, HBITMAP, *mut c_void) {
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut bits = null_mut();
    let mem = CreateCompatibleDC(like);
    let bitmap = CreateDIBSection(mem, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    (mem, bitmap, bits)
}
use std::ffi::c_void;

/// The full-screen window the area is dragged on.
struct Overlay {
    shot: Shot,
    /// The screen bright and dimmed, ready to paint.
    bright: (HDC, HBITMAP),
    dim: (HDC, HBITMAP),
    start: Cell<Option<POINT>>,
    now: Cell<POINT>,
    done: Cell<Option<bool>>,
    accent: u32,
}

impl Overlay {
    fn selection(&self) -> Option<RECT> {
        let a = self.start.get()?;
        let b = self.now.get();
        Some(clamp(RECT { left: a.x, top: a.y, right: b.x, bottom: b.y }, self.shot.width, self.shot.height))
    }
    unsafe fn paint(&self, dc: HDC) {
        let (w, h) = (self.shot.width, self.shot.height);
        let (mem, bitmap, _) = dib(dc, w, h);
        let old = SelectObject(mem, bitmap);
        BitBlt(mem, 0, 0, w, h, self.dim.0, 0, 0, SRCCOPY);
        if let Some(r) = self.selection() {
            BitBlt(mem, r.left, r.top, r.right - r.left, r.bottom - r.top, self.bright.0, r.left, r.top, SRCCOPY);
            let brush = CreateSolidBrush(rgb(self.accent));
            for edge in [
                RECT { left: r.left - 2, top: r.top - 2, right: r.right + 2, bottom: r.top },
                RECT { left: r.left - 2, top: r.bottom, right: r.right + 2, bottom: r.bottom + 2 },
                RECT { left: r.left - 2, top: r.top, right: r.left, bottom: r.bottom },
                RECT { left: r.right, top: r.top, right: r.right + 2, bottom: r.bottom },
            ] {
                FillRect(mem, &edge, brush);
            }
            DeleteObject(brush);
        }
        // The hint, centered on the primary monitor.
        let hint = wide("Drag across the area to clip. Esc cancels.");
        let f = font(GetDpiForSystem() as i32 * 16 / 96, 600, "Segoe UI");
        let of = SelectObject(mem, f);
        SetBkMode(mem, TRANSPARENT as _);
        SetTextColor(mem, 0xFFFFFF);
        let primary = (-self.shot.left, -self.shot.top, GetSystemMetrics(SM_CXSCREEN));
        let mut r = RECT { left: primary.0, top: primary.1 + 24, right: primary.0 + primary.2, bottom: primary.1 + 80 };
        DrawTextW(mem, hint.as_ptr(), -1, &mut r, DT_CENTER | DT_SINGLELINE);
        SelectObject(mem, of);
        DeleteObject(f);
        BitBlt(dc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bitmap);
        DeleteDC(mem);
    }
}

unsafe extern "system" fn overlay_proc(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    let o = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Overlay;
    if o.is_null() {
        return DefWindowProcW(h, msg, w, l);
    }
    let o = &*o;
    let at = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(h, &mut ps);
            o.paint(dc);
            EndPaint(h, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(null_mut(), IDC_CROSS));
            1
        }
        WM_LBUTTONDOWN => {
            SetCapture(h);
            o.start.set(Some(at));
            o.now.set(at);
            InvalidateRect(h, null(), 0);
            0
        }
        WM_MOUSEMOVE if o.start.get().is_some() => {
            o.now.set(at);
            InvalidateRect(h, null(), 0);
            0
        }
        WM_LBUTTONUP if o.start.get().is_some() => {
            ReleaseCapture();
            o.now.set(at);
            o.done.set(Some(true));
            0
        }
        WM_RBUTTONDOWN => {
            o.done.set(Some(false));
            0
        }
        WM_KEYDOWN if w as u16 == VK_ESCAPE => {
            o.done.set(Some(false));
            0
        }
        WM_ACTIVATE if w & 0xFFFF == 0 => {
            // Another window took over: give up.
            o.done.set(Some(false));
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

/// Lets the user drag across the screen; returns the clipped area as a PNG,
/// or None if cancelled.
pub(crate) unsafe fn clip(owner: HWND, accent: u32) -> Result<Option<Vec<u8>>, String> {
    // Step aside so the screen shows what is underneath.
    let visible = IsWindowVisible(owner) != 0;
    if visible {
        ShowWindow(owner, SW_HIDE);
        DwmFlush();
        std::thread::sleep(std::time::Duration::from_millis(200));
        DwmFlush();
    }
    let shot = Shot::take();
    let result = shot.and_then(|shot| drag(shot, accent));
    if visible {
        ShowWindow(owner, SW_SHOW);
        SetForegroundWindow(owner);
    }
    result
}

unsafe fn drag(shot: Shot, accent: u32) -> Result<Option<Vec<u8>>, String> {
    let (w, h) = (shot.width, shot.height);
    let screen = GetDC(null_mut());
    let bright = dib(screen, w, h);
    let dim = dib(screen, w, h);
    ReleaseDC(null_mut(), screen);
    if bright.1.is_null() || dim.1.is_null() {
        for (dc, bmp, _) in [bright, dim] {
            DeleteObject(bmp);
            DeleteDC(dc);
        }
        return Err("There isn't enough memory to copy the screen.".into());
    }
    let n = (w * h) as usize;
    std::slice::from_raw_parts_mut(bright.2 as *mut u32, n).copy_from_slice(&shot.pixels);
    for (d, &p) in std::slice::from_raw_parts_mut(dim.2 as *mut u32, n).iter_mut().zip(&shot.pixels) {
        // 55% brightness.
        let c = |s: u32| (((p >> s) & 255) * 55 / 100) << s;
        *d = c(16) | c(8) | c(0);
    }
    let old = (SelectObject(bright.0, bright.1), SelectObject(dim.0, dim.1));
    let overlay = Overlay {
        bright: (bright.0, bright.1),
        dim: (dim.0, dim.1),
        start: Cell::new(None),
        now: Cell::new(POINT { x: 0, y: 0 }),
        done: Cell::new(None),
        accent,
        shot,
    };
    let instance = GetModuleHandleW(null());
    let class = WNDCLASSW {
        lpfnWndProc: Some(overlay_proc),
        hInstance: instance,
        lpszClassName: w!("WordpadPlusPlusClip"),
        hCursor: LoadCursorW(null_mut(), IDC_CROSS),
        ..zeroed()
    };
    RegisterClassW(&class);
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        class.lpszClassName,
        w!("Screen Clipping"),
        WS_POPUP,
        overlay.shot.left,
        overlay.shot.top,
        w,
        h,
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    let mut result = Ok(None);
    if !hwnd.is_null() {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &overlay as *const Overlay as isize);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        let mut msg: MSG = zeroed();
        while overlay.done.get().is_none() && IsWindow(hwnd) != 0 {
            let status = GetMessageW(&mut msg, null_mut(), 0, 0);
            if status <= 0 {
                if status == 0 {
                    PostQuitMessage(msg.wParam as _);
                }
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if overlay.done.get() == Some(true) {
            if let Some(r) = overlay.selection() {
                result = overlay.shot.png(r).map(Some);
            }
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
    }
    SelectObject(bright.0, old.0);
    SelectObject(dim.0, old.1);
    for (dc, bmp) in [overlay.bright, overlay.dim] {
        DeleteObject(bmp);
        DeleteDC(dc);
    }
    result
}

impl App {
    /// Screen Clipping: the area chosen goes in as a picture, on the page
    /// in a notebook or at the cursor in a document.
    pub(crate) unsafe fn screen_clipping(&self) -> Result<(), String> {
        let notebook = self.in_notebook().then(|| self.notebook_picture_point());
        let target = self.typing_editor();
        let accent = menu_colors(self.dark.get()).accent;
        let Some(png) = clip(self.hwnd, accent)? else { return Ok(()) };
        self.insert_clipping(target, notebook, png)
    }
    pub(crate) unsafe fn insert_clipping(&self, target: Editor, notebook: Option<POINT>, png: Vec<u8>) -> Result<(), String> {
        let mut pic = crate::pages::picture(png, false)?;
        if let Some(point) = notebook {
            // Three quarters of the page's width on screen.
            let page = self.edit.get();
            let (k, origin) = super::floats::mapping(page);
            let mut r: RECT = zeroed();
            GetClientRect(page.0, &mut r);
            pic.fill_three_quarters(((r.right - origin.x.max(0)) as f64 / k) as i32);
            return self.insert_notebook_picture(page, point, pic);
        }
        // Three quarters of the width the text takes up.
        let e = self.edit.get();
        let mut r: RECT = zeroed();
        e.msg(0xB2, 0, mut_ptr(&mut r) as _); // EM_GETRECT
        let k = GetDpiForWindow(e.0).max(1) as f64 / 1440. * self.zoom.get().max(10) as f64 / 100.;
        pic.fill_three_quarters(((r.right - r.left).max(1) as f64 / k) as i32);
        // In a document it is anchored to the paragraph at the cursor, like
        // Insert picture, so it is kept when the document is saved.
        if IsWindow(target.0) != 0 {
            SetFocus(target.0);
        }
        if e.inside_table() {
            return Err("Place the cursor outside a table to insert the clipping.".into());
        }
        let mut entry = self.objects.borrow().get(e.slot()).cloned().unwrap_or_default();
        if entry.nested.is_some() {
            return Err("Select an ordinary paragraph to insert the clipping.".into());
        }
        entry.images.push(pic);
        self.update_pictures(entry)?;
        self.update();
        Ok(())
    }
}
