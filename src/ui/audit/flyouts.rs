use super::*;

#[test]
fn title_and_submenus_share_glass() {
    unsafe {
        super::super::audit::window(|app| {
            let screen = GetDC(app.hwnd);
            let dc = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, 1100, 1050);
            let old = SelectObject(dc, bitmap);
            let c = Canvas { app, dc };
            for dark in [true, false] {
                app.dark.set(dark);
                let width = app.dimensions().0;
                for (id, panes) in [
                    (FILE, [0, NEW, AS, PRINT]),
                    (VIEW, [0, NOWRAP, INCHES, ONE_COLUMN]),
                ] {
                    let mut menu = Menu::new(app, id);
                    for pane in panes {
                        menu.set_pane(pane);
                        let Box2(left, _, w, h) = menu.bounds;
                        menu.draw(dc);
                        // Draw a separate reference strip at the title bar's full width.
                        c.glass(Box2(0, h + 1, width, 3), &glass::TOP, true);
                        for (x, y) in [(3, 3), (202, h - 4), (w - 3, h - 3)] {
                            let actual = GetPixel(dc, app.px(x), app.px(y));
                            let reference = GetPixel(dc, app.px(left + x), app.px(h + 2));
                            assert_ne!(reference, u32::MAX);
                            assert_eq!(actual, reference, "pane {pane} at {x},{y}");
                        }
                        if let Some(Box2(x, y, width, height)) = menu.view_extension() {
                            assert_eq!(
                                GetPixel(dc, app.px(x + 5), app.px(y)),
                                rgb(glass::MENU_EDGE)
                            );
                            assert_eq!(
                                GetPixel(dc, app.px(x + width - 3), app.px(y + height - 3)),
                                GetPixel(dc, app.px(left + x + width - 3), app.px(h + 2))
                            );
                        }
                        menu.hot.set(Some(0));
                        menu.draw(dc);
                        let Box2(x, y, _, _) = menu.items[0].rect;
                        assert_eq!(
                            GetPixel(dc, app.px(x + 6), app.px(y + 6)),
                            rgb(glass::MENU_HOVER)
                        );
                    }
                }
            }
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            ReleaseDC(app.hwnd, screen);
        })
    }
}
thread_local! {static TARGET:Cell<isize>=const{Cell::new(0)};}
unsafe extern "system" fn press(parent: HWND, _: u32, id: usize, _: u32) {
    KillTimer(parent, id);
    let h = GetFocus();
    if GetParent(h) == parent {
        PostMessageW(h, WM_LBUTTONDOWN, 1, TARGET.get());
    } else {
        PostMessageW(parent, WM_KEYDOWN, VK_ESCAPE as _, 0);
    }
}
#[test]
fn every_flyout_row() {
    unsafe {
        super::super::audit::window(|app| {
            for i in 0..7 {
                app.recent
                    .borrow_mut()
                    .remember(&PathBuf::from(format!("Example {i}.rtf")));
            }
            let edit = app.edit.get();
            SetWindowTextW(edit.0, w!("Selected"));
            edit.msg(EM_SETSEL, 0, 8);
            for id in [COLOR, MARK, FILE, VIEW, NEW_NOTEBOOK] {
                if id == NEW_NOTEBOOK {
                    app.perform(Action::NewNotebook);
                }
                let kind = if id == NEW_NOTEBOOK { VIEW } else { id };
                let mut m = Menu::new(app, kind);
                let mut panes = vec![0];
                panes.extend(m.items.iter().filter_map(|it| {
                    if let Choice::Expand(p) = it.choice {
                        Some(p)
                    } else {
                        None
                    }
                }));
                let mut count = 0;
                for p in panes {
                    if p != 0 {
                        m.set_pane(p);
                    }
                    for (index, it) in m.items.iter().enumerate() {
                        let Box2(x, y, w, h) = it.rect;
                        if x < 206 && p != 0 {
                            continue;
                        }
                        assert!(
                            x >= 0 && y >= 0 && x + w <= m.bounds.2 && y + h <= m.bounds.3,
                            "{:?} {x} {y} {w} {h}",
                            it.choice
                        );
                        assert_eq!(m.hit(x + w / 2, y + h / 2), Some(index));
                        TARGET.set(((app.px(y + h / 2) << 16) | app.px(x + w / 2)) as _);
                        assert_ne!(SetTimer(app.hwnd, 395, 10, Some(press)), 0);
                        let result = choose(&m);
                        assert_eq!(result, Some(it.choice), "{} {index}", it.title);
                        count += 1;
                        if let Choice::Color(value) = it.choice {
                            app.set_color(id == MARK, Some(value));
                            let f = edit.format();
                            assert_eq!(if id == MARK { f.back } else { f.color }, rgb(value));
                        }
                    }
                }
                eprintln!("flyout {id}: {count} verified");
                if id == MARK {
                    app.command(CLEAR_MARK);
                    assert_eq!(app.marker.get(), None);
                }
                if id == COLOR {
                    app.command(AUTO_COLOR);
                    assert_eq!(app.ink.get(), None);
                }
            }
        })
    }
}
