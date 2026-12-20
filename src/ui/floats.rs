//! Pictures placed freely on a OneNote page. Rich Edit has no layer above
//! its text, so a notebook page's editor is subclassed: placed pictures are
//! drawn after Rich Edit paints, and pressing one selects it and drags it.
//! Pressing a picture in the text and dragging it takes it out of the text
//! and places it where it is dropped. A page keeps its placed pictures
//! outside Rich Edit and gives them back when the page is saved.
use super::*;
use notebook::NotePage;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};

const SUBCLASS: usize = 7;
const EM_GETRECT: u32 = 0xB2;
const EM_POSFROMCHAR: u32 = 0xD6;
const EM_CHARFROMPOS: u32 = 0xD7;

/// A picture being moved.
pub struct FloatDrag {
    edit: HWND,
    what: Dragged,
    /// The pointer when pressed, and the picture's top left then, in the
    /// editor's client pixels.
    start: POINT,
    origin: POINT,
    now: POINT,
    moving: bool,
}
enum Dragged {
    Placed(usize),
    Inline { offset: usize, slot: i16, index: usize, picture: layout::Picture },
}

/// How a page's twips map to an editor's client pixels: pixels per twip,
/// and the client position of the page's top left.
pub(super) unsafe fn mapping(e: Editor) -> (f64, POINT) {
    let mut r: RECT = zeroed();
    e.msg(EM_GETRECT, 0, mut_ptr(&mut r));
    let mut scroll: POINT = zeroed();
    e.msg(WM_USER + 221, 0, mut_ptr(&mut scroll));
    let (mut num, mut den) = (0u32, 0u32);
    e.msg(WM_USER + 224, mut_ptr(&mut num) as _, mut_ptr(&mut den));
    let zoom = if num > 0 && den > 0 { num as f64 / den as f64 } else { 1. };
    let dpi = GetDpiForWindow(e.0).max(1) as f64;
    (dpi / 1440. * zoom, POINT { x: r.left - scroll.x, y: r.top - scroll.y })
}
unsafe fn picture_rect(e: Editor, pic: &layout::Picture) -> RECT {
    let (k, o) = mapping(e);
    let at = pic.at.unwrap_or_default();
    let (w, h) = pic.display_size();
    let (x, y) = (o.x + (at.0 as f64 * k).round() as i32, o.y + (at.1 as f64 * k).round() as i32);
    RECT { left: x, top: y, right: x + (w as f64 * k).round().max(1.) as i32, bottom: y + (h as f64 * k).round().max(1.) as i32 }
}
fn inside(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}
fn shifted(r: RECT, dx: i32, dy: i32) -> RECT {
    RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy }
}

/// Takes the placed pictures out of a page's paragraphs.
pub fn take_placed(doc: &mut odt::Text) -> Vec<layout::Picture> {
    let mut placed = vec![];
    for b in doc.iter_mut() {
        if let odt::Block::Para(p) = b {
            let before = p.extra.images.len();
            p.extra.images.retain(|pic| {
                if pic.at.is_some() {
                    placed.push(pic.clone());
                    false
                } else {
                    true
                }
            });
            if p.extra.images.len() != before {
                p.extra.placement.inline_at.clear();
            }
        }
    }
    placed
}
/// Gives a page's placed pictures back to its first paragraph.
pub fn give_placed(doc: &mut odt::Text, placed: &[layout::Picture]) {
    if placed.is_empty() {
        return;
    }
    match doc.iter_mut().find_map(|b| match b {
        odt::Block::Para(p) => Some(p),
        _ => None,
    }) {
        Some(p) => p.extra.images.extend(placed.iter().cloned()),
        None => {
            let mut p = odt::Paragraph::default();
            p.extra.images = placed.to_vec();
            doc.insert(0, odt::Block::Para(p));
        }
    }
}

/// Lets a notebook page's editor show and move placed pictures.
pub unsafe fn attach(e: Editor) {
    SetWindowSubclass(e.0, Some(page_proc), SUBCLASS, 0);
}

unsafe extern "system" fn page_proc(h: HWND, msg: u32, w: usize, l: isize, _: usize, _: usize) -> isize {
    if msg == WM_NCDESTROY {
        RemoveWindowSubclass(h, Some(page_proc), SUBCLASS);
        return DefSubclassProc(h, msg, w, l);
    }
    let app = GetWindowLongPtrW(GetParent(h), GWLP_USERDATA) as *const App;
    if app.is_null() {
        return DefSubclassProc(h, msg, w, l);
    }
    let app = &*app;
    let e = Editor(h);
    let point = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
    // A click in the document puts the page tabs back in the sidebar.
    if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN) && app.toc_open.get() {
        app.set_toc(false);
    }
    match msg {
        WM_PAINT => {
            let r = DefSubclassProc(h, msg, w, l);
            app.paint_floats(e);
            return r;
        }
        WM_LBUTTONDOWN if app.press_float(e, point) => return 0,
        WM_LBUTTONDOWN if w & 0x0c == 0 && app.click_paper(e, point) => return 0,
        WM_VSCROLL | WM_HSCROLL | WM_MOUSEWHEEL | EM_LINESCROLL | EM_SCROLLCARET
            | WM_CHAR | WM_KEYDOWN if !app.areas.borrow().is_empty() => {
                if msg == WM_KEYDOWN && app.float_key(e, w as u16) { return 0; }
                let result = DefSubclassProc(h, msg, w, l);
                if app.edit.get().0 == h { app.position_areas(false); }
                return result;
            }
        WM_LBUTTONDBLCLK if app.placed_at(e, point).is_some() => return 0,
        WM_MOUSEMOVE if app.move_float(e, point) => return 0,
        WM_LBUTTONUP if app.release_float(e, point) => return 0,
        WM_CAPTURECHANGED => app.cancel_float(e),
        WM_SETCURSOR => {
            let mut p: POINT = zeroed();
            GetCursorPos(&mut p);
            ScreenToClient(h, &mut p);
            if app.placed_at(e, p).is_some() {
                SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL));
                return 1;
            }
        }
        WM_KEYDOWN if app.float_key(e, w as u16) => return 0,
        _ => {}
    }
    DefSubclassProc(h, msg, w, l)
}

impl App {
    /// The empty click-to-type control disappears when the picker opens.
    /// Measure it now, in the main editor's client coordinates.
    pub(crate) unsafe fn notebook_picture_point(&self) -> POINT {
        let page = self.edit.get();
        let target = self.typing_editor();
        if target.0 != page.0 {
            let mut r: RECT = zeroed();
            GetWindowRect(target.0, &mut r);
            let mut p = POINT { x: r.left, y: r.top };
            if GetWindowTextLengthW(target.0) > 0 {
                p.y = r.bottom + self.px(4);
            }
            ScreenToClient(page.0, &mut p);
            return p;
        }
        let mut end = 0i32;
        page.msg(EM_GETSEL, 0, mut_ptr(&mut end));
        // An opened section starts with its caret at the start of the title.
        // Leave the title and date visible when inserting before the first click.
        if end == 0 && self.vault.borrow().is_none() {
            let body = page.msg(EM_LINEINDEX, 2, 0);
            if body > 0 { end = body as i32; }
        }
        let mut p: POINT = zeroed();
        page.msg(EM_POSFROMCHAR, mut_ptr(&mut p) as _, end as _);
        if let Some(i) = self.float_selected.get() {
            if let Some(pic) = self.placed(page).get(i) {
                let r = picture_rect(page, pic);
                p = POINT { x: r.right + self.px(8), y: r.top };
            }
        }
        p
    }

    pub(crate) unsafe fn insert_notebook_picture(
        &self, page: Editor, point: POINT, mut pic: layout::Picture,
    ) -> files::Result<()> {
        if self.edit.get().0 != page.0 || !self.in_notebook() {
            return Err("The notebook page has changed.".into());
        }
        let (k, origin) = mapping(page);
        let mut r: RECT = zeroed();
        GetClientRect(page.0, &mut r);
        let fit = |p: i32, start: i32, edge: i32, size: i32| {
            let limit = (edge - (size as f64 * k).ceil() as i32 - 2).max(0);
            ((p.clamp(0, limit) - start).max(0) as f64 / k).round() as i32
        };
        let (w, h) = pic.display_size();
        pic.at = Some((fit(point.x, origin.x, r.right, w), fit(point.y, origin.y, r.bottom, h)));
        pic.right = false;
        let selected = self.with_page(page, |p| {
            p.float_redo.clear();
            p.float_undo.push((p.floats.clone(), None));
            p.floats.push(pic);
            p.floats.len() - 1
        }).ok_or_else(|| "Could not find the notebook page.".to_string())?;
        SetFocus(page.0);
        self.select_float(page, Some(selected));
        self.picture_changed(page);
        Ok(())
    }

    unsafe fn picture_changed(&self, page: Editor) {
        page.msg(EM_SETMODIFY, 1, 0);
        InvalidateRect(page.0, null(), 0);
        self.schedule_draft();
        self.update();
    }

    pub(crate) unsafe fn edit_placed_picture(&self, id: u16) -> bool {
        let Some(i) = self.float_selected.get() else { return false };
        let e = self.edit.get();
        let changed = self.with_page(e, |page| {
            if i >= page.floats.len() { return false; }
            page.float_redo.clear();
            page.float_undo.push((page.floats.clone(), None));
            if id == REMOVE_PIC {
                page.floats.remove(i);
            } else {
                let pic = &mut page.floats[i];
                let scale = |v: i32| if id == GROW_PIC {
                    v.saturating_mul(5) / 4
                } else { v.saturating_mul(4) / 5 };
                pic.width = scale(pic.width).clamp(60, 31000);
                pic.height = scale(pic.height).clamp(60, 31000);
            }
            true
        });
        if changed != Some(true) { return false; }
        if id == REMOVE_PIC { self.select_float(e, None); }
        self.picture_changed(e);
        true
    }

    /// The page whose editor this is.
    fn with_page<R>(&self, e: Editor, f: impl FnOnce(&mut NotePage) -> R) -> Option<R> {
        let mut sections = self.notebook.borrow_mut();
        let page = sections
            .iter_mut()
            .flat_map(|s| s.pages.iter_mut())
            .find(|p| p.editor.is_some_and(|x| x.0 == e.0))?;
        Some(f(page))
    }
    fn placed(&self, e: Editor) -> Vec<layout::Picture> {
        self.with_page(e, |p| p.floats.clone()).unwrap_or_default()
    }
    /// The placed picture under a point, topmost first.
    unsafe fn placed_at(&self, e: Editor, p: POINT) -> Option<usize> {
        let placed = self.placed(e);
        (0..placed.len()).rev().find(|&i| inside(&picture_rect(e, &placed[i]), p))
    }
    unsafe fn paint_floats(&self, e: Editor) {
        let placed = self.placed(e);
        let drag = self.float_drag.borrow();
        let drag = drag.as_ref().filter(|d| d.edit == e.0 && d.moving);
        if placed.is_empty() && drag.is_none() {
            return;
        }
        let dc = GetDC(e.0);
        HideCaret(e.0);
        let accent = if self.dark.get() { 0x76caff } else { 0x71a7ff };
        let frame = |r: &RECT, color: u32| {
            let pen = CreatePen(PS_SOLID, 2, color);
            let old_pen = SelectObject(dc, pen);
            let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
            Rectangle(dc, r.left - 2, r.top - 2, r.right + 2, r.bottom + 2);
            SelectObject(dc, old_brush);
            SelectObject(dc, old_pen);
            DeleteObject(pen);
        };
        // COLORREF is blue, green, red.
        let bgr = |c: u32| ((c & 0xff) << 16) | (c & 0xff00) | (c >> 16);
        for (i, pic) in placed.iter().enumerate() {
            let mut r = picture_rect(e, pic);
            if let Some(d) = drag.filter(|d| matches!(d.what, Dragged::Placed(j) if j == i)) {
                r = shifted(r, d.now.x - d.start.x, d.now.y - d.start.y);
            }
            let _ = pages::draw_picture(dc, &pic.data, r.left, r.top, r.right - r.left, r.bottom - r.top);
            if self.float_selected.get() == Some(i) {
                frame(&r, bgr(accent));
            }
        }
        // A picture dragged out of the text follows the pointer.
        if let Some(d) = drag {
            if let Dragged::Inline { picture, .. } = &d.what {
                let (k, _) = mapping(e);
                let (w, h) = picture.display_size();
                let x = d.origin.x + d.now.x - d.start.x;
                let y = d.origin.y + d.now.y - d.start.y;
                let (w, h) = ((w as f64 * k).round() as i32, (h as f64 * k).round() as i32);
                let _ = pages::draw_picture(dc, &picture.data, x, y, w, h);
                frame(&RECT { left: x, top: y, right: x + w, bottom: y + h }, bgr(accent));
            }
        }
        ShowCaret(e.0);
        ReleaseDC(e.0, dc);
    }
    unsafe fn select_float(&self, e: Editor, i: Option<usize>) {
        if self.float_selected.replace(i) != i {
            InvalidateRect(e.0, null(), 0);
        }
    }
    /// A press on a placed picture selects it and starts moving it. On a
    /// picture at the start of a paragraph it selects that picture and
    /// starts dragging it out of the text.
    unsafe fn press_float(&self, e: Editor, p: POINT) -> bool {
        if let Some(i) = self.placed_at(e, p) {
            let r = picture_rect(e, &self.placed(e)[i]);
            self.select_float(e, Some(i));
            SetFocus(e.0);
            self.float_drag.replace(Some(FloatDrag {
                edit: e.0,
                what: Dragged::Placed(i),
                start: p,
                origin: POINT { x: r.left, y: r.top },
                now: p,
                moving: false,
            }));
            SetCapture(e.0);
            return true;
        }
        self.select_float(e, None);
        let Some((offset, slot, index, picture, r)) = self.picture_in_text(e, p) else {
            return false;
        };
        SetFocus(e.0);
        e.msg(EM_SETSEL, offset, (offset + 1) as _);
        self.float_drag.replace(Some(FloatDrag {
            edit: e.0,
            what: Dragged::Inline { offset, slot, index, picture },
            start: p,
            origin: POINT { x: r.left, y: r.top },
            now: p,
            moving: false,
        }));
        SetCapture(e.0);
        true
    }
    /// The picture in the text under a point, if it starts its paragraph:
    /// its offset, its paragraph's layout slot, its index there, the picture
    /// and where it is drawn.
    unsafe fn picture_in_text(&self, e: Editor, p: POINT) -> Option<(usize, i16, usize, layout::Picture, RECT)> {
        if e.0 != self.edit.get().0 {
            return None;
        }
        let pl = POINTL { x: p.x, y: p.y };
        let at = e.msg(EM_CHARFROMPOS, 0, ptr(&pl)).max(0) as usize;
        let raw = e.raw_text().ok()?;
        for c in [at, at.saturating_sub(1)] {
            if raw.get(c) != Some(&0xfffc) {
                continue;
            }
            let start = raw[..c].iter().rposition(|v| *v == 13).map_or(0, |n| n + 1);
            let index = c - start;
            if raw[start..c].iter().any(|v| *v != 0xfffc) {
                continue;
            }
            let mut selection = edit::Range::default();
            e.msg(WM_USER + 52, 0, mut_ptr(&mut selection));
            e.msg(EM_SETSEL, c, c as _);
            let slot = e.slot();
            e.msg(EM_SETSEL, selection.start as _, selection.end as _);
            let picture = self.objects.borrow().get(slot)?.images.get(index)?.clone();
            let mut top = POINTL { x: 0, y: 0 };
            e.msg(EM_POSFROMCHAR, mut_ptr(&mut top) as _, c as _);
            let (k, _) = mapping(e);
            let (w, h) = picture.display_size();
            let r = RECT {
                left: top.x,
                top: top.y,
                right: top.x + (w as f64 * k).round() as i32,
                bottom: top.y + (h as f64 * k).round() as i32,
            };
            if inside(&r, p) {
                return Some((c, slot, index, picture, r));
            }
        }
        None
    }
    unsafe fn move_float(&self, e: Editor, p: POINT) -> bool {
        let mut drag = self.float_drag.borrow_mut();
        let Some(d) = drag.as_mut().filter(|d| d.edit == e.0) else { return false };
        let (dx, dy) = (p.x - d.start.x, p.y - d.start.y);
        if !d.moving && dx * dx + dy * dy < 16 {
            return true;
        }
        d.moving = true;
        d.now = p;
        drop(drag);
        InvalidateRect(e.0, null(), 0);
        true
    }
    unsafe fn release_float(&self, e: Editor, p: POINT) -> bool {
        let Some(d) = self.float_drag.take().filter(|d| d.edit == e.0) else { return false };
        ReleaseCapture();
        if !d.moving {
            return true;
        }
        let (k, o) = mapping(e);
        let x = d.origin.x + p.x - d.start.x - o.x;
        let y = d.origin.y + p.y - d.start.y - o.y;
        let at = (((x as f64) / k).round().max(0.) as i32, ((y as f64) / k).round().max(0.) as i32);
        match d.what {
            Dragged::Placed(i) => {
                self.with_page(e, |page| {
                    page.float_redo.clear();
                    page.float_undo.push((page.floats.clone(), None));
                    if let Some(pic) = page.floats.get_mut(i) {
                        pic.at = Some(at);
                    }
                });
                self.select_float(e, Some(i));
            }
            Dragged::Inline { offset, slot, index, mut picture } => {
                // Take the picture out of its paragraph, as one step to undo.
                let Some(mut entry) = self.objects.borrow().get(slot).cloned() else { return true };
                let before = entry.clone();
                if index < entry.images.len() {
                    entry.images.remove(index);
                }
                entry.placement.inline_at.clear();
                e.msg(EM_SETSEL, offset, offset as _);
                self.float_editing.set(true);
                let taken = self.update_pictures(entry);
                self.float_editing.set(false);
                if let Err(err) = taken {
                    self.message(&err, MB_ICONERROR);
                    InvalidateRect(e.0, null(), 0);
                    return true;
                }
                picture.at = Some(at);
                picture.right = false;
                let i = self.with_page(e, |page| {
                    page.float_redo.clear();
                    page.float_undo.push((page.floats.clone(), Some((offset, before))));
                    page.floats.push(picture);
                    page.floats.len() - 1
                });
                self.float_selected.set(i);
            }
        }
        self.picture_changed(e);
        true
    }
    unsafe fn cancel_float(&self, e: Editor) {
        if self.float_drag.borrow().as_ref().is_some_and(|d| d.edit == e.0 && GetCapture() != e.0) {
            self.float_drag.take();
            InvalidateRect(e.0, null(), 0);
        }
    }
    /// Delete or Backspace removes the selected placed picture; Escape lets
    /// it go, and so does any other key, which then works on the text.
    unsafe fn float_key(&self, e: Editor, key: u16) -> bool {
        if self.float_selected.get().is_none() { return false; }
        match key {
            VK_DELETE | VK_BACK => self.edit_placed_picture(REMOVE_PIC),
            VK_ESCAPE => {
                self.select_float(e, None);
                true
            }
            // Holding a modifier keeps the picture chosen.
            VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN => false,
            // Any other key lets the picture go and works on the text.
            _ => {
                self.select_float(e, None);
                false
            }
        }
    }
    /// Exchange the current pictures and, for inline drags, the source
    /// paragraph with the snapshot on the appropriate history stack.
    pub unsafe fn picture_history(&self, redo: bool) -> bool {
        let e = self.edit.get();
        let Some(Some((floats, text))) = self.with_page(e, |page| {
            if redo { page.float_redo.pop() } else { page.float_undo.pop() }
        }) else {
            return false;
        };
        let mut inverse = None;
        if let Some((offset, entry)) = &text {
            e.msg(EM_SETSEL, *offset, *offset as _);
            inverse = Some((*offset, self.objects.borrow().get(e.slot()).cloned().unwrap_or_default()));
            self.float_editing.set(true);
            let restored = self.update_pictures(entry.clone());
            self.float_editing.set(false);
            if let Err(err) = restored {
                self.with_page(e, |page| {
                    let stack = if redo { &mut page.float_redo } else { &mut page.float_undo };
                    stack.push((floats, text));
                });
                self.message(&err, MB_ICONERROR);
                return true;
            }
        }
        self.with_page(e, |page| {
            let old = std::mem::replace(&mut page.floats, floats);
            let stack = if redo { &mut page.float_undo } else { &mut page.float_redo };
            stack.push((old, inverse));
        });
        self.float_selected.set(None);
        self.picture_changed(e);
        true
    }
    /// Typing ends what undo can take back of the placed pictures.
    pub fn text_changed(&self) {
        if self.float_editing.get() {
            return;
        }
        let shown = self.edit.get().0;
        if let Some(page) = self
            .notebook
            .borrow_mut()
            .iter_mut()
            .flat_map(|s| s.pages.iter_mut())
            .find(|p| p.editor.is_some_and(|x| x.0 == shown))
        {
            page.float_undo.clear();
            page.float_redo.clear();
        }
    }
    /// Forgets the selection and any drag when another page is shown.
    pub fn reset_floats(&self) {
        self.float_selected.set(None);
        self.float_drag.take();
    }
}

#[cfg(test)]
#[test]
fn notebook_image_at_click() {
    let _desktop = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        OleInitialize(null());
        LoadLibraryW(w!("Msftedit.dll"));
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: w!("WordpadPlusPlusImageTest"),
            ..zeroed()
        };
        RegisterClassW(&class);
        let h = CreateWindowExW(0, class.lpszClassName, null(), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            0, 0, 1200, 780, null_mut(), null_mut(), instance, null());
        let mut app = App::create(h).unwrap();
        let dir = tempfile::tempdir().unwrap();
        app.autosave = autosave::AutoSave::at(Some(dir.path().to_path_buf()));
        SetWindowLongPtrW(h, GWLP_USERDATA, ptr(&*app));
        let mut sections = onenote::new_notebook();
        let original_date = Some(1_644_321_234);
        if let odt::Block::Para(p) = &mut sections[0].pages[0].blocks[0] {
            p.extra.note_created = original_date;
        }
        sections[0].pages.push(onenote::blank_page("Other"));
        app.install_notebook(None, sections, None, (0, 0));
        app.dark.set(true);
        app.zoom.set(125);
        app.layout();
        let e = app.edit.get();
        let before = e.visible_text().unwrap();
        let mut image = tiny_skia::Pixmap::new(90, 60).unwrap();
        image.fill(tiny_skia::Color::from_rgba8(22, 95, 230, 255));
        let bytes = image.encode_png().unwrap();
        let pic = pages::picture(bytes.clone(), true).unwrap();
        let click = (200 << 16) | 335;
        e.msg(WM_LBUTTONDOWN, 1, click);
        e.msg(WM_LBUTTONUP, 0, click);
        assert_ne!(app.typing_editor().0, e.0);
        let point = app.notebook_picture_point();
        assert!((point.x - 335).abs() <= 1 && (point.y - 200).abs() <= 1);
        SetFocus(e.0); // The modal picker takes focus.
        assert!(!app.dirty());
        app.insert_notebook_picture(e, point, pic.clone()).unwrap();
        assert!(app.dirty());
        let placed = app.placed(e);
        assert_eq!(placed.len(), 1);
        let r = picture_rect(e, &placed[0]);
        assert!((r.left - 335).abs() <= 1 && (r.top - 200).abs() <= 1);
        assert_eq!(e.visible_text().unwrap(), before);
        app.command(GROW_PIC);
        assert!(app.placed(e)[0].width > pic.width);
        app.command(REMOVE_PIC);
        assert!(app.placed(e).is_empty());
        app.command(UNDO);
        assert_eq!(app.placed(e).len(), 1);
        app.command(UNDO);
        assert_eq!(app.placed(e)[0].width, pic.width);
        app.command(UNDO);
        assert!(app.placed(e).is_empty());
        app.insert_notebook_picture(e, point, pic).unwrap();
        app.show_page(0, 1);
        assert!(app.placed(app.edit.get()).is_empty());
        app.show_page(0, 0);
        assert_eq!(app.placed(e).len(), 1);
        let Content::Document(pdf) = app.capture_notebook("pdf").unwrap() else { panic!() };
        assert!(pdf.iter().any(|b| matches!(b, odt::Block::Para(p) if !p.extra.images.is_empty())));
        let sections = app.capture_sections().unwrap();
        for ext in ["one", "onepkg", "onetoc2"] {
            let path = onenote_write::save_as(&dir.path().join(format!("placed-{ext}.{ext}")), ext, &sections).unwrap();
            let back = onenote::open(&path).unwrap().unwrap();
            let odt::Block::Para(heading) = &back[0].pages[0].blocks[0] else { panic!() };
            assert_eq!(heading.extra.note_created, original_date, "{ext}");
            app.install_notebook(Some(path), back, None, (0, 0));
            let pictures = app.placed(app.edit.get());
            assert_eq!(pictures.len(), 1, "{ext}");
            assert_eq!(pictures[0].at, placed[0].at);
            assert!(pictures[0].data.as_ref() == bytes.as_slice());
            assert!(!app.dirty());
        }
        DestroyWindow(h);
        OleUninitialize();
    }
}
