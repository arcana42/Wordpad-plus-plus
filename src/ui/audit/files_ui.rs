use super::*;
// Explicit integration tests for native Windows dialogs and file workers.
thread_local! {
    static FILE_NAME:RefCell<Vec<u16>>=const{RefCell::new(Vec::new())};
    static PICKED:Cell<bool>=const{Cell::new(false)};
}
unsafe extern "system" fn choose(owner: HWND, _: u32, t: usize, _: u32) {
    let h = GetWindow(owner, GW_ENABLEDPOPUP);
    if h.is_null() || h == owner {
        return;
    }
    let mut klass = [0; 64];
    GetClassNameW(h, klass.as_mut_ptr(), klass.len() as _);
    if unwide(&klass) != "#32770" {
        return;
    }
    let title = window_text(h);
    if !matches!(&*title, "Open" | "Save As" | "Embed file as OLE object") {
        return;
    }
    KillTimer(owner, t);
    FILE_NAME.with(|s| {
        // CDM_SETCONTROLTEXT targets the native explorer dialog's filename field.
        let data = s.borrow();
        SendMessageW(h, WM_USER + 104, 0x480, data.as_ptr() as _);
        let mut input = GetDlgItem(h, 0x480);
        let focus = GetFocus();
        GetClassNameW(focus, klass.as_mut_ptr(), klass.len() as _);
        if GetAncestor(focus, GA_ROOT) == h && unwide(&klass).eq_ignore_ascii_case("edit") {
            input = focus;
        }
        if !input.is_null() {
            SendMessageW(input, EM_SETSEL, 0, -1);
            SendMessageW(input, EM_REPLACESEL, 1, data.as_ptr() as _);
        }
        let combo = GetDlgItem(h, 0x47c);
        let value = unwide(&data);
        if (!input.is_null() && window_text(input) == value)
            || (!combo.is_null() && window_text(combo) == value)
        {
            PICKED.set(true);
            PostMessageW(GetDlgItem(h, IDOK), BM_CLICK, 0, 0);
        } else {
            eprintln!(
                "File name field unavailable. Focus class {}",
                unwide(&klass)
            );
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    });
}
unsafe fn path_dialog(app: &App, path: &std::path::Path, open: impl FnOnce()) {
    FILE_NAME.with(|s| *s.borrow_mut() = wide(&path.to_string_lossy()));
    PICKED.set(false);
    SetTimer(app.hwnd, 491, 185, Some(choose));
    open();
    KillTimer(app.hwnd, 491);
    assert!(PICKED.get(), "file dialog did not accept test path");
}
pub(super) unsafe fn wait(app: &App) {
    for _ in 0..1000 {
        app.finish();
        if app.job.borrow().is_none() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("file worker timeout");
}
#[test]
#[ignore = "Native file dialog test with temporary files"]
fn notebook_image_dialog_and_object_menu() {
    unsafe {
        window(|app| {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("Test picture.png");
            let mut image = tiny_skia::Pixmap::new(88, 54).unwrap();
            image.fill(tiny_skia::Color::from_rgba8(55, 95, 199, 255));
            std::fs::write(&file, image.encode_png().unwrap()).unwrap();
            app.command(NEW_NOTEBOOK);
            let e = app.edit.get();
            let before = window_text(e.0);
            assert!(app.click_paper(e, POINT { x: 200, y: 143 }));
            path_dialog(app, &file, || click(app, PICTURE));
            let width = || {
                app.notebook.borrow()[0].pages[0]
                    .floats
                    .first()
                    .map(|p| p.width)
            };
            let w = width().unwrap();
            assert_eq!(window_text(e.0), before);
            menu(app, OBJECTS, SHRINK_PIC);
            assert!(width().unwrap() < w);
            menu(app, OBJECTS, GROW_PIC);
            assert!((width().unwrap() - w).abs() < 2);
            menu(app, OBJECTS, REMOVE_PIC);
            assert!(width().is_none());
            click(app, UNDO);
            assert!(width().is_some());
            let path = dir.path().join("Example.one");
            app.save_notebook_to(path.clone(), None);
            wait(app);
            let saved = onenote::open(&path).unwrap().unwrap();
            app.install_notebook(Some(path), saved, None, (0, 0));
            assert!(width().is_some());
        })
    }
}
#[test]
#[ignore = "Native file dialog test with temporary files"]
fn file_open_save_pdf() {
    unsafe {
        window(|app| {
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("Source text.md");
            std::fs::write(&src, "A temporary note").unwrap();
            path_dialog(app, &src, || app.command(OPEN));
            wait(app);
            assert_eq!(window_text(app.edit.get().0), "A temporary note");
            for (ext, n) in [
                ("odt", 2),
                ("docx", 1),
                ("rtf", 3),
                ("txt", 4),
                ("md", 9),
                ("pdf", 0),
            ] {
                let file = dir.path().join(format!("Output.{ext}"));
                if matches!(n, 4 | 9) {
                    modals::arm(app, AS);
                }
                path_dialog(app, &file, || {
                    app.save_as(true, n == 0, None, (n != 0).then_some(n))
                });
                wait(app);
                assert!(
                    file.exists(),
                    "{ext}: {:?} {:?}",
                    app.path.borrow(),
                    std::fs::read_dir(dir.path())
                        .unwrap()
                        .map(|e| e.unwrap().file_name())
                        .collect::<Vec<_>>()
                );
                if n == 0 {
                    assert!(std::fs::read(file).unwrap().starts_with(b"%PDF-"));
                } else {
                    assert!(files::load(&file).is_ok());
                }
            }
            app.command(NEW);
            assert!(window_text(app.edit.get().0).is_empty());
            PostMessageW(app.hwnd, WM_KEYDOWN, 49, 0);
            app.command(FILE);
            wait(app);
            assert!(window_text(app.edit.get().0).contains("temporary note"));
            PostMessageW(app.hwnd, WM_KEYDOWN, VK_END as _, 0);
            PostMessageW(app.hwnd, WM_KEYDOWN, VK_RETURN as _, 0);
            app.command(FILE);
            assert!(app.recent.borrow().paths.is_empty());
        })
    }
}
#[test]
#[ignore = "Native Windows Save As dialogs with temporary notebook files"]
fn notebook_destinations() {
    unsafe {
        window(|app| {
            let dir = tempfile::tempdir().unwrap();
            app.command(NEW_NOTEBOOK);
            for (n, ext) in [(5, "one"), (6, "onetoc2"), (7, "onepkg"), (8, "vault")] {
                let file = dir.path().join(format!("Test {n}.{ext}"));
                path_dialog(app, &file, || app.save_as(true, false, None, Some(n)));
                wait(app);
                let current = app.path.borrow().clone().unwrap();
                assert!(
                    current
                        .canonicalize()
                        .unwrap()
                        .starts_with(dir.path().canonicalize().unwrap()),
                    "{ext} {current:?} {:?}",
                    dir.path()
                );
                assert!(app.in_notebook());
                if ext == "vault" {
                    assert!(app.vault.borrow().is_some());
                } else {
                    assert_eq!(extension(&current), ext);
                    assert!(onenote::open(&current).unwrap().is_ok());
                }
            }
        })
    }
}
#[test]
#[ignore = "Native Windows dialog selecting a disposable PNG"]
fn document_picture_commands() {
    unsafe {
        window(|app| {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("Document picture.png");
            let mut image = tiny_skia::Pixmap::new(128, 80).unwrap();
            image.fill(tiny_skia::Color::from_rgba8(55, 95, 199, 255));
            std::fs::write(&file, image.encode_png().unwrap()).unwrap();
            let e = app.edit.get();
            line(e, "Anchor");
            e.msg(EM_SETSEL, 3, 3);
            modals::arm(app, PREVIEW);
            path_dialog(app, &file, || click(app, PICTURE));
            modals::seen(app);
            let picture = || {
                app.objects
                    .borrow()
                    .get(e.slot())
                    .and_then(|x| x.images.last())
                    .map(|p| (p.width, p.right))
            };
            let (width, side) = picture().unwrap();
            for cmd in [FLOAT_SIDE, SHRINK_PIC, GROW_PIC, REMOVE_PIC] {
                modals::arm(app, PREVIEW);
                menu(app, OBJECTS, cmd);
                modals::seen(app);
                match cmd {
                    FLOAT_SIDE => assert_eq!(picture(), Some((width, !side))),
                    SHRINK_PIC => assert!(picture().unwrap().0 < width),
                    GROW_PIC => assert!((picture().unwrap().0 - width).abs() < 2),
                    _ => assert!(picture().is_none()),
                }
            }
        })
    }
}
#[test]
#[ignore = "Native OLE dialog with a disposable text file"]
fn embed_and_select() {
    unsafe {
        window(|app| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("attachment.txt");
            std::fs::write(&path, "Wordpad++ test fixture").unwrap();
            path_dialog(app, &path, || menu(app, OBJECTS, BROWSE_OBJECT));
            assert_eq!(tools::embedded_objects(app).len(), 1);
            menu(app, OBJECTS, OBJECT_FIRST);
            let sel = app.edit.get().msg(EM_GETSEL, 0, 0);
            assert_eq!((sel >> 16) - (sel & 65535), 1);
        })
    }
}
