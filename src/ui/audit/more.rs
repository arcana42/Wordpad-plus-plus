use super::*;

#[test]
fn crowded_sections_and_sidebar_scroll() {
    unsafe {
        window(|app| {
            let mut sections = Vec::new();
            for index in 0..32 {
                let mut s = onenote::new_notebook().remove(0);
                s.name = format!("Section number {index}");
                sections.push(s);
            }
            for n in 0..39 {
                sections[31]
                    .pages
                    .push(onenote::blank_page(&format!("Page {n}")));
            }
            app.install_notebook(None, sections, None, (0, 0));
            MoveWindow(app.hwnd, -12000, -12000, app.px(800), app.px(565), 0);
            app.show_section(31);
            let width = app.dimensions().0;
            let tabs: Vec<_> = app
                .buttons()
                .into_iter()
                .filter(|(id, _)| (SECTION_FIRST..=SECTION_LAST).contains(id))
                .collect();
            let (_, b) = tabs.iter().find(|(i, _)| *i == SECTION_FIRST + 31).unwrap();
            assert!(b.0 + b.2 <= width, "active tab outside the window");
            for pair in tabs.windows(2) {
                assert_eq!(pair[0].1 .0 + pair[0].1 .2, pair[1].1 .0);
            }
            let mut p = point(app, PAGE_FIRST);
            ClientToScreen(app.hwnd, &mut p);
            let wheel = |delta: i32| {
                app.wheel_pages(&MSG {
                    hwnd: app.hwnd,
                    message: WM_MOUSEWHEEL,
                    wParam: (delta << 16) as _,
                    lParam: ((p.y << 16) | (p.x & 65535)) as _,
                    ..zeroed()
                })
            };
            assert!(wheel(-120));
            assert!(app.page_scroll.get() > 0);
            assert!(wheel(120));
            assert_eq!(app.page_scroll.get(), 0);
            app.command(PAGE_FIRST + 39);
            point(app, PAGE_FIRST + 39);
            let p = point(app, SECTION_FIRST + 30);
            app.hover.set(app.hit(p));
            app.show_tip();
            app.hide_tip();
            click(app, SECTION_FIRST + 30);
            assert_eq!(app.section.get(), 30);
        })
    }
}
#[test]
fn print_capture_includes_all_pages() {
    unsafe {
        window(|app| {
            let mut s = onenote::new_notebook();
            s[0].pages.push(onenote::blank_page("Unopened second page"));
            app.install_notebook(None, s, None, (0, 0));
            let main = app.edit.get();
            assert!(app.click_paper(main, POINT { x: 210, y: 180 }));
            line(app.typing_editor(), "Extra text box");
            let Content::Document(doc) = app.capture("pdf").unwrap() else {
                panic!()
            };
            let text = format!("{doc:?}");
            assert!(text.contains("Unopened second page") && text.contains("Extra text box"));
        })
    }
}
