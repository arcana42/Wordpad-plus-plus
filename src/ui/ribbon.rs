//! Ribbon geometry is shared by drawing, menus and hit testing.
use super::*;
pub(super) fn add(out: &mut Vec<(u16, Box2)>, w: i32) {
    let tools = crate::shared::RibbonTools {
        paste: PASTE,
        paste_menu: PASTE_MENU,
        cut: CUT,
        copy: COPY,
        font: FONT,
        size: SIZE,
        heading: HEADING,
        format: [BOLD, ITALIC, UNDER, STRIKE, SUB, SUPER, COLOR, MARK],
        paragraph: [[OUTDENT, INDENT, LIST, SPACING], [ALIGN_MENU, UNDO, REDO, CLEAR_FORMAT]],
        insert: [PICTURE, DRAW, TABLE],
        insert_small: [DATE, LINK, OBJECTS],
        editing: [FIND, REPLACE_OPEN, ALL],
    };
    crate::shared::ribbon_boxes(w, &tools, |id, x, y, width, h| out.push((id, Box2(x, y, width - 1, h))));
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
