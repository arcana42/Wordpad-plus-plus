//! Color emoji in the document. Windows Rich Edit draws text with GDI, which
//! shows emoji in a single color. After it paints, the emoji in view are
//! drawn again in color with Direct2D and DirectWrite, at the positions and
//! sizes Rich Edit reports through its Text Object Model.
use super::emoji::{method, release, set_brush, RectF, D2d};
use super::*;
use std::{collections::HashMap, ffi::c_void};
use windows_sys::core::GUID;

const EM_CHARFROMPOS: u32 = 0xD7;
const EM_POSFROMCHAR: u32 = 0xD6;

/// Code points in the Basic Multilingual Plane shown as emoji without a
/// variation selector (Unicode's Emoji_Presentation property).
const BMP_PRESENTATION: &[(u32, u32)] = &[
    (0x231A, 0x231B), (0x23E9, 0x23EC), (0x23F0, 0x23F0), (0x23F3, 0x23F3),
    (0x25FD, 0x25FE), (0x2614, 0x2615), (0x2648, 0x2653), (0x267F, 0x267F),
    (0x2693, 0x2693), (0x26A1, 0x26A1), (0x26AA, 0x26AB), (0x26BD, 0x26BE),
    (0x26C4, 0x26C5), (0x26CE, 0x26CE), (0x26D4, 0x26D4), (0x26EA, 0x26EA),
    (0x26F2, 0x26F3), (0x26F5, 0x26F5), (0x26FA, 0x26FA), (0x26FD, 0x26FD),
    (0x2705, 0x2705), (0x270A, 0x270B), (0x2728, 0x2728), (0x274C, 0x274C),
    (0x274E, 0x274E), (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797),
    (0x27B0, 0x27B0), (0x27BF, 0x27BF), (0x2B1B, 0x2B1C), (0x2B50, 0x2B50),
    (0x2B55, 0x2B55),
];

fn pictographic(c: u32) -> bool {
    matches!(c, 0x1F000..=0x1F0FF | 0x1F170..=0x1F19A | 0x1F200..=0x1F2FF | 0x1F300..=0x1F3FA | 0x1F400..=0x1FAFF)
        || BMP_PRESENTATION.iter().any(|&(a, b)| (a..=b).contains(&c))
}
fn modifier(c: u32) -> bool {
    (0x1F3FB..=0x1F3FF).contains(&c)
}

/// The emoji in `text` (UTF-16), as ranges of UTF-16 offsets. Each is one
/// emoji as shown: with its variation selector, skin tone, keycap mark, tags
/// or joined parts. Country flags are left out: Windows shows them as letters.
pub(crate) fn clusters(text: &[u16]) -> Vec<(usize, usize)> {
    // Most text has nothing at or above U+00A9 that could start an emoji
    // (surrogates included): skip the work.
    if !text.iter().any(|&u| u >= 0x00A9) {
        return vec![];
    }
    let chars: Vec<(usize, u32)> = {
        let mut out = vec![];
        let mut i = 0;
        for c in char::decode_utf16(text.iter().copied()) {
            let c = c.map_or(0xFFFD, |c| c as u32);
            out.push((i, c));
            i += if c > 0xFFFF { 2 } else { 1 };
        }
        out
    };
    let end_of = |k: usize| chars.get(k).map_or(text.len(), |c| c.0);
    let mut found = vec![];
    let mut k = 0;
    while k < chars.len() {
        let c = chars[k].1;
        let next = chars.get(k + 1).map(|c| c.1);
        // Text symbols become emoji with U+FE0F; digits, # and * with a keycap.
        let selector = next == Some(0xFE0F);
        let keycap = matches!(c, 0x23 | 0x2A | 0x30..=0x39) && selector && chars.get(k + 2).map(|c| c.1) == Some(0x20E3);
        let starts = keycap || (pictographic(c) && !modifier(c)) || (selector && c >= 0x00A9 && !matches!(c, 0x30..=0x39));
        if !starts {
            k += 1;
            continue;
        }
        let first = k;
        k += 1;
        loop {
            match chars.get(k).map(|c| c.1) {
                Some(0xFE0F | 0x20E3) => k += 1,
                Some(m) if modifier(m) => k += 1,
                Some(0xE0020..=0xE007F) => k += 1,
                Some(0x200D) if chars.get(k + 1).is_some_and(|n| pictographic(n.1) || n.1 >= 0x2000) => k += 2,
                _ => break,
            }
        }
        found.push((chars[first].0, end_of(k)));
    }
    found
}

/// The emoji in view in a Rich Edit control: start, end and the text.
pub(crate) unsafe fn visible(h: HWND) -> Vec<(usize, usize, Vec<u16>)> {
    let mut r: RECT = zeroed();
    GetClientRect(h, &mut r);
    let at = |x: i32, y: i32| {
        let p = POINT { x, y };
        SendMessageW(h, EM_CHARFROMPOS, 0, &p as *const POINT as isize).max(0) as usize
    };
    let (first, last) = (at(0, 0), at(r.right, r.bottom) + 2);
    if last <= first || last - first > 200_000 {
        return vec![];
    }
    let mut buf = vec![0u16; last - first + 1];
    #[repr(C)]
    struct TextRange {
        min: i32,
        max: i32,
        text: *mut u16,
    }
    let mut range = TextRange { min: first as i32, max: last as i32, text: buf.as_mut_ptr() };
    let n = SendMessageW(h, WM_USER + 75, 0, &mut range as *mut TextRange as isize).max(0) as usize;
    buf.truncate(n.min(buf.len()));
    clusters(&buf).into_iter().map(|(s, e)| (first + s, first + e, buf[s..e].to_vec())).collect()
}

thread_local! {
    static D2D: RefCell<Option<Option<D2d>>> = const { RefCell::new(None) };
    /// GDI ascent and descent of Segoe UI Emoji by pixel size.
    static METRICS: RefCell<HashMap<i32, (i32, i32)>> = RefCell::new(HashMap::new());
}

fn metrics(px: i32) -> (i32, i32) {
    METRICS.with(|m| {
        *m.borrow_mut().entry(px).or_insert_with(|| unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let f = font(px, 400, "Segoe UI Emoji");
            let old = SelectObject(dc, f);
            let mut tm: TEXTMETRICW = zeroed();
            GetTextMetricsW(dc, &mut tm);
            SelectObject(dc, old);
            DeleteObject(f);
            DeleteDC(dc);
            if tm.tmAscent > 0 { (tm.tmAscent, tm.tmDescent) } else { (px * 9 / 10, px * 3 / 10) }
        })
    })
}

/// Where an emoji sits: its box in client pixels and the font size in pixels.
pub(crate) struct Spot {
    pub rect: RECT,
    pub baseline: i32,
    pub px: i32,
    pub text: Vec<u16>,
}

/// A Rich Edit window's Text Object Model document, or null; the caller
/// releases it.
pub(super) unsafe fn document(h: HWND) -> *mut c_void {
    // EM_GETOLEINTERFACE, then ITextDocument.
    let mut ole: *mut c_void = null_mut();
    SendMessageW(h, WM_USER + 60, 0, &mut ole as *mut *mut c_void as isize);
    if ole.is_null() {
        return null_mut();
    }
    let id = GUID::from_u128(0x8cc497c0_a1df_11ce_8098_00aa0047be5d);
    let mut doc: *mut c_void = null_mut();
    let query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
        std::mem::transmute(method(ole, 0));
    let ok = query(ole, &id, &mut doc) >= 0;
    release(ole);
    if ok { doc } else { null_mut() }
}

/// Finds where Rich Edit drew each emoji, through its Text Object Model.
pub(crate) unsafe fn locate(app: &App, h: HWND, emoji: Vec<(usize, usize, Vec<u16>)>) -> Vec<Spot> {
    if emoji.is_empty() {
        return vec![];
    }
    let doc = document(h);
    if doc.is_null() {
        return vec![];
    }
    let range_of: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 =
        std::mem::transmute(method(doc, 24));
    let mut spots = vec![];
    for (start, end, text) in emoji {
        let mut range: *mut c_void = null_mut();
        if range_of(doc, start as i32, end as i32, &mut range) < 0 || range.is_null() {
            continue;
        }
        // GetPoint: tomStart or tomEnd (0), at the baseline, left edge.
        let point: unsafe extern "system" fn(*mut c_void, i32, *mut i32, *mut i32) -> i32 =
            std::mem::transmute(method(range, 54));
        let (mut x0, mut y0, mut x1, mut y1) = (0, 0, 0, 0);
        let placed = point(range, 32 | 24, &mut x0, &mut y0) >= 0 && point(range, 24, &mut x1, &mut y1) >= 0;
        // GetFont, then ITextFont::GetSize (points).
        let mut size = 0f32;
        let mut f: *mut c_void = null_mut();
        let get_font: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = std::mem::transmute(method(range, 18));
        if get_font(range, &mut f) >= 0 && !f.is_null() {
            let get_size: unsafe extern "system" fn(*mut c_void, *mut f32) -> i32 = std::mem::transmute(method(f, 46));
            get_size(f, &mut size);
            release(f);
        }
        release(range);
        if !(1.0..2000.0).contains(&size) {
            continue;
        }
        let px = (size * app.dpi as f32 * app.zoom.get() as f32 / 7200.).round() as i32;
        let (ascent, descent) = metrics(px.max(1));
        let (a, b) = if placed {
            let mut a = POINT { x: x0, y: y0 };
            let mut b = POINT { x: x1, y: y1 };
            ScreenToClient(h, &mut a);
            ScreenToClient(h, &mut b);
            (a, b)
        } else {
            // Without GetPoint, EM_POSFROMCHAR gives the top of the line;
            // put the baseline an emoji's ascent below it.
            let mut a: POINT = zeroed();
            let mut b: POINT = zeroed();
            SendMessageW(h, EM_POSFROMCHAR, &mut a as *mut POINT as usize, start as isize);
            SendMessageW(h, EM_POSFROMCHAR, &mut b as *mut POINT as usize, end as isize);
            if a.x == 0 && a.y == 0 && start > 0 {
                continue;
            }
            a.y += ascent;
            b.y += ascent;
            (a, b)
        };
        // A wrapped emoji ends on the next line: use its usual width.
        let right = if b.y == a.y && b.x > a.x { b.x } else { a.x + px * 6 / 5 };
        spots.push(Spot {
            rect: RECT { left: a.x, top: a.y - ascent, right, bottom: a.y + descent },
            baseline: a.y,
            px,
            text,
        });
    }
    release(doc);
    spots
}

/// Draws `spots` in color into `dc`, a 32-bit bitmap of `width` × `height`
/// whose pixels are `pixels`, over the single-color emoji Rich Edit drew.
/// Each box is painted afresh: the color behind the emoji (paper,
/// highlight or selection, read from the pixels) and the emoji in color.
/// Returns false if Direct2D isn't available.
pub(crate) unsafe fn draw(dc: HDC, width: i32, height: i32, pixels: &[u32], spots: &[Spot]) -> bool {
    D2D.with(|cell| {
        let mut cell = cell.borrow_mut();
        let d2d = cell.get_or_insert_with(|| D2d::new());
        let Some(d) = d2d.as_ref() else { return false };
        GdiFlush();
        let bind: unsafe extern "system" fn(*mut c_void, HDC, *const RECT) -> i32 =
            std::mem::transmute(method(d.target, 57));
        let begin: unsafe extern "system" fn(*mut c_void) = std::mem::transmute(method(d.target, 48));
        let clear: unsafe extern "system" fn(*mut c_void, *const super::emoji::Color) =
            std::mem::transmute(method(d.target, 47));
        let text: unsafe extern "system" fn(*mut c_void, *const u16, u32, *mut c_void, *const RectF, *mut c_void, u32, u32) =
            std::mem::transmute(method(d.target, 27));
        let end: unsafe extern "system" fn(*mut c_void, *mut u64, *mut u64) -> i32 =
            std::mem::transmute(method(d.target, 49));
        for s in spots {
            // Only the emoji's own box: the render target replaces every
            // pixel it is bound to.
            let r = RECT {
                left: s.rect.left.max(0),
                top: s.rect.top.max(0),
                right: s.rect.right.min(width),
                bottom: s.rect.bottom.min(height),
            };
            if r.right <= r.left || r.bottom <= r.top {
                continue;
            }
            let back = pixels[r.top as usize * width as usize + r.left as usize] & 0xFFFFFF;
            let Some(format) = d.format(s.px as f32, 400, "Segoe UI Emoji", 2 | 16) else { continue };
            if bind(d.target, dc, &r) < 0 {
                *d2d = None;
                return false;
            }
            begin(d.target);
            clear(d.target, &super::emoji::color(back));
            set_brush(d, 0);
            // DirectWrite puts the baseline the font's ascent below the top.
            let (ascent, _) = metrics(s.px.max(1));
            let (dx, dy) = (r.left as f32, r.top as f32);
            let layout = RectF {
                left: s.rect.left as f32 - s.px as f32 - dx,
                top: (s.baseline - ascent) as f32 - dy,
                right: s.rect.right as f32 + s.px as f32 - dx,
                bottom: (s.baseline - ascent) as f32 + s.px as f32 * 3. - dy,
            };
            // DrawText with D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT.
            text(d.target, s.text.as_ptr(), s.text.len() as u32, format, &layout, d.brush, 4, 0);
            if end(d.target, null_mut(), null_mut()) < 0 {
                *d2d = None;
                return false;
            }
        }
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(s: &str) -> Vec<String> {
        let w: Vec<u16> = s.encode_utf16().collect();
        clusters(&w).into_iter().map(|(a, b)| String::from_utf16(&w[a..b]).unwrap()).collect()
    }

    #[test]
    fn finds_emoji_clusters() {
        assert_eq!(found("Hi 😀 there 🍕!"), ["😀", "🍕"]);
        assert_eq!(found("👨‍👩‍👧 family, 👍🏽 ok"), ["👨‍👩‍👧", "👍🏽"]);
        assert_eq!(found("☀️ sun, ☀ text, ⚽ ball, ❤️ heart"), ["☀️", "⚽", "❤️"]);
        assert_eq!(found("1️⃣ and 1 and #"), ["1️⃣"]);
        assert_eq!(found("🏳️‍🌈 🏴‍☠️"), ["🏳️‍🌈", "🏴‍☠️"]);
        assert!(found("🇺🇸 plain © text").is_empty(), "flags and plain symbols stay as they are");
        assert_eq!(found("🏴󠁧󠁢󠁳󠁣󠁴󠁿"), ["🏴󠁧󠁢󠁳󠁣󠁴󠁿"]);
        // Offsets are UTF-16 units, as Rich Edit counts characters.
        let w: Vec<u16> = "é😀".encode_utf16().collect();
        assert_eq!(clusters(&w), [(1, 3)]);
    }

    #[test]
    fn locates_and_draws_emoji_in_the_document() {
        unsafe {
            crate::scroll::with_editor(|app| {
                ShowWindow(app.hwnd, SW_SHOW);
                let e = app.edit.get();
                SetWindowTextW(e.0, wide("Plain text, then 🎉 and 👍🏽.").as_ptr());
                let list = visible(e.0);
                assert_eq!(list.iter().map(|v| (v.0, v.1)).collect::<Vec<_>>(), [(17, 19), (24, 28)]);
                let spots = locate(app, e.0, list);
                assert_eq!(spots.len(), 2);
                for s in &spots {
                    assert!(s.px > 8 && s.rect.right > s.rect.left && s.rect.bottom > s.rect.top);
                }
                assert!(spots[1].rect.left > spots[0].rect.right, "in reading order");
                // Paint the editor the way the window does, into a bitmap.
                let mut r: RECT = zeroed();
                GetClientRect(e.0, &mut r);
                let screen = GetDC(e.0);
                let mem = CreateCompatibleDC(screen);
                let bmp = CreateCompatibleBitmap(screen, r.right, r.bottom);
                let old = SelectObject(mem, bmp);
                SendMessageW(e.0, WM_PRINTCLIENT, mem as usize, PRF_CLIENT as isize);
                // The paper away from the text stays white, and so does the
                // paper right beside each emoji.
                assert_eq!(GetPixel(mem, r.right - 5, r.bottom - 5) & 0xFFFFFF, 0xFFFFFF);
                for s in &spots {
                    assert_eq!(GetPixel(mem, s.rect.left, s.rect.top) & 0xFFFFFF, 0xFFFFFF);
                    assert_eq!(GetPixel(mem, s.rect.left, s.rect.bottom + 6) & 0xFFFFFF, 0xFFFFFF);
                }
                SelectObject(mem, old);
                DeleteObject(bmp);
                DeleteDC(mem);
                ReleaseDC(e.0, screen);
                SetWindowTextW(e.0, wide("").as_ptr());
            });
        }
    }
}
