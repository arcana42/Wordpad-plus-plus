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
unsafe fn mapping(e: Editor) -> (f64, POINT) {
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
                    page.float_undo.push((page.floats.clone(), Some((offset, before))));
                    page.floats.push(picture);
                    page.floats.len() - 1
                });
                self.float_selected.set(i);
            }
        }
        e.msg(EM_SETMODIFY, 1, 0);
        InvalidateRect(e.0, null(), 0);
        self.update();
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
        let Some(i) = self.float_selected.get() else { return false };
        match key {
            VK_DELETE | VK_BACK => {
                self.with_page(e, |page| {
                    if i < page.floats.len() {
                        page.float_undo.push((page.floats.clone(), None));
                        page.floats.remove(i);
                    }
                });
                self.select_float(e, None);
                e.msg(EM_SETMODIFY, 1, 0);
                InvalidateRect(e.0, null(), 0);
                self.update();
                true
            }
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
    /// Undoes the last change to the shown page's placed pictures, if it
    /// came after any typing.
    pub unsafe fn undo_float(&self) -> bool {
        let e = self.edit.get();
        let Some(Some(text)) = self.with_page(e, |page| {
            let (floats, text) = page.float_undo.pop()?;
            page.floats = floats;
            Some(text)
        }) else {
            return false;
        };
        // A picture taken out of the text goes back into its paragraph.
        if let Some((offset, entry)) = text {
            e.msg(EM_SETSEL, offset, offset as _);
            self.float_editing.set(true);
            let restored = self.update_pictures(entry);
            self.float_editing.set(false);
            if let Err(err) = restored {
                self.message(&err, MB_ICONERROR);
            }
        }
        self.float_selected.set(None);
        InvalidateRect(e.0, null(), 0);
        self.update();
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
        }
    }
    /// Forgets the selection and any drag when another page is shown.
    pub fn reset_floats(&self) {
        self.float_selected.set(None);
        self.float_drag.take();
    }
}
