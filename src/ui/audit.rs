//! Windows integration tests. Exercise the real editor with temporary drafts.
//! Use menu IDs instead of desktop input for the native TrackPopupMenu loop.
use super::*;
mod controls;
mod editing;
mod files_ui;
mod modals;
mod more;
thread_local! {
    static SELECT: Cell<Option<u16>> = const { Cell::new(None) };
    static FOUND: Cell<bool> = const { Cell::new(false) };
}
#[allow(non_snake_case, clippy::too_many_arguments)]
pub(super) unsafe fn TrackPopupMenu(
    menu: HMENU,
    flags: u32,
    x: i32,
    y: i32,
    n: i32,
    owner: HWND,
    r: *const RECT,
) -> i32 {
    if let Some(choice) = SELECT.take() {
        let found = (0..GetMenuItemCount(menu)).any(|i| GetMenuItemID(menu, i) == choice as u32);
        FOUND.set(found);
        if found {
            choice as i32
        } else {
            0
        }
    } else {
        windows_sys::Win32::UI::WindowsAndMessaging::TrackPopupMenu(menu, flags, x, y, n, owner, r)
    }
}
unsafe fn select(cmd: u16, open: impl FnOnce()) {
    SELECT.set(Some(cmd));
    FOUND.set(false);
    open();
    assert!(FOUND.take(), "missing popup command {cmd}");
}
unsafe fn menu(app: &App, id: u16, cmd: u16) {
    select(cmd, || app.menu_at(id, POINT { x: 40, y: 60 }));
}
pub(super) unsafe fn window(f: impl FnOnce(&mut App)) {
    let _guard = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    OleInitialize(null());
    LoadLibraryW(w!("Msftedit.dll"));
    let instance = GetModuleHandleW(null());
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        lpszClassName: w!("WordpadAudit"),
        ..zeroed()
    };
    RegisterClassW(&class);
    let h = CreateWindowExW(
        0,
        class.lpszClassName,
        null(),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        -12000,
        -12000,
        1240,
        820,
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    assert!(!h.is_null());
    let mut app = App::create(h).unwrap();
    let dir = tempfile::tempdir().unwrap();
    app.autosave = autosave::AutoSave::at(Some(dir.path().to_path_buf()));
    SetWindowLongPtrW(h, GWLP_USERDATA, ptr(&*app));
    app.layout();
    app.update();
    SetFocus(app.edit.get().0);
    let _watch = dialogs::watch(&app);
    unsafe extern "system" fn timeout(owner: HWND, _: u32, _: usize, _: u32) {
        let h = GetWindow(owner, GW_ENABLEDPOPUP);
        if !h.is_null() && h != owner {
            eprintln!("Unexpected modal dialog: {}", window_text(h));
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    }
    SetTimer(h, 833, 3500, Some(timeout));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut app)));
    if IsWindow(h) != 0 {
        DestroyWindow(h);
    }
    DeleteObject(app.small_font);
    let mut msg = zeroed();
    while PeekMessageW(&mut msg, null_mut(), WM_QUIT, WM_QUIT, PM_REMOVE) != 0 {}
    OleUninitialize();
    if let Err(err) = result {
        std::panic::resume_unwind(err);
    }
}
unsafe fn point(app: &App, id: u16) -> POINT {
    let (_, Box2(x, y, w, h)) = app
        .buttons()
        .into_iter()
        .find(|(k, _)| *k == id)
        .unwrap_or_else(|| panic!("button {id} absent"));
    let p = POINT {
        x: app.px(x + w / 2),
        y: app.px(y + h / 2),
    };
    assert_eq!(app.hit(p), id);
    p
}
unsafe fn click(app: &App, id: u16) {
    let p = point(app, id);
    let pos = (p.y << 16 | p.x) as isize;
    SendMessageW(app.hwnd, WM_MOUSEMOVE, 0, pos);
    SendMessageW(app.hwnd, WM_LBUTTONDOWN, 1, pos);
    if IsWindow(app.hwnd) != 0 {
        SendMessageW(app.hwnd, WM_LBUTTONUP, 0, pos);
    }
}
unsafe fn key(app: &App, h: HWND, k: u16) {
    assert!(shortcut(
        app,
        &MSG {
            hwnd: h,
            message: WM_KEYDOWN,
            wParam: k as _,
            lParam: 1,
            ..zeroed()
        }
    ));
}
unsafe fn line(e: Editor, text: &str) {
    SetWindowTextW(e.0, wide(text).as_ptr());
    e.msg(EM_SETSEL, 0, -1);
}
#[test]
fn formatting() {
    unsafe {
        window(|app| {
            let e = app.edit.get();
            line(e, "Example");
            for (i, name) in FONTS.iter().enumerate() {
                menu(app, FONT, 100 + i as u16);
                assert_eq!(e.format().name(), *name);
            }
            for (i, size) in SIZES.iter().enumerate() {
                menu(app, SIZE, 200 + i as u16);
                assert_eq!(e.format().height, 20 * size);
            }
            app.command(SHRINK);
            assert_eq!(e.format().height, 960);
            app.command(GROW);
            assert_eq!(e.format().height, 1440);
            click(app, CLEAR_FORMAT);
            assert_eq!(e.format().height, 240);
            for (cmd, bit) in [
                (BOLD, edit::BOLD),
                (ITALIC, edit::ITALIC),
                (UNDER, edit::UNDERLINE),
                (STRIKE, edit::STRIKE),
                (SUB, edit::SUBSCRIPT),
                (SUPER, edit::SUPERSCRIPT),
            ] {
                click(app, cmd);
                assert!(e.format().active(bit), "on {cmd}");
                click(app, cmd);
                assert!(!e.format().active(bit), "off {cmd}");
            }
            for (i, height) in [240, 480, 400, 340, 300, 260, 240].into_iter().enumerate() {
                menu(app, HEADING, HEADING_FIRST + i as u16);
                assert_eq!(e.format().height, height);
                assert_eq!(e.format().active(edit::BOLD), i != 0);
            }
            click(app, CLEAR_FORMAT);
            assert_eq!(e.format().name(), "Calibri");
            for i in LEFT..=JUSTIFY {
                menu(app, ALIGN_MENU, i);
                assert_eq!(e.para().alignment_id(), Some(i));
            }
            for i in LIST_NONE..=LIST_LAST {
                menu(app, LIST, i);
                assert_eq!(e.para().numbering, i - LIST_NONE);
            }
            menu(app, LIST, LIST_NONE);
            for i in SINGLE..=DOUBLE {
                menu(app, SPACING, i);
                assert_eq!(e.para().spacing_id(), i);
            }
            menu(app, SPACING, AFTER);
            assert_eq!(e.para().after, 200);
            menu(app, SPACING, AFTER);
            assert_eq!(e.para().after, 0);
            click(app, INDENT);
            assert_eq!(e.para().left, 360);
            click(app, OUTDENT);
            assert_eq!(e.para().left, 0);
            for cmd in DATE_FIRST..=DATE_LAST {
                line(e, "x");
                menu(app, DATE, cmd);
                assert!(window_text(e.0).len() > 1);
            }
        })
    }
}
#[test]
fn ribbon_and_window_geometry() {
    unsafe {
        window(|app| {
            for book in [false, true] {
                if book {
                    app.perform(Action::NewNotebook);
                }
                for dpi in [96, 120, 144, 192] {
                    app.dpi = dpi;
                    for (w, h) in [(700, 430), (816, 600), (1080, 760), (1536, 860)] {
                        MoveWindow(app.hwnd, -12000, -12000, app.px(w), app.px(h), 0);
                        for dark in [false, true] {
                            app.dark.set(dark);
                            for folded in [false, true] {
                                app.folded.set(folded);
                                app.finding.set(true);
                                app.status.set(true);
                                app.layout();
                                let (width, height) = app.dimensions();
                                let rows = app.buttons();
                                for (i, &(id, Box2(x, y, bw, bh))) in rows.iter().enumerate() {
                                    assert!(
                                        x >= 0
                                            && y >= 0
                                            && bw > 0
                                            && bh > 0
                                            && x + bw <= width
                                            && y + bh <= height,
                                        "bounds {id} at {width} {height}"
                                    );
                                    point(app, id);
                                    for &(other, Box2(a, b, c, d)) in &rows[..i] {
                                        assert!(
                                            x + bw <= a || a + c <= x || y + bh <= b || b + d <= y,
                                            "overlap {id} and {other} at {width}x{height}"
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        })
    }
}
#[test]
fn search_and_history() {
    unsafe {
        window(|app| {
            let e = app.edit.get();
            line(e, "One two TWO");
            click(app, ALL);
            // Rich Edit includes its implicit final paragraph mark in Select All.
            assert_eq!(e.msg(EM_GETSEL, 0, 0), 12 << 16);
            click(app, FIND);
            assert_eq!(GetFocus(), app.search);
            SetWindowTextW(app.search, w!("two"));
            key(app, app.search, VK_TAB);
            assert_eq!(GetFocus(), app.replace);
            SetWindowTextW(app.replace, w!("B"));
            click(app, NEXT);
            assert_eq!(e.msg(EM_GETSEL, 0, 0), (7 << 16) | 4);
            click(app, REPLACE);
            assert_eq!(window_text(e.0), "One B TWO");
            click(app, REPLACE_ALL);
            assert_eq!(window_text(e.0), "One B B");
            click(app, HIDE);
            assert!(!app.finding.get());
            click(app, REPLACE_OPEN);
            assert_eq!(GetFocus(), app.replace);
            key(app, app.replace, VK_ESCAPE);
            click(app, UNDO);
            assert_eq!(window_text(e.0), "One B TWO");
            click(app, REDO);
            assert_eq!(window_text(e.0), "One B B");
            assert_eq!(e.replace_all("B", "BB"), 2);
            assert_eq!(e.replace_all("B", ""), 4);
            assert_eq!(e.replace_all("", "x"), 0);
            assert_eq!(window_text(e.0), "One  ");
        })
    }
}
#[test]
fn hidden_scrollbar() {
    unsafe {
        window(|app| {
            let (w, _) = app.dimensions();
            let p = POINT {
                x: app.px(w - 6),
                y: app.track_bounds().0 + 8,
            };
            app.scrollbar.set(false);
            assert!(!app.on_track(p), "hidden scrollbar captured click");
            app.command(SHOW_SCROLL);
            assert!(app.on_track(p));
        })
    }
}
#[test]
fn notebook_find_area() {
    unsafe {
        window(|app| {
            app.perform(Action::NewNotebook);
            let main = app.edit.get();
            let before = window_text(main.0);
            assert!(app.click_paper(main, POINT { x: 300, y: 160 }));
            let area = app.typing_editor();
            assert_ne!(area.0, main.0);
            line(area, "needle and needle");
            click(app, FIND);
            SetWindowTextW(app.search, w!("needle"));
            SetWindowTextW(app.replace, w!("fixed"));
            click(app, REPLACE_ALL);
            assert_eq!(window_text(area.0), "fixed and fixed");
            assert_eq!(window_text(main.0), before);
            click(app, HIDE);
            assert_eq!(GetFocus(), area.0);
        })
    }
}
