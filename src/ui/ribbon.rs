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
pub(super) unsafe fn button(c: &Canvas, id: u16, b: Box2, ink: u32, accent: u32, pdf: bool) -> bool {
    let small = b.2 < 51;
    let narrow = pdf && c.app.dimensions().0 < crate::shared::PDF_ROOM;
    let other = pdf_view::slot(id).filter(|_| pdf);
    if let Some((_, icon)) = other.filter(|o| !o.1.is_empty() && o.0.2.is_empty()) {
        // Just an icon.
        c.glyph(b, icon, 15, ink);
        return true;
    }
    let (icon, label) = match id {
        MARK if pdf => (tool(MARK).0, ""),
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
        _ if other.is_some_and(|o| !o.0.2.is_empty()) => ("", ""),
        _ => return false,
    };
    let (icon, label) = other.map_or((icon, label), |(slot, own)| (if own.is_empty() { icon } else { own }, slot.2));
    let Box2(x, y, width, h) = b;
    if matches!(id, PICTURE | DRAW | TABLE | PASTE | MARK) {
        let top = y + if id == PASTE { 0 } else { 7 };
        if id == TABLE && !pdf {
            let x = x + (width - 23) / 2;
            for j in 0..=3 {
                c.fill(Box2(x + j * 7, top + 6, 1, 19), accent);
                c.fill(Box2(x, top + 6 + j * 6, 22, 1), accent);
            }
        } else {
            // The color of the highlighter is under it.
            let (room, size) = if id == MARK { (27, 20) } else { (31, 23) };
            c.glyph(Box2(x, top, width, room), icon, size, accent)
        }
        c.label(
            Box2(x, top + 31, width, 21),
            label,
            if narrow || width < 36 { 10 } else { 12 },
            ink,
        );
    } else {
        let margin = if pdf { 20 } else { label_margin(id, width) };
        let small = small || pdf;
        c.glyph(
            Box2(x, y, margin, h),
            icon,
            if small { 12 } else { 14 },
            accent,
        );
        c.text(
            Box2(x + margin, y, width - margin, h),
            label,
            if narrow { 10 } else if small { 11 } else { 13 },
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
