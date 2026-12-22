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
impl App {
    unsafe fn track(&self) -> Track {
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
        KillTimer(self.hwnd, REPEAT);
        if GetCapture() == self.hwnd {
            ReleaseCapture();
        }
    }
}
#[test]
fn track_regions() {
    let t = Track::new(140, 632, 16, 200, 40, 80);
    assert_eq!((t.thumb, t.size), (396, 120));
    for (y, p) in [
        (145, Part::Up),
        (200, Part::PageUp),
        (400, Part::Thumb),
        (620, Part::PageDown),
        (770, Part::Down),
    ] {
        assert_eq!(t.part(y), p);
    }
    assert_eq!(Track::new(0, 100, 16, 1, 1, 0).range, 0);
}

#[cfg(test)]
pub(crate) unsafe fn with_editor(f: impl FnOnce(&App)) {
    with_test_editor(|app| f(app))
}
/// A hidden window for tests to build an application in, with Rich Edit
/// loaded. Callers hold DESKTOP_TEST.
#[cfg(test)]
pub(crate) unsafe fn test_host(width: i32, height: i32) -> HWND {
    OleInitialize(null());
    LoadLibraryW(w!("Msftedit.dll"));
    CreateWindowExW(0, w!("STATIC"), null(), WS_POPUP, 0, 0, width, height, null_mut(), null_mut(), GetModuleHandleW(null()), null())
}
#[cfg(test)]
pub(crate) unsafe fn with_test_editor(f: impl FnOnce(&mut App)) {
    let _guard = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let h = test_host(816, 640);
    let mut app = App::create(h).unwrap();
    app.layout();
    f(&mut app);
    DestroyWindow(h);
    DeleteObject(app.small_font);
    OleUninitialize();
}
#[test]
fn click_drag_and_release() {
    unsafe {
        with_editor(|app| {
            let e = app.edit.get();
            SetWindowTextW(e.0, wide(&"testing scroll\r\n".repeat(250)).as_ptr());
            e.msg(EM_SETSEL, 1, 5);
            let (top, height) = app.track_bounds();
            let mut r = zeroed();
            GetClientRect(app.hwnd, &mut r);
            let point = |y| POINT {
                x: r.right - app.px(10),
                y,
            };
            let first = || e.msg(EM_GETFIRSTVISIBLELINE, 0, 0);
            assert!(!app.begin_scroll(POINT {
                x: r.right / 2,
                y: top + 10
            }));
            assert_eq!(first(), 0);
            assert!(!app.begin_scroll(point(top + height - 8)));
            app.command(SHOW_SCROLL);
            assert!(app.begin_scroll(point(top + height - 8)));
            app.end_scroll();
            assert_eq!(first(), 1);
            app.begin_scroll(point(top + 8));
            app.end_scroll();
            assert_eq!(first(), 0);
            let old_thumb = app.scroll_thumb();
            assert!(old_thumb.2);
            app.begin_scroll(point(top + height * 3 / 4));
            app.end_scroll();
            assert!(first() > 1, "page down didn't move");
            assert!(app.scroll_thumb().0 > old_thumb.0);
            app.begin_scroll(point(top + app.px(17)));
            app.end_scroll();
            assert_eq!(first(), 0);
            let t = app.track();
            app.begin_scroll(point(t.thumb + t.size / 2));
            app.move_scroll(top + height / 2);
            assert!((94..=140).contains(&first()), "halfway at {}", first());
            app.move_scroll(top + height + 50);
            assert!(first() > 195);
            let bottom = first();
            app.move_scroll(top - 50);
            app.end_scroll();
            assert_eq!(first(), 0);
            app.scroll_command(SCROLL_HERE, top + height / 2);
            assert!((94..=140).contains(&first()));
            app.scroll_command(SCROLL_BOTTOM, 0);
            assert_eq!(first(), bottom);
            app.scroll_command(SCROLL_TOP, 0);
            assert_eq!(first(), 0);
            assert_eq!(e.msg(EM_GETSEL, 0, 0), 5 << 16 | 1);
            assert!(app.drag.get().is_none());
        })
    }
}
#[test]
fn formatting_and_view_workflow() {
    unsafe {
        with_editor(|app| {
            let e = app.edit.get();
            assert!(!tools::has_objects(e));
            assert_eq!(app.ink.get(), Some(0));
            assert_eq!(app.marker.get(), Some(0));
            assert!(!app.scrollbar.get());
            app.command(SHOW_SCROLL);
            assert!(app.scrollbar.get());
            SetWindowTextW(e.0, wide("Title\r\nBody").as_ptr());
            e.msg(EM_SETSEL, 2, 2);
            app.command(HEADING_FIRST + 1);
            e.msg(EM_SETSEL, 0, 5);
            assert!(e.format().active(edit::BOLD));
            assert_eq!(e.format().height, 480);
            e.msg(EM_SETSEL, 6, 10);
            assert!(!e.format().active(edit::BOLD));
            e.msg(EM_SETSEL, 0, 5);
            e.paint_color(true, 0xffff00);
            e.toggle(edit::ITALIC);
            app.command(CLEAR_FORMAT);
            assert!(!e.format().active(edit::ITALIC));
            assert_eq!(e.format().height, 240);
            assert!(!e.format().active(edit::BOLD));
            assert!(tools::dates().iter().all(|v| !v.is_empty()));
            SetWindowTextW(e.0, wide("one two one").as_ptr());
            assert_eq!(e.replace_all("one", "one more"), 2);
            assert_eq!(window_text(e.0), "one more two one more");
            app.command(ALL);
            app.command(GROW);
            assert_eq!(e.format().height, 260);
            app.command(SHRINK);
            assert_eq!(e.format().height, 240);
            app.command(SUPER);
            assert!(e.format().active(edit::SUPERSCRIPT));
            app.command(SUB);
            assert!(e.format().active(edit::SUBSCRIPT));
            assert!(!e.format().active(edit::SUPERSCRIPT));
            app.command(LINE_150);
            app.command(AFTER);
            app.command(LIST_NONE + 2);
            assert_eq!(e.para().numbering, 2);
            assert_eq!(e.para().spacing_id(), LINE_150);
            assert_eq!(e.para().after, 200);
            let Content::Document(doc) = app.capture("docx").unwrap() else {
                panic!()
            };
            for other in [
                docx::decode(&docx::encode(&doc).unwrap()).unwrap(),
                odt::decode(&odt::encode(&doc).unwrap()).unwrap(),
            ] {
                let odt::Block::Para(p) = &other[0] else {
                    panic!()
                };
                assert_eq!(p.layout.list, 2);
                assert_eq!(p.runs[0].0.effects & edit::SUBSCRIPT, edit::SUBSCRIPT);
            }
            app.set_color(false, Some(0x1155cc));
            app.set_color(true, Some(0xaaffcc));
            assert_eq!(e.format().color, rgb(0x1155cc));
            assert_eq!(e.format().back, rgb(0xaaffcc));
            app.command(AUTO_COLOR);
            app.command(CLEAR_MARK);
            assert!(app.marker.get().is_none() && app.ink.get().is_none());
            app.command(FOLD);
            assert!(app.folded.get());
            app.command(CM);
            assert!(app.ruler.get());
            assert!(!app.status.get());
            app.command(STATUS);
            assert!(app.status.get());
            app.command(STATUS);
            assert!(!app.status.get());
            SetWindowTextW(e.0, wide(&"some text ".repeat(100)).as_ptr());
            app.command(NOWRAP);
            assert_eq!(e.msg(EM_GETLINECOUNT, 0, 0), 1);
            app.command(WINDOW_WRAP);
            assert!(e.msg(EM_GETLINECOUNT, 0, 0) > 1);
            app.command(FOLD);
            assert!(!app.folded.get());
        })
    }
}
