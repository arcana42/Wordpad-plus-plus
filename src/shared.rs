//! Small helpers shared by the Windows and GTK frontends: link checks,
//! list labels, the Font and Size menus and the ribbon's layout.

/// The fonts the Font menu lists.
pub const FONTS: [&str; 14] = [
    "Arial", "Calibri", "Cambria", "Cascadia Mono", "Comic Sans MS", "Consolas", "Courier New",
    "Georgia", "Palatino Linotype", "Segoe UI", "Tahoma", "Times New Roman", "Trebuchet MS", "Verdana",
];
/// Whether a font is known to have no Chinese, Japanese or Korean.
pub fn latin(face: &str) -> bool {
    const MORE: [&str; 11] = ["Aptos", "Aptos Display", "Calibri Light", "Cambria Math", "Caladea", "Carlito", "Garamond", "Helvetica", "Liberation Sans", "Liberation Serif", "Liberation Mono"];
    FONTS.iter().chain(&MORE).any(|f| f.eq_ignore_ascii_case(face))
}
/// The sizes the Size menu lists, in points.
pub const SIZES: [i32; 17] = [8, 9, 10, 11, 12, 13, 14, 16, 18, 20, 22, 24, 28, 32, 36, 48, 72];

/// The next size up or down from this one, in points.
pub fn next_size(now: i32, larger: bool) -> i32 {
    let next = if larger { SIZES.iter().find(|n| **n > now) } else { SIZES.iter().rev().find(|n| **n < now) };
    next.copied().unwrap_or(if larger { now + 2 } else { now - 1 }).clamp(1, 1638)
}

/// The text color palette: theme colors, then standard colors.
pub const THEME: [u32; 60] = [
    0xffffff, 0x000000, 0xeeece1, 0x1f497d, 0x4f81bd, 0xc0504d, 0x9bbb59, 0x8064a2, 0x4bacc6,
    0xf79646, 0xf2f2f2, 0x808080, 0xddd9c3, 0xc6d9f1, 0xdbe5f1, 0xf2dcdb, 0xebf1de, 0xe4dfec,
    0xdbeef3, 0xfde9d9, 0xd9d9d9, 0x595959, 0xc4bd97, 0x8db3e2, 0xb8cce4, 0xe6b8b7, 0xd7e4bd,
    0xccc1da, 0xb7dee8, 0xfbd5b5, 0xbfbfbf, 0x404040, 0x948a54, 0x548dd4, 0x95b3d7, 0xd99694,
    0xc3d69b, 0xb2a2c7, 0x92cddc, 0xfac090, 0xa6a6a6, 0x262626, 0x494429, 0x17365d, 0x366092,
    0x953735, 0x76923c, 0x5f497a, 0x31859b, 0xe36c0a, 0x808080, 0x0d0d0d, 0x1d1b10, 0x0f243e,
    0x244062, 0x632523, 0x4f6128, 0x403152, 0x205867, 0x974806,
];
pub const STANDARD: [u32; 10] = [
    0xc00000, 0xff0000, 0xffc000, 0xffff00, 0x92d050, 0x00b050, 0x00b0f0, 0x0070c0, 0x002060,
    0x7030a0,
];
/// The highlighter's colors, which are also the pen colors for drawing on
/// notebook pages. Neon orange takes dark yellow's place.
pub const MARKERS: [u32; 15] = [
    0x000000, 0x00ff00, 0x00ffff, 0xff00ff, 0x0000ff, 0xff0000, 0x000080, 0x008080, 0x008000,
    0x800080, 0x800000, 0xff5f1f, 0x808080, 0xc0c0c0, 0xffff00,
];

/// Dark mode's color for the Table of Contents tab and the
/// sidebar rows that are selected or pointed at.
pub const DARK_ROW: u32 = 0x19191c;

/// Whether `url` is a web link Wordpad++ will open: http or https, with a
/// host and no user name, and nothing that could hide where it goes. Only
/// a deliberate user action can launch a URL.
pub fn valid(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !host.is_empty()
        && !host.contains('@')
        && url.len() <= 4096
        && !url.contains(['"', '\\', '<', '>', '{', '}'])
        && !url.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}
pub fn instruction(url: &str) -> String {
    format!("HYPERLINK \"{url}\"")
}

/// Bullet or ordinal for list style 1–6 (bullet, 1., a., A., i., I.).
pub fn list_label(style: u16, mut n: usize) -> String {
    let mut label = String::new();
    match style {
        1 => return "• ".into(),
        3 | 4 => {
            while n > 0 {
                n -= 1;
                label.insert(0, (b'a' + (n % 26) as u8) as char);
                n /= 26;
            }
        }
        5 | 6 if n <= 3999 => {
            for (v, s) in [
                (1000, "m"),
                (900, "cm"),
                (500, "d"),
                (400, "cd"),
                (100, "c"),
                (90, "xc"),
                (50, "l"),
                (40, "xl"),
                (10, "x"),
                (9, "ix"),
                (5, "v"),
                (4, "iv"),
                (1, "i"),
            ] {
                while n >= v {
                    label.push_str(s);
                    n -= v;
                }
            }
        }
        _ => label = n.to_string(),
    }
    if matches!(style, 4 | 6) {
        label.make_ascii_uppercase();
    }
    format!("{label}. ")
}

/// The ribbon's five groups for a window width, as (x, width). They keep
/// their proportions and stay centered past 1080 pixels.
pub fn ribbon_groups(w: i32) -> Vec<(i32, i32)> {
    let width = w.min(1080);
    let mut x = (w - width) / 2;
    [120, 244, 138, 206, 108]
        .into_iter()
        .map(|size| {
            let a = x;
            x += size * width / 816;
            (a, x - a)
        })
        .collect()
}

/// The labels in the ribbon for a PDF are smaller in a window narrower than this.
pub const PDF_ROOM: i32 = 850;
/// Lays out the ribbon for a PDF, by the names in `pdf::view::RIBBON`: what is
/// put on a page, how text looks, undo and the like, the pages, the view and
/// Find. `put` gets each tool as in `ribbon_boxes`.
pub fn pdf_ribbon_boxes(w: i32, mut put: impl FnMut(&'static str, i32, i32, i32, i32)) {
    let width = w.min(1080);
    let (mut x, mut sum) = ((w - width) / 2, 0);
    for (i, span) in [216, 148, 78, 202, 72, 100].into_iter().enumerate() {
        let left = x + 6;
        x += (sum + span) * width / 816 - sum * width / 816;
        sum += span;
        let width = x - left - 6;
        // A line of tools, each with its part of the width.
        let mut line = |y: i32, h: i32, from: i32, width: i32, tools: &[(&'static str, i32)]| {
            let all: i32 = tools.iter().map(|t| t.1).sum();
            let mut at = 0;
            for &(id, part) in tools {
                let (a, b) = (at * width / all, (at + part) * width / all);
                put(id, left + from + a, y, b - a, h);
                at += part;
            }
        };
        match i {
            0 => line(48, 69, 0, width, &[("table", 52), ("picture", 52), ("draw", 42), ("mark", 56)]),
            1 => {
                line(50, 29, 0, width - 52, &[("font", 1)]);
                line(50, 29, width - 50, 50, &[("size", 1)]);
                line(84, 31, 0, width, &[("bold", 1), ("italic", 1), ("underline", 1), ("strike", 1), ("color", 1)]);
            }
            2 => {
                line(46, 24, 0, width, &[("undo", 1), ("redo", 1)]);
                line(70, 24, 0, width, &[("copy", 1)]);
                line(94, 24, 0, width, &[("cut", 1)]);
            }
            3 => {
                let half = width * 51 / 100;
                for (j, id) in ["outdent", "indent", "align"].into_iter().enumerate() {
                    line(46 + j as i32 * 24, 24, 0, half, &[(id, 1)]);
                }
                for (j, id) in ["list", "spacing"].into_iter().enumerate() {
                    line(46 + j as i32 * 24, 24, half, width - half, &[(id, 1)]);
                }
            }
            _ => {
                let all = if i == 4 { ["date", "link", "object"] } else { ["find", "replace", "all"] };
                for (j, id) in all.into_iter().enumerate() {
                    line(46 + j as i32 * 24, 24, 0, width, &[(id, 1)]);
                }
            }
        }
    }
}

/// The ribbon's tools, named the way each frontend names them.
pub struct RibbonTools<K> {
    pub paste: K,
    pub paste_menu: K,
    pub cut: K,
    pub copy: K,
    pub font: K,
    pub size: K,
    pub heading: K,
    /// Bold, italic, underline, strikethrough, subscript, superscript, text
    /// color and highlight.
    pub format: [K; 8],
    /// Outdent, indent, list, spacing; alignment, undo, redo, clear.
    pub paragraph: [[K; 4]; 2],
    /// Picture, drawing and table, then date, link and object.
    pub insert: [K; 3],
    pub insert_small: [K; 3],
    /// Find, replace and select all.
    pub editing: [K; 3],
}

/// Lays out the ribbon for a window width: `put` gets each tool with its x,
/// y, width and height in ribbon pixels.
pub fn ribbon_boxes<K: Copy>(w: i32, t: &RibbonTools<K>, mut put: impl FnMut(K, i32, i32, i32, i32)) {
    for (i, (x, span)) in ribbon_groups(w).into_iter().enumerate() {
        let left = x + 6;
        let width = span - 12;
        let mut put = |id, x, y, w, h| put(id, left + x, y, w, h);
        match i {
            0 => {
                // Keep space for the full Copy label when the window narrows.
                let paste = (width * 45 / 100).min(width - 55);
                put(t.paste, 0, 48, paste, 52);
                put(t.paste_menu, 0, 100, paste, 18);
                put(t.cut, paste, 51, width - paste, 30);
                put(t.copy, paste, 83, width - paste, 30);
            }
            1 => {
                let step = width / 8;
                let name = width - 2 * step - 53;
                put(t.font, 0, 50, name, 29);
                put(t.size, name + 2, 50, 50, 29);
                put(t.heading, width - step * 2, 49, step * 2, 30);
                for (j, &id) in t.format.iter().enumerate() {
                    let x = j as i32 * width / 8;
                    put(id, x, 84, (j as i32 + 1) * width / 8 - x, 31);
                }
            }
            2 => {
                for (row, items) in t.paragraph.iter().enumerate() {
                    for (j, &id) in items.iter().enumerate() {
                        let x = j as i32 * width / 4;
                        put(id, x, 49 + row as i32 * 35, (j as i32 + 1) * width / 4 - x, 31);
                    }
                }
            }
            3 => {
                let cell = width / 5;
                for (j, &id) in t.insert.iter().enumerate() {
                    put(id, j as i32 * cell, 48, cell, 69);
                }
                for (j, &id) in t.insert_small.iter().enumerate() {
                    put(id, cell * 3, 46 + j as i32 * 24, width - cell * 3, 24);
                }
            }
            _ => {
                for (j, &id) in t.editing.iter().enumerate() {
                    put(id, 0, 46 + j as i32 * 24, width, 24);
                }
            }
        }
    }
}
