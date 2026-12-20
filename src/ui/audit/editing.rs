use super::*;

#[test]
#[ignore = "Only run in a disposable session with an empty clipboard"]
fn clipboard_actions() {
    unsafe {
        #[link(name = "user32")]
        extern "system" {
            fn CountClipboardFormats() -> i32;
            fn OpenClipboard(h: HWND) -> i32;
            fn EmptyClipboard() -> i32;
            fn CloseClipboard() -> i32;
            fn GetClipboardSequenceNumber() -> u32;
        }
        window(|app| {
            assert_eq!(CountClipboardFormats(), 0, "skip when clipboard is in use");
            ShowWindow(app.hwnd, SW_SHOW);
            let e = app.edit.get();
            SetFocus(e.0);
            line(e, "Copy");
            e.msg(EM_SETSEL, 0, 4);
            click(app, BOLD);
            click(app, COPY);
            eprintln!("Clipboard formats after Copy: {}", CountClipboardFormats());
            e.msg(EM_SETSEL, 4, 4);
            click(app, PASTE);
            assert_eq!(window_text(e.0), "CopyCopy");
            e.msg(EM_SETSEL, 4, 8);
            menu(app, TEXT_CONTEXT, CUT);
            assert_eq!(window_text(e.0), "Copy");
            e.msg(EM_SETSEL, 0, 4);
            click(app, CUT);
            assert!(window_text(e.0).is_empty());
            let changes = GetClipboardSequenceNumber();
            menu(app, PASTE_MENU, PASTE);
            assert_eq!(window_text(e.0), "Copy");
            e.msg(EM_SETSEL, 4, 4);
            click(app, CLEAR_FORMAT);
            menu(app, PASTE_MENU, PASTE_TEXT);
            assert_eq!(window_text(e.0), "CopyCopy");
            e.msg(EM_SETSEL, 5, 7);
            assert!(!e.format().active(edit::BOLD));
            if GetClipboardSequenceNumber() == changes && OpenClipboard(app.hwnd) != 0 {
                EmptyClipboard();
                CloseClipboard();
            }
        })
    }
}
#[test]
fn notebook_picture_drag_delete_undo_redo() {
    unsafe {
        window(|app| {
            app.command(NEW_NOTEBOOK);
            let e = app.edit.get();
            let image = tiny_skia::Pixmap::new(72, 55)
                .unwrap()
                .encode_png()
                .unwrap();
            let place = || {
                app.insert_notebook_picture(
                    e,
                    POINT { x: 190, y: 110 },
                    pages::picture(image.clone(), false).unwrap(),
                )
                .unwrap()
            };
            place();
            let position = || {
                app.notebook.borrow()[0].pages[0]
                    .floats
                    .first()
                    .and_then(|p| p.at)
            };
            let before = position().unwrap();
            let drag = |msg, x: i32, y: i32| e.msg(msg, 1, (y << 16 | x) as isize);
            drag(WM_LBUTTONDOWN, 200, 120);
            drag(WM_MOUSEMOVE, 245, 190);
            drag(WM_LBUTTONUP, 245, 190);
            let after = position().unwrap();
            assert!(after.0 > before.0 && after.1 > before.1);
            e.msg(WM_KEYDOWN, VK_DELETE as _, 0);
            assert!(position().is_none());
            click(app, UNDO);
            assert_eq!(position(), Some(after));
            click(app, UNDO);
            assert_eq!(position(), Some(before));
            click(app, REDO);
            assert_eq!(position(), Some(after));
            click(app, REDO);
            assert!(position().is_none());
            click(app, UNDO);
            place();
            click(app, REDO);
            assert_eq!(app.notebook.borrow()[0].pages[0].floats.len(), 2);
        })
    }
}
#[test]
fn window_and_context_commands() {
    unsafe {
        window(|app| {
            let e = app.edit.get();
            line(e, "word");
            e.msg(EM_SETSEL, 4, 4);
            e.msg(EM_REPLACESEL, 1, w!("s") as _);
            menu(app, TEXT_CONTEXT, UNDO);
            assert_eq!(window_text(e.0), "word");
            menu(app, TEXT_CONTEXT, REDO);
            assert_eq!(window_text(e.0), "words");
            menu(app, TEXT_CONTEXT, ALL);
            menu(app, TEXT_CONTEXT, FIND);
            assert!(app.finding.get());
            click(app, HIDE);
            e.msg(EM_SETSEL, 5, 5);
            menu(app, TEXT_CONTEXT, RULE);
            assert!(!app.rules.borrow().is_empty());
            app.set_clean();
            click(app, MINIMIZE);
            assert_ne!(IsIconic(app.hwnd), 0);
            ShowWindow(app.hwnd, SW_RESTORE);
            click(app, MAXIMIZE);
            assert_ne!(IsZoomed(app.hwnd), 0);
            click(app, MAXIMIZE);
            assert_eq!(IsZoomed(app.hwnd), 0);
            click(app, EXIT);
            assert_eq!(IsWindow(app.hwnd), 0);
        })
    }
}
