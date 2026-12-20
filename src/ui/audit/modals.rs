use super::*;
const CANCEL_PANEL: u16 = 60001;
const SAVE_PROMPT: u16 = 60010;
thread_local! {
 static STEP:Cell<u16>=const{Cell::new(0)};
 static VISITS:RefCell<Vec<String>>=const{RefCell::new(Vec::new())};
}
unsafe extern "system" fn handle(owner: HWND, _: u32, t: usize, _: u32) {
    let h = GetWindow(owner, GW_ENABLEDPOPUP);
    if h.is_null() || h == owner {
        return;
    }
    let title = window_text(h);
    if (SAVE_PROMPT..=SAVE_PROMPT + 10).contains(&STEP.get()) {
        let id = (STEP.get() - SAVE_PROMPT) as i32;
        let b = GetDlgItem(h, id);
        if title == "Wordpad++" && !b.is_null() && !GetDlgItem(h, IDYES).is_null() {
            KillTimer(owner, t);
            VISITS.with(|v| v.borrow_mut().push(title));
            PostMessageW(b, BM_CLICK, 0, 0);
        }
        return;
    }
    if STEP.get() == AS {
        if title == "Wordpad++" && !GetDlgItem(h, IDYES).is_null() {
            KillTimer(owner, t);
            PostMessageW(h, WM_COMMAND, IDYES as _, 0);
        }
        return;
    }
    if STEP.get() == PREVIEW && !title.starts_with("Page preview") {
        return;
    }
    if STEP.get() == PRINT || STEP.get() == PAGE_SETUP {
        let mut class = [0; 80];
        GetClassNameW(h, class.as_mut_ptr(), class.len() as _);
        eprintln!(
            "Printer modal {} {:?}, enabled {}",
            unwide(&class),
            title,
            IsWindowEnabled(h)
        );
        if IsWindowEnabled(h) == 0 || title.is_empty() {
            return;
        }
        VISITS.with(|v| v.borrow_mut().push(title));
        PostMessageW(h, WM_COMMAND, IDCANCEL as _, 0);
        PostMessageW(h, WM_KEYDOWN, VK_ESCAPE as _, 0);
        PostMessageW(h, WM_CLOSE, 0, 0);
        return;
    }
    VISITS.with(|v| v.borrow_mut().push(title.clone()));
    let cmd = STEP.get();
    let button = |n: i32| SendMessageW(GetDlgItem(h, n), BM_CLICK, 0, 0);
    KillTimer(owner, t);
    if cmd == CANCEL_PANEL {
        if !GetDlgItem(h, IDCANCEL).is_null() {
            button(IDCANCEL);
        } else {
            VISITS.with(|v| v.borrow_mut().clear());
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    } else if title.starts_with("Drawing") && cmd == DRAW {
        let dpi = GetDpiForWindow(h) as i32;
        let at = |x, y| ((y * dpi / 96) << 16 | x * dpi / 96) as isize;
        for i in 10..=16 {
            button(i);
            PostMessageW(h, WM_LBUTTONDOWN, 1, at(39, 98));
            PostMessageW(h, WM_MOUSEMOVE, 1, at(125 + i * 8, 110 + i * 3));
            PostMessageW(h, WM_LBUTTONUP, 0, at(125 + i * 8, 110 + i * 3));
        }
        button(1);
    } else if title.contains("link") && cmd == LINK {
        SetWindowTextW(GetDlgItem(h, 100), w!("Linked text"));
        SetWindowTextW(GetDlgItem(h, 101), w!("https://example.org/notes"));
        button(1);
    } else if title.contains("link") && cmd == 17 && !GetDlgItem(h, 17).is_null() {
        button(17);
    } else if title.starts_with("Paragraph") && cmd == PARAGRAPH {
        for (i, value) in ["18", "6", "3", "5", "10", "36 72 108"].iter().enumerate() {
            SetWindowTextW(GetDlgItem(h, 100 + i as i32), wide(value).as_ptr());
        }
        button(1);
    } else if cmd == PREVIEW {
        for k in [
            VK_RIGHT, VK_NEXT, VK_END, VK_LEFT, VK_PRIOR, VK_UP, VK_DOWN, VK_SPACE, VK_HOME,
        ] {
            PostMessageW(h, WM_KEYDOWN, k as _, 0);
        }
        PostMessageW(h, WM_MOUSEWHEEL, ((-120i32) << 16) as _, 0);
        for x in [15, 1100] {
            PostMessageW(h, WM_LBUTTONDOWN, 1, x);
        }
        PostMessageW(h, WM_KEYDOWN, VK_ESCAPE as _, 0);
    } else {
        PostMessageW(h, WM_CLOSE, 0, 0);
    }
}
pub(super) fn arm(app: &App, id: u16) {
    unsafe {
        VISITS.with(|v| v.borrow_mut().clear());
        STEP.set(id);
        assert_ne!(SetTimer(app.hwnd, 290, 65, Some(handle)), 0);
    }
}
pub(super) unsafe fn seen(app: &App) {
    KillTimer(app.hwnd, 290);
    VISITS.with(|v| {
        eprintln!("Dialog {:?}", v.borrow());
        assert!(!v.borrow().is_empty());
    });
}
#[test]
fn cancel_tool_panels() {
    unsafe {
        window(|app| {
            app.command(NEW_NOTEBOOK);
            let e = app.edit.get();
            line(e, "Untouched");
            let original = e.para();
            for id in [LINK, DRAW, PARAGRAPH] {
                arm(app, CANCEL_PANEL);
                app.command(id);
                seen(app);
                let expected = match id {
                    LINK => "Insert link",
                    DRAW => "Drawing",
                    _ => "Paragraph",
                };
                VISITS.with(|v| assert!(v.borrow()[0].starts_with(expected)));
                assert_eq!(window_text(e.0), "Untouched");
                assert!(app.notebook.borrow()[0].pages[0].floats.is_empty());
                assert_eq!(e.para().left, original.left);
            }
        })
    }
}
#[test]
fn ctrl_click_link_in_text_box() {
    unsafe {
        window(|app| {
            app.command(NEW_NOTEBOOK);
            assert!(app.click_paper(app.edit.get(), POINT { x: 210, y: 110 }));
            let e = app.typing_editor();
            assert_ne!(e.0, app.edit.get().0);
            line(e, "Guide");
            e.msg(EM_SETSEL, 0, 5);
            let url = "https://example.org/notes";
            links::Selection::read(e, None)
                .unwrap()
                .replace(e, "Guide", url, false)
                .unwrap();
            let mut p = POINT { x: 0, y: 0 };
            let pos = links::instruction(url).len() + 1;
            e.msg(WM_USER + 38, mut_ptr(&mut p) as usize, pos as isize);
            let at = e.msg(WM_USER + 39, 0, ptr(&p));
            assert_eq!(
                links::Selection::read(e, Some(at as usize)).unwrap().url,
                url
            );
            arm(app, SAVE_PROMPT + IDNO as u16);
            e.msg(WM_LBUTTONDOWN, 9, ((p.y << 16) | (p.x & 65535)) as isize);
            seen(app);
        })
    }
}
#[test]
#[ignore = "Windows save confirmation with a temporary document"]
fn confirm_unsaved_changes() {
    unsafe {
        window(|app| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Confirm.rtf");
            for answer in [IDCANCEL, IDNO, IDYES] {
                app.install(Some(path.clone()), Content::Plain("Initial".into()), None);
                let e = app.edit.get();
                e.msg(EM_SETSEL, 0, -1);
                e.msg(EM_REPLACESEL, 1, w!("Unsaved text") as _);
                assert!(app.dirty());
                arm(app, SAVE_PROMPT + answer as u16);
                app.command(NEW);
                seen(app);
                super::files_ui::wait(app);
                if answer == IDCANCEL {
                    assert_eq!(window_text(e.0), "Unsaved text");
                    assert!(app.dirty());
                } else {
                    assert!(window_text(e.0).is_empty());
                    assert!(!app.dirty());
                }
                assert_eq!(path.exists(), answer == IDYES);
            }
            app.request(Action::Open(path));
            super::files_ui::wait(app);
            assert_eq!(window_text(app.edit.get().0), "Unsaved text");
        })
    }
}
#[test]
fn tool_panels() {
    unsafe {
        window(|app| {
            app.perform(Action::NewNotebook);
            let main = app.edit.get();
            let before = window_text(main.0);
            assert!(app.click_paper(main, POINT { x: 320, y: 140 }));
            let e = app.typing_editor();
            line(e, "Paragraph");
            arm(app, PARAGRAPH);
            menu(app, SPACING, PARAGRAPH);
            seen(app);
            let p = e.para();
            assert_eq!(
                (p.left, p.offset, p.right, p.before, p.after, p.tabs),
                (420, -60, 120, 100, 200, 3)
            );
            assert_eq!(&p.stops[..3], &[720, 1440, 2160]);
            e.msg(EM_SETSEL, 0, 9);
            arm(app, LINK);
            click(app, LINK);
            seen(app);
            assert!(window_text(e.0).contains("Linked text"));
            assert!(e.find("Linked text", None));
            arm(app, 17);
            click(app, LINK);
            seen(app);
            VISITS.with(|v| assert!(v.borrow()[0].starts_with("Edit link")));
            assert!(!window_text(e.0).contains("https://"));
            assert_eq!(before, window_text(main.0));
            arm(app, DRAW);
            click(app, DRAW);
            seen(app);
            assert_eq!(app.notebook.borrow()[0].pages[0].floats.len(), 1);
            assert_eq!(before, window_text(main.0));
        })
    }
}
#[test]
fn preview_and_columns() {
    unsafe {
        window(|app| {
            line(
                app.edit.get(),
                &"Heading\r\nExample paragraph. \r\n".repeat(32),
            );
            for id in [ONE_COLUMN, TWO_COLUMNS, THREE_COLUMNS, PREVIEW] {
                arm(app, PREVIEW);
                app.command(id);
                seen(app);
                if id != PREVIEW {
                    assert_eq!(app.objects.borrow().count(), (id - ONE_COLUMN + 1) as usize);
                }
            }
        })
    }
}
#[test]
#[ignore = "Requires Windows common dialogs on an interactive desktop. Never submits a print job."]
fn system_dialog_cancel() {
    unsafe {
        window(|app| {
            let e = app.edit.get();
            let original = window_text(e.0);
            for cmd in [
                ABOUT,
                DIALOG,
                OPEN,
                AS,
                SAVE,
                PDF,
                PICTURE,
                BROWSE_OBJECT,
                COLOR,
                MARK,
            ] {
                eprintln!("Opening {cmd}");
                arm(app, 0);
                match cmd {
                    COLOR | MARK => assert!(e.choose_color(app.hwnd, 0x123456).is_none()),
                    _ => app.command(cmd),
                }
                seen(app);
                assert_eq!(window_text(e.0), original);
                assert!(app.path.borrow().is_none());
                assert!(app.job.borrow().is_none());
            }
        })
    }
}
#[test]
#[ignore = "Requires Windows Page Setup"]
fn page_setup_cancel() {
    unsafe {
        window(|app| {
            ShowWindow(app.hwnd, SW_SHOW);
            arm(app, PAGE_SETUP);
            SetTimer(app.hwnd, 290, 650, Some(handle));
            app.command(PAGE_SETUP);
            seen(app);
        })
    }
}
#[test]
#[ignore = "Run alone with a timeout. Requires an in-process Windows print dialog."]
fn printer_cancel() {
    unsafe {
        window(|app| {
            ShowWindow(app.hwnd, SW_SHOW);
            arm(app, PRINT);
            SetTimer(app.hwnd, 290, 650, Some(handle));
            app.command(PRINT);
            seen(app);
        })
    }
}
