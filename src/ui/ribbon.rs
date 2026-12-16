//! Ribbon geometry is shared by drawing, menus and hit testing.
use super::*;
pub(super) fn groups(w: i32) -> Vec<(i32, i32)> {
    let specs = [120, 244, 138, 206, 108];
    let width = w.min(1080);
    let mut x = (w - width) / 2;
    specs
        .into_iter()
        .map(|size| {
            let a = x;
            x += size * width / 816;
            (a, x - a)
        })
        .collect()
}
pub(super) fn add(out: &mut Vec<(u16, Box2)>, w: i32) {
    for (i, (x, span)) in groups(w).into_iter().enumerate() {
        let left = x + 6;
        let width = span - 12;
        let mut put = |id, x, y, width, h| out.push((id, Box2(left + x, y, width - 1, h)));
        match i {
            0 => {
                // Keep space for the full Copy label when the window narrows.
                let paste = (width * 45 / 100).min(width - 55);
                put(PASTE, 0, 48, paste, 52);
                put(PASTE_MENU, 0, 100, paste, 18);
                put(CUT, paste, 51, width - paste, 30);
                put(COPY, paste, 83, width - paste, 30);
            }
            1 => {
                let step = width / 8;
                let name = width - 2 * step - 53;
                put(FONT, 0, 50, name, 29);
                put(SIZE, name + 2, 50, 50, 29);
                put(HEADING, width - step * 2, 49, step * 2, 30);
                for (j, id) in [BOLD, ITALIC, UNDER, STRIKE, SUB, SUPER, COLOR, MARK]
                    .into_iter()
                    .enumerate()
                {
                    let x = j as i32 * width / 8;
                    put(id, x, 84, (j as i32 + 1) * width / 8 - x, 31);
                }
            }
            2 => {
                for (row, items) in [
                    [OUTDENT, INDENT, LIST, SPACING],
                    [ALIGN_MENU, UNDO, REDO, CLEAR_FORMAT],
                ]
                .into_iter()
                .enumerate()
                {
                    for (j, id) in items.into_iter().enumerate() {
                        let x = j as i32 * width / 4;
                        put(
                            id,
                            x,
                            49 + row as i32 * 35,
                            (j as i32 + 1) * width / 4 - x,
                            31,
                        );
                    }
                }
            }
            3 => {
                let cell = width / 5;
                for (j, id) in [PICTURE, DRAW, TABLE].into_iter().enumerate() {
                    put(id, j as i32 * cell, 48, cell, 69);
                }
                for (j, id) in [DATE, LINK, OBJECTS].into_iter().enumerate() {
                    put(id, cell * 3, 46 + j as i32 * 24, width - cell * 3, 24);
                }
            }
            _ => {
                for (j, id) in [FIND, REPLACE_OPEN, ALL].into_iter().enumerate() {
                    put(id, 0, 46 + j as i32 * 24, width, 24);
                }
            }
        }
    }
}
pub(super) unsafe fn separators(c: &Canvas, w: i32, line: u32) {
    for (x, _) in groups(w).into_iter().skip(1) {
        c.fill(Box2(x, 51, 1, 62), line);
    }
}
pub(super) unsafe fn button(c: &Canvas, id: u16, b: Box2, ink: u32, accent: u32) -> bool {
    let small = b.2 < 51;
    let (icon, label) = match id {
        PASTE => ("\u{e77f}", "Paste"),
        CUT => ("\u{e8c6}", "Cut"),
        COPY => ("\u{e8c8}", "Copy"),
        PICTURE => ("\u{eb9f}", "Image"),
        DRAW => ("\u{edfb}", "Draw"),
        TABLE => ("", "Table"),
        DATE => ("\u{e787}", "Date"),
        LINK => ("\u{e71b}", "Link"),
        OBJECTS => ("\u{e7b8}", "Object"),
        FIND => ("\u{e721}", "Find"),
        REPLACE_OPEN => ("\u{e8ab}", "Replace"),
        ALL => ("\u{e8b3}", "Select all"),
        _ => return false,
    };
    let Box2(x, y, width, h) = b;
    if matches!(id, PICTURE | DRAW | TABLE | PASTE) {
        let top = y + if id == PASTE { 0 } else { 7 };
        if id == TABLE {
            let x = x + (width - 23) / 2;
            for j in 0..=3 {
                c.fill(Box2(x + j * 7, top + 6, 1, 19), accent);
                c.fill(Box2(x, top + 6 + j * 6, 22, 1), accent);
            }
        } else {
            c.glyph(Box2(x, top, width, 31), icon, 23, accent)
        }
        c.label(
            Box2(x, top + 31, width, 21),
            label,
            if width < 36 { 10 } else { 12 },
            ink,
        );
    } else {
        let margin = label_margin(id, width);
        c.glyph(
            Box2(x, y, margin, h),
            icon,
            if small { 12 } else { 14 },
            accent,
        );
        c.text(
            Box2(x + margin, y, width - margin, h),
            label,
            if small { 11 } else { 13 },
            ink,
            400,
            "Segoe UI",
            DT_LEFT,
        );
    }
    true
}
fn label_margin(id: u16, width: i32) -> i32 {
    if matches!(id, CUT | COPY) {
        (width - 35).clamp(17, 24)
    } else if width < 51 {
        17
    } else {
        24
    }
}

#[test]
fn copy_label_fits_at_display_scales() {
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        assert!(!dc.is_null());
        for dpi in [96, 120, 144, 168, 192, 216, 240, 288] {
            let px = |n: i32| (n * dpi + 48) / 96;
            let face = font(px(13), 400, "Segoe UI");
            let old = SelectObject(dc, face);
            let mut extent: SIZE = zeroed();
            assert_ne!(GetTextExtentPoint32W(dc, w!("Copy"), 4, &mut extent), 0);
            for width in MIN_WIDTH..=1080 {
                let mut buttons = Vec::new();
                add(&mut buttons, width);
                let b = buttons.iter().find(|v| v.0 == COPY).unwrap().1;
                let available = px(b.0 + b.2) - px(b.0 + label_margin(COPY, b.2));
                assert!(
                    available >= extent.cx,
                    "{width}px at {dpi} DPI: {available} < {}",
                    extent.cx
                );
            }
            SelectObject(dc, old);
            DeleteObject(face);
        }
        DeleteDC(dc);
    }
}
