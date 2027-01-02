//! A transparent scroll track in the page's right margin. All movement is
//! delegated to Rich Edit, so the selection and the undo stack stay intact.
use super::*;
const REPEAT: usize = 4;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Up,
    Down,
    PageUp,
    PageDown,
    Thumb,
}
#[derive(Clone, Copy)]
pub struct Drag {
    part: Part,
    grab: i32,
    travel: i32,
    range: i32,
}
struct Track {
    top: i32,
    bottom: i32,
    thumb: i32,
    size: i32,
    range: i32,
}
impl Track {
    fn new(top: i32, height: i32, button: i32, lines: i32, visible: i32, first: i32) -> Self {
        let track = (height - 2 * button).max(1);
        let page = visible.clamp(1, lines.max(1));
        let size = ((track as i64 * page as i64 / lines.max(1) as i64) as i32)
            .clamp(button.min(track), track);
        let range = (lines - page).max(0);
        let top = top + button;
        let thumb =
            top + (((track - size) as i64 * first.min(range) as i64) / range.max(1) as i64) as i32;
        Self {
            top,
            bottom: top + track,
            thumb,
            size,
            range,
        }
    }
    fn part(&self, y: i32) -> Part {
        if y < self.top {
            Part::Up
        } else if y >= self.bottom {
            Part::Down
        } else if y < self.thumb {
            Part::PageUp
        } else if y >= self.thumb + self.size {
            Part::PageDown
        } else {
            Part::Thumb
        }
    }
}
/// A finger on the track.
#[derive(Clone, Copy)]
pub struct Contact {
    id: u32,
    y: i32,
    grab: i32,
    moved: bool,
}
impl App {
    /// How much of the page's right side the track has, shown or not: more
    /// where a finger can use it. The outermost 5 still resize the window.
    pub(super) fn track_width(&self) -> i32 {
        if self.touch_screen { 48 } else { 18 }
    }
    pub(super) fn track_visible(&self) -> bool {
        self.scrollbar.get() || self.track_hover.get() || self.drag.get().is_some() || self.touch_track.get().is_some()
    }
    /// The pages of a PDF are a window of their own, over the track.
    pub(super) unsafe fn redraw_track(&self) {
        self.redraw();
        if let Some(p) = self.pdf() {
            InvalidateRect(p.pages, null(), 0);
        }
    }
    /// Takes what a finger does on the track; false for anything else.
    pub(super) unsafe fn track_pointer(&self, msg: u32, w: usize, l: isize) -> bool {
        let id = w as u16 as u32;
        if msg == WM_POINTERDOWN {
            let mut kind = 0;
            if windows_sys::Win32::UI::Input::Pointer::GetPointerType(id, &mut kind) == 0
                || kind != PT_TOUCH
            {
                return false;
            }
        }
        let mut pt = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
        ScreenToClient(self.hwnd, &mut pt);
        let cancel = msg == WM_POINTERCAPTURECHANGED
            || (w >> 16) as u32 & POINTER_MESSAGE_FLAG_CANCELED != 0;
        self.touch_scroll(id, pt, msg, cancel)
    }
    /// A tap turns the page, and a finger that moves goes through the whole
    /// document, wherever in the track it started. All it does comes here,
    /// also when it leaves the track.
    pub(super) unsafe fn touch_scroll(&self, id: u32, pt: POINT, msg: u32, cancel: bool) -> bool {
        if msg == WM_POINTERDOWN && !cancel {
            if self.touch_track.get().is_some() || self.drag.get().is_some()
                || !self.on_track(pt) || self.job.borrow().is_some()
            {
                return false;
            }
            let t = self.track();
            if t.range == 0 {
                return true;
            }
            let grab = if t.part(pt.y) == Part::Thumb { pt.y - t.thumb } else { t.size / 2 };
            self.touch_track.set(Some(Contact { id, y: pt.y, grab, moved: false }));
            self.redraw_track();
            return true;
        }
        let Some(mut c) = self.touch_track.get().filter(|c| c.id == id) else {
            return false;
        };
        if cancel || self.job.borrow().is_some() {
            self.touch_track.set(None);
            self.redraw_track();
            return true;
        }
        c.moved |= (pt.y - c.y).abs() >= self.px(6);
        self.touch_track.set((msg != WM_POINTERUP).then_some(c));
        let t = self.track();
        if c.moved {
            self.scroll_to(pt.y - t.top - c.grab, t.bottom - t.top - t.size, t.range);
        } else if msg == WM_POINTERUP && self.on_track(pt) {
            self.scroll_step(t.part(c.y));
        }
        self.redraw_track();
        true
    }
    unsafe fn track(&self) -> Track {
        if let Some(p) = self.pdf() {
            let (top, height) = self.track_bounds();
            let (all, room, at) = p.reach();
            return Track::new(top, height, self.px(16), all, room, at);
        }
        let e = self.edit.get();
        let mut r = zeroed();
        GetClientRect(e.0, &mut r);
        let point = POINT {
            x: 2,
            y: (r.bottom - 1).max(0),
        };
        let char_at_bottom = e.msg(WM_USER + 39, 0, ptr(&point));
        let last = e.msg(WM_USER + 54, 0, char_at_bottom) as i32;
        let first = e.msg(EM_GETFIRSTVISIBLELINE, 0, 0) as i32;
        let lines = e.msg(EM_GETLINECOUNT, 0, 0) as i32;
        let (top, height) = self.track_bounds();
        let visible = if last >= first {
            last - first + 1
        } else {
            (r.bottom / self.px(19)).max(1)
        };
        Track::new(top, height, self.px(16), lines, visible, first)
    }
    pub(super) unsafe fn scroll_thumb(&self) -> (i32, i32, bool) {
        let t = self.track();
        (t.thumb * 96 / self.dpi, t.size * 96 / self.dpi, t.range > 0)
    }
    unsafe fn scroll_step(&self, part: Part) {
        if let Some(p) = self.pdf() {
            let (_, room, at) = p.reach();
            return p.scroll_to(at + match part {
                Part::Up => -self.px(48),
                Part::Down => self.px(48),
                Part::PageUp => -room * 9 / 10,
                Part::PageDown => room * 9 / 10,
                Part::Thumb => 0,
            });
        }
        let e = self.edit.get();
        match part {
            Part::Up | Part::Down => {
                e.msg(EM_LINESCROLL, 0, if part == Part::Up { -1 } else { 1 });
            }
            Part::PageUp | Part::PageDown => {
                e.msg(
                    WM_VSCROLL,
                    if part == Part::PageUp {
                        SB_PAGEUP
                    } else {
                        SB_PAGEDOWN
                    } as usize,
                    0,
                );
            }
            Part::Thumb => {}
        }
    }
    unsafe fn scroll_to(&self, offset: i32, travel: i32, range: i32) {
        if travel <= 0 {
            return;
        }
        if let Some(p) = self.pdf() {
            return p.scroll_to((offset.clamp(0, travel) as i64 * range as i64 / travel as i64) as i32);
        }
        let e = self.edit.get();
        // Let Rich Edit include any partial final line when dragging to the end.
        if offset >= travel {
            e.msg(WM_VSCROLL, SB_BOTTOM as usize, 0);
            return;
        }
        let target = (offset.max(0) as i64 * range as i64 / travel as i64) as isize;
        let first = e.msg(EM_GETFIRSTVISIBLELINE, 0, 0);
        e.msg(EM_LINESCROLL, 0, target - first);
    }
    pub unsafe fn scroll_command(&self, id: u16, y: i32) {
        match id {
            SCROLL_HERE => {
                let t = self.track();
                self.scroll_to(y - t.top - t.size / 2, t.bottom - t.top - t.size, t.range);
            }
            SCROLL_TOP | SCROLL_BOTTOM if self.pdf().is_some() => {
                if let Some(p) = self.pdf() {
                    p.scroll_to(if id == SCROLL_TOP { 0 } else { i32::MAX });
                }
            }
            SCROLL_TOP | SCROLL_BOTTOM => {
                self.edit.get().msg(
                    WM_VSCROLL,
                    if id == SCROLL_TOP { SB_TOP } else { SB_BOTTOM } as _,
                    0,
                );
            }
            PAGE_UP => self.scroll_step(Part::PageUp),
            PAGE_DOWN => self.scroll_step(Part::PageDown),
            LINE_UP => self.scroll_step(Part::Up),
            LINE_DOWN => self.scroll_step(Part::Down),
            _ => {}
        }
    }
    pub unsafe fn begin_scroll(&self, pt: POINT) -> bool {
        if !self.on_track(pt) || self.job.borrow().is_some() {
            return false;
        }
        let track = self.track();
        if track.range == 0 {
            return true;
        }
        let part = track.part(pt.y);
        if GetKeyState(VK_SHIFT as i32) < 0 && matches!(part, Part::PageUp | Part::PageDown) {
            self.scroll_command(SCROLL_HERE, pt.y);
            return true;
        }
        SetCapture(self.hwnd);
        self.redraw_track();
        self.drag.set(Some(Drag {
            part,
            grab: pt.y - track.thumb,
            travel: track.bottom - track.top - track.size,
            range: track.range,
        }));
        if part != Part::Thumb {
            self.scroll_step(part);
            SetTimer(self.hwnd, REPEAT, 380, None);
        }
        true
    }
    pub unsafe fn move_scroll(&self, y: i32) {
        if let Some(d) = self.drag.get() {
            if d.part == Part::Thumb && d.travel > 0 {
                self.scroll_to(y - self.track().top - d.grab, d.travel, d.range);
            }
        }
    }
    pub unsafe fn repeat_scroll(&self) {
        if let Some(d) = self.drag.get() {
            let mut pt = zeroed();
            GetCursorPos(&mut pt);
            ScreenToClient(self.hwnd, &mut pt);
            if d.part != Part::Thumb && self.on_track(pt) && self.track().part(pt.y) == d.part {
                self.scroll_step(d.part);
            }
            SetTimer(self.hwnd, REPEAT, 60, None);
        }
    }
    pub unsafe fn end_scroll(&self) {
        self.drag.set(None);
        self.redraw_track();
        KillTimer(self.hwnd, REPEAT);
        if GetCapture() == self.hwnd {
            ReleaseCapture();
        }
    }
}
