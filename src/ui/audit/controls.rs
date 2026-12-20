use super::*;

#[test]
fn view_and_scroll() {
    unsafe {
        window(|app| {
            let e = app.edit.get();
            line(e, &"a long line\r\n".repeat(150));
            e.msg(EM_SETSEL, 0, 0);
            let first = || e.msg(EM_GETFIRSTVISIBLELINE, 0, 0);
            app.scrollbar.set(true);
            for (id, dir) in [
                (LINE_DOWN, 1),
                (LINE_UP, -1),
                (PAGE_DOWN, 1),
                (PAGE_UP, -1),
                (SCROLL_BOTTOM, 1),
                (SCROLL_TOP, -1),
                (SCROLL_HERE, 1),
            ] {
                let old = first();
                let (y, h) = app.track_bounds();
                select(id, || {
                    app.menu_at(SCROLL_MENU, POINT { x: 1, y: y + h / 2 })
                });
                assert!((first() - old) * dir > 0, "scroll {id}");
            }
            for _ in 0..2 {
                let old = app.dark.get();
                app.command(DARK);
                assert_ne!(old, app.dark.get());
                let old = app.status.get();
                app.command(STATUS);
                assert_ne!(old, app.status.get());
                assert_eq!(app.buttons().iter().any(|(id, _)| *id == RESET), !old);
                let old = app.folded.get();
                click(app, FOLD);
                assert_ne!(old, app.folded.get());
                assert_eq!(app.buttons().iter().any(|(id, _)| *id == BOLD), old);
                let old = app.ruler.get();
                app.command(RULER);
                assert_ne!(old, app.ruler_shown());
                let old = app.autosave.enabled.get();
                app.command(AUTO_SAVE);
                assert_ne!(old, app.autosave.enabled.get());
            }
            app.command(STATUS);
            for _ in 0..18 {
                click(app, PLUS);
            }
            assert_eq!(app.zoom.get(), 250);
            for _ in 0..24 {
                click(app, MINUS);
            }
            assert_eq!(app.zoom.get(), 50);
            click(app, RESET);
            assert_eq!(app.zoom.get(), 100);
            for i in NOWRAP..=PAGE_WRAP {
                app.command(i);
                assert_eq!(app.wrap.get(), i);
            }
            for id in INCHES..=PICAS {
                app.command(id);
                assert_eq!(app.units.get(), id);
                let y = app.track_bounds().0 - app.px(10);
                app.ruler_click(POINT { x: app.px(114), y });
                assert!(
                    (1400..=1480).contains(&e.para().left),
                    "indent {} for {id}",
                    e.para().left
                );
            }
        })
    }
}
#[test]
fn notebook_controls() {
    unsafe {
        window(|app| {
            let mut s = onenote::new_notebook();
            s[0].pages.push(onenote::blank_page("Second"));
            let mut b = onenote::new_notebook().remove(0);
            b.name = "Other".into();
            s.push(b);
            app.install_notebook(None, s, None, (0, 0));
            click(app, SECTION_FIRST + 1);
            assert_eq!(app.section.get(), 1);
            click(app, SECTION_FIRST);
            assert_eq!(app.section.get(), 0);
            click(app, PAGE_FIRST + 1);
            assert_eq!(app.notebook.borrow()[0].current, 1);
            app.command(NEXT_PAGE);
            assert_eq!(app.notebook.borrow()[0].current, 0);
            app.command(PREVIOUS_PAGE);
            assert_eq!(app.notebook.borrow()[0].current, 1);
            let action = |id, cmd| {
                let p = point(app, id);
                select(cmd, || assert!(app.sidebar_menu(p)));
            };
            let rename = |name: &str, keycode| {
                let h = app.rename_box.get();
                assert!(!h.is_null());
                SetWindowTextW(h, wide(name).as_ptr());
                key(app, h, keycode);
                assert!(app.rename_box.get().is_null());
            };
            action(PAGE_FIRST, RENAME_TAB);
            rename("Discard", VK_ESCAPE);
            assert_ne!(app.tab_name(PAGE_FIRST).unwrap(), "Discard");
            action(PAGE_FIRST, RENAME_TAB);
            rename("Field notes", VK_RETURN);
            assert_eq!(app.tab_name(PAGE_FIRST).unwrap(), "Field notes");
            action(PAGE_FIRST, NEW_SUBPAGE);
            rename("Detail", VK_RETURN);
            assert_eq!(app.notebook.borrow()[0].pages[1].level, 2);
            action(PAGE_FIRST, NEW_PAGE);
            rename("Third", VK_RETURN);
            assert_eq!(app.tab_name(PAGE_FIRST + 2).unwrap(), "Third");
            app.last_click.set((0, 0));
            click(app, SECTION_FIRST);
            click(app, SECTION_FIRST);
            rename("Renamed", VK_RETURN);
            assert_eq!(app.tab_name(SECTION_FIRST).unwrap(), "Renamed");
            click(app, TOC_TAB);
            assert!(app.toc_open.get());
            let rows = || {
                app.buttons()
                    .iter()
                    .filter(|(id, _)| (TOC_FIRST..=TOC_LAST).contains(id))
                    .count()
            };
            let count = rows();
            click(app, TOC_FIRST);
            assert!(rows() < count);
            click(app, TOC_FIRST);
            assert_eq!(rows(), count);
            click(app, TOC_FIRST + 1);
            assert_eq!(app.notebook.borrow()[0].current, 0);
            app.set_toc(false);
            for c in [SHOW_SIDEBAR, RULER] {
                let before = app.bars();
                app.command(c);
                assert_ne!(before, app.bars());
                app.command(c);
                assert_eq!(before, app.bars());
            }
        })
    }
}
#[test]
fn table_rows_columns_selection() {
    unsafe {
        window(|app| {
            app.install(None, Content::Document(structure::sample()), None);
            let e = app.edit.get();
            let original = window_text(e.0);
            let mut prev = 0;
            for id in [SELECT_CELL, SELECT_ROW, SELECT_TABLE] {
                assert!(e.find("Cedar ridge", None));
                menu(app, TABLE, id);
                let range = e.msg(EM_GETSEL, 0, 0);
                let len = (range >> 16) - (range & 65535);
                assert!(len > prev);
                prev = len;
            }
            e.table_action(ROW_ABOVE)
                .expect("insert above a selected table");
            e.table_action(SELECT_ROW).unwrap();
            e.table_action(DELETE_ROW).unwrap();
            assert!(e.find("Cedar ridge", None));
            for (id, r, c) in [
                (ROW_ABOVE, 4, 3),
                (ROW_BELOW, 5, 3),
                (COL_LEFT, 5, 4),
                (COL_RIGHT, 5, 5),
                (FIT_TABLE, 5, 5),
                (DELETE_ROW, 4, 5),
                (DELETE_COL, 4, 4),
            ] {
                assert!(e.inside_table(), "table command {id}");
                menu(app, TABLE, id);
                let Content::Document(doc) = e.export_for("docx").unwrap() else {
                    panic!()
                };
                assert!(
                    matches!(&doc[3],odt::Block::Table(t) if t.rows.len()==r&&t.rows[0].len()==c),
                    "{id}"
                );
            }
            menu(app, TABLE, DELETE_TABLE);
            assert!(!e.inside_table());
            assert_ne!(original, window_text(e.0));
        })
    }
}
#[test]
fn table_picker_and_nested() {
    unsafe {
        window(|app| {
            unsafe extern "system" fn pick_grid(owner: HWND, _: u32, t: usize, _: u32) {
                let h = GetFocus();
                if GetParent(h) != owner {
                    return;
                }
                KillTimer(owner, t);
                let dpi = GetDpiForWindow(owner) as i32;
                let at = |x: i32, y: i32| ((y * dpi / 96) << 16 | x * dpi / 96) as isize;
                if t == 77 {
                    PostMessageW(h, WM_MOUSEMOVE, 0, at(50, 75));
                    PostMessageW(h, WM_LBUTTONDOWN, 1, at(50, 75));
                } else if t == 78 {
                    let a = GetWindow(h, GW_CHILD);
                    let b = GetWindow(a, GW_HWNDNEXT);
                    SetWindowTextW(a, w!("3"));
                    SetWindowTextW(b, w!("3"));
                    PostMessageW(h, WM_LBUTTONDOWN, 1, at(200, 270));
                } else {
                    PostMessageW(h, WM_KEYDOWN, VK_ESCAPE as _, 0);
                }
            }
            for t in [79, 77, 78] {
                SetTimer(app.hwnd, t, 25, Some(pick_grid));
                if t == 78 {
                    menu(app, TABLE, NESTED);
                } else {
                    click(app, TABLE);
                }
                assert_eq!(app.edit.get().inside_table(), t != 79);
            }
            assert!(window_text(app.edit.get().0).contains("[Grid"));
            app.perform(Action::NewNotebook);
            let page = app.edit.get();
            let original = window_text(page.0);
            assert!(app.click_paper(page, POINT { x: 210, y: 148 }));
            let outline = app.typing_editor();
            SetTimer(app.hwnd, 77, 25, Some(pick_grid));
            click(app, TABLE);
            assert_eq!(app.typing_editor().0, outline.0);
            assert!(outline.inside_table());
            assert_eq!(original, window_text(page.0));
            let Content::Document(doc) = app.capture("docx").unwrap() else {
                panic!()
            };
            assert!(doc.iter().any(|b| matches!(b, odt::Block::Table(_))));
        })
    }
}
