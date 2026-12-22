//! Windows Rich Edit 4.1. RichEdit.h uses four-byte structure packing.
use super::*;
use std::{io::Read, slice};

pub const BOLD: u32 = 1;
pub const ITALIC: u32 = 2;
pub const UNDERLINE: u32 = 4;
pub const STRIKE: u32 = 8;
pub const SUBSCRIPT: u32 = 0x10000;
pub const SUPERSCRIPT: u32 = 0x20000;
const SCRIPT: u32 = SUBSCRIPT | SUPERSCRIPT;
const FACE: u32 = 0x20000000;
const SIZE: u32 = 0x80000000;
const COLOR: u32 = 0x40000000;
const BACK: u32 = 0x04000000;
pub const REDO: u32 = WM_USER + 84;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Format {
    cb: u32,
    mask: u32,
    pub effects: u32,
    pub height: i32,
    offset: i32,
    pub color: u32,
    charset: u8,
    pitch: u8,
    pub face: [u16; 32],
    weight: u16,
    spacing: i16,
    pub back: u32,
    locale: u32,
    reserved: u32,
    style: i16,
    kerning: u16,
    underline: u8,
    animation: u8,
    revision: u8,
    pad: u8,
}
impl Default for Format {
    fn default() -> Self {
        Self {
            cb: size_of::<Self>() as _,
            ..unsafe { zeroed() }
        }
    }
}
impl Format {
    pub fn active(&self, bit: u32) -> bool {
        self.mask & self.effects & bit != 0
    }
    pub fn name(&self) -> String {
        if self.mask & FACE == 0 {
            "Mixed".into()
        } else {
            unwide(&self.face)
        }
    }
    pub fn point(&self) -> String {
        if self.mask & SIZE == 0 {
            "—".into()
        } else {
            format!("{}", self.height as f32 / 20.)
        }
    }
    fn set_face(&mut self, name: &str) {
        for (out, c) in self.face.iter_mut().take(31).zip(name.encode_utf16()) {
            *out = c;
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Para {
    cb: u32,
    mask: u32,
    pub numbering: u16,
    reserved: u16,
    pub left: i32,
    pub right: i32,
    pub offset: i32,
    pub align: u16,
    pub tabs: i16,
    pub stops: [i32; 32],
    pub before: i32,
    pub after: i32,
    spacing: i32,
    style: i16,
    spacing_rule: u8,
    outline: u8,
    // PARAFORMAT2 stores the two shading words before numbering.
    shading: u16,
    pattern: u16,
    start: u16,
    number_style: u16,
    number_tab: u16,
    border_space: u16,
    border_width: u16,
    borders: u16,
}

impl Para {
    pub fn alignment_id(&self) -> Option<u16> {
        // PFM_ALIGNMENT is absent for selections with mixed alignments.
        if self.mask & 8 == 0 {
            return None;
        }
        match self.align {
            1 => Some(LEFT),
            2 => Some(RIGHT),
            3 => Some(CENTER),
            4 => Some(JUSTIFY),
            _ => None,
        }
    }
    pub fn spacing_id(&self) -> u16 {
        match (self.spacing_rule, self.spacing) {
            (0, _) | (5, 20) => SINGLE,
            (5, 23) => LINE_115,
            (1, _) | (5, 30) => LINE_150,
            (2, _) | (5, 40) => DOUBLE,
            _ => 0,
        }
    }
}
#[repr(C, packed(4))]
struct Stream {
    cookie: usize,
    error: u32,
    callback: unsafe extern "system" fn(usize, *mut u8, i32, *mut i32) -> u32,
}
unsafe extern "system" fn input(cookie: usize, data: *mut u8, len: i32, count: *mut i32) -> u32 {
    let source = &mut *(cookie as *mut &[u8]);
    *count = source
        .read(slice::from_raw_parts_mut(data, len as usize))
        .unwrap_or(0) as i32;
    0
}
unsafe extern "system" fn output(cookie: usize, data: *mut u8, len: i32, count: *mut i32) -> u32 {
    let target = &mut *(cookie as *mut Vec<u8>);
    if target.len() + len as usize > 64 * 1024 * 1024 {
        return 1;
    }
    target.extend_from_slice(slice::from_raw_parts(data, len as usize));
    *count = len;
    0
}

#[repr(C)]
#[derive(Default, Copy, Clone)]
pub(crate) struct Range {
    pub start: i32,
    pub end: i32,
}

/// Where the paragraph holding `at` starts. The end of a table row can be
/// two characters.
pub(crate) fn paragraph_start(raw: &[u16], at: usize) -> usize {
    raw[..at].iter().rposition(|v| matches!(*v, 10 | 13)).map_or(0, |n| n + 1)
}

#[derive(Clone, Copy)]
pub struct Editor(pub HWND);
impl Editor {
    pub unsafe fn create(parent: HWND, content: files::Content) -> files::Result<Self> {
        Self::create_with_width(parent, content, 9000)
    }
    unsafe fn create_with_width(
        parent: HWND,
        content: Content,
        width: usize,
    ) -> files::Result<Self> {
        let h = CreateWindowExW(
            0,
            w!("RICHEDIT50W"),
            null(),
            WS_CHILD
                | WS_CLIPSIBLINGS
                | (ES_WANTRETURN | ES_MULTILINE | ES_AUTOVSCROLL | ES_NOHIDESEL) as u32,
            0,
            0,
            400,
            400,
            parent,
            1000 as _,
            GetModuleHandleW(null()),
            null(),
        );
        if h.is_null() {
            return Err("Windows Rich Edit could not start.".into());
        }
        let e = Self(h);
        tools::enable_storage(e);
        e.msg(WM_USER + 53, 0, 64 * 1024 * 1024); // EM_EXLIMITTEXT
        // Regular text: Wine's Rich Edit would otherwise start in bold. Plain
        // text and new documents use the remembered font; documents set
        // their own fonts, so they keep Calibri 12 as their base.
        let prefs = crate::prefs::get();
        let (face, height) = match content {
            files::Content::Plain(_) => (prefs.face.as_str(), prefs.size),
            _ => ("Calibri", 240),
        };
        let mut fmt = Format {
            mask: FACE | SIZE | COLOR | 15,
            height,
            effects: COLOR,
            ..Default::default()
        };
        fmt.set_face(face);
        e.msg(WM_USER + 68, 0, ptr(&fmt));
        let ok = match content {
            files::Content::Plain(text) => SetWindowTextW(h, wide(&text).as_ptr()) != 0,
            files::Content::Document(doc) => e.install_document(doc, width),
            files::Content::Rich(bytes) => e.stream_rtf(&bytes, false),
        };
        if !ok {
            DestroyWindow(h);
            return Err("Could not load all of the document into Rich Edit.".into());
        }
        e.msg(EM_SETSEL, 0, 0);
        e.msg(EM_EMPTYUNDOBUFFER, 0, 0);
        e.msg(EM_SETMODIFY, 0, 0);
        e.msg(WM_USER + 69, 0, 1 | 4 | 0x80000); // ENM_CHANGE | ENM_SCROLL | ENM_SELCHANGE
        Ok(e)
    }
    pub unsafe fn msg(self, msg: u32, w: usize, l: isize) -> isize {
        SendMessageW(self.0, msg, w, l)
    }
    pub unsafe fn export(self, plain: bool) -> files::Result<files::Content> {
        if plain {
            return self.visible_text().map(Content::Plain);
        }
        self.rtf(2)
    }
    pub unsafe fn rtf(self, format: usize) -> files::Result<Content> {
        let mut bytes: Vec<u8> = Vec::new();
        let mut stream = Stream {
            cookie: &mut bytes as *mut _ as _,
            error: 0,
            callback: output,
        };
        self.msg(WM_USER + 74, format, mut_ptr(&mut stream));
        if stream.error != 0 || !bytes.starts_with(br"{\rtf") {
            return Err("Could not export rich text. The document may exceed 64 MiB.".into());
        }
        Ok(files::Content::Rich(bytes))
    }
    // Let Rich Edit handle wrapped lines, selections and table cells. Only
    // scroll an extra line if the caret didn't already scroll the viewport.
    pub unsafe fn vertical_arrow(self, key: u16, flags: isize) {
        let first = self.msg(EM_GETFIRSTVISIBLELINE, 0, 0);
        self.msg(WM_KEYDOWN, key as _, flags);
        if self.msg(EM_GETFIRSTVISIBLELINE, 0, 0) == first {
            self.msg(EM_LINESCROLL, 0, if key == VK_DOWN { 1 } else { -1 });
            self.msg(EM_SCROLLCARET, 0, 0);
        }
    }
    pub unsafe fn replace_pictures(
        self,
        slot: i16,
        pictures: &[layout::Picture],
    ) -> files::Result<()> {
        let mut selection = Range::default();
        self.msg(WM_USER + 52, 0, mut_ptr(&mut selection));
        let raw = self.raw_text()?;
        let caret = (selection.start as usize).min(raw.len());
        let start = paragraph_start(&raw, caret);
        let end = start + raw[start..].iter().take_while(|v| **v == 0xfffc).count();
        if raw[end..]
            .iter()
            .take_while(|v| **v != 13)
            .any(|v| *v == 0xfffc)
        {
            return Err(
                "Move this picture to the beginning of the paragraph before resizing it.".into(),
            );
        }
        if pictures.iter().map(|p| p.data.len()).sum::<usize>() > 64 * 1024 * 1024 {
            return Err("Too many pictures in this paragraph.".into());
        }
        self.msg(EM_SETSEL, start, end as _);
        if pictures.is_empty() {
            self.msg(EM_REPLACESEL, 1, w!("") as _);
        } else {
            let mut p = odt::Paragraph::default();
            p.extra.images = pictures.to_vec();
            if !self.stream_rtf(&structure::fragment(&p), true) {
                return Err("Unable to insert the picture.".into());
            }
        }
        let next = start + pictures.len() + caret.saturating_sub(end);
        self.msg(EM_SETSEL, next, next as _);
        self.set_slot(slot);
        Ok(())
    }
    pub unsafe fn set_slot(self, slot: i16) {
        let mut p = self.para();
        p.style = slot;
        p.mask = 0x400;
        self.msg(WM_USER + 71, 0, ptr(&p));
        self.msg(EM_SETMODIFY, 1, 0);
    }
    pub unsafe fn selection(self) -> Range {
        let mut r = Range::default();
        self.msg(WM_USER + 52, 0, mut_ptr(&mut r)); // EM_EXGETSEL
        r
    }
    pub unsafe fn slot(self) -> i16 {
        self.para().style
    }
    pub unsafe fn dirty(self) -> bool {
        self.msg(EM_GETMODIFY, 0, 0) != 0
    }
    pub unsafe fn format(self) -> Format {
        let mut f = Format::default();
        self.msg(WM_USER + 58, 1, mut_ptr(&mut f));
        f
    }
    unsafe fn apply(self, f: Format) {
        self.msg(WM_USER + 68, 1, ptr(&f));
    }
    pub unsafe fn clear_format(self) {
        let mut f = Format {
            mask: FACE | SIZE | COLOR | BACK | BOLD | ITALIC | STRIKE | UNDERLINE | SCRIPT,
            effects: COLOR | BACK,
            height: 240,
            ..Default::default()
        };
        f.set_face("Calibri");
        self.apply(f);
    }
    pub unsafe fn heading(self, level: usize) {
        // Rich Edit positions are UTF-16 offsets. Exclude the next paragraph
        // when a selection ends just after the paragraph mark.
        let Ok(text) = self.raw_text() else { return };
        let mut sel = Range::default();
        self.msg(WM_USER + 52, 0, mut_ptr(&mut sel));
        let a = (sel.start as usize).min(text.len());
        let b = (sel.end as usize).min(text.len());
        let boundary = |v: &u16| matches!(*v, 7 | 13);
        let start = text[..a].iter().rposition(boundary).map_or(0, |n| n + 1);
        let end = if b > a && boundary(&text[b - 1]) {
            b
        } else {
            b + text[b..]
                .iter()
                .position(boundary)
                .unwrap_or(text.len() - b)
        };
        if start != a || end != b {
            self.msg(EM_SETSEL, start, end as _);
        }
        self.apply(Format {
            mask: SIZE | BOLD,
            effects: if level == 0 { 0 } else { BOLD },
            height: [240, 480, 400, 340, 300, 260, 240][level],
            ..Default::default()
        });
        if start != a || end != b {
            self.msg(WM_USER + 55, 0, ptr(&sel));
        }
    }
    pub unsafe fn toggle(self, bit: u32) {
        self.apply(Format {
            mask: bit,
            effects: if self.format().active(bit) { 0 } else { bit },
            ..Default::default()
        })
    }
    pub unsafe fn font(self, name: &str) {
        let mut f = Format {
            mask: FACE,
            ..Default::default()
        };
        f.set_face(name);
        self.apply(f);
    }
    pub unsafe fn size(self, pt: i32) {
        self.apply(Format {
            mask: SIZE,
            height: pt * 20,
            ..Default::default()
        });
    }
    /// Show the font dialog and apply the choice. Returns the face and size
    /// in twips that were chosen.
    pub unsafe fn font_dialog(self, owner: HWND) -> Option<(String, i32)> {
        let f = self.format();
        let mut lf: LOGFONTW = zeroed();
        lf.lfFaceName = f.face;
        lf.lfHeight = -(f.height * GetDpiForWindow(owner) as i32 / 1440);
        lf.lfWeight = if f.active(BOLD) { 700 } else { 400 };
        lf.lfItalic = f.active(ITALIC) as u8;
        let mut cf: CHOOSEFONTW = zeroed();
        cf.lStructSize = size_of::<CHOOSEFONTW>() as _;
        cf.hwndOwner = owner;
        cf.lpLogFont = &mut lf;
        cf.Flags = CF_INITTOLOGFONTSTRUCT | CF_SCREENFONTS | CF_NOVERTFONTS;
        if ChooseFontW(&mut cf) == 0 {
            return None;
        }
        self.apply(Format {
            mask: FACE | SIZE | BOLD | ITALIC,
            face: lf.lfFaceName,
            height: cf.iPointSize * 2,
            effects: u32::from(lf.lfWeight >= 600) | (u32::from(lf.lfItalic != 0) << 1),
            ..Default::default()
        });
        let end = lf.lfFaceName.iter().position(|&c| c == 0).unwrap_or(32);
        Some((
            String::from_utf16_lossy(&lf.lfFaceName[..end]),
            cf.iPointSize * 2,
        ))
    }
    pub unsafe fn paint_color(self, highlight: bool, value: u32) {
        self.apply(Format {
            mask: if highlight { BACK } else { COLOR },
            color: rgb(value),
            back: rgb(value),
            ..Default::default()
        });
    }
    pub unsafe fn choose_color(self, owner: HWND, initial: u32) -> Option<u32> {
        let mut palette = [
            0x0d9488, 0x1e293b, 0x475569, 0x2563eb, 0x9333ea, 0xdb2777, 0xdc2626, 0xea580c,
            0xccfbf1, 0xffffff, 0xe2e8f0, 0xdbeafe, 0xe9d5ff, 0xfce7f3, 0xfee2e2, 0xfef08a,
        ]
        .map(rgb);
        let mut cc: CHOOSECOLORW = zeroed();
        cc.lStructSize = size_of::<CHOOSECOLORW>() as _;
        cc.hwndOwner = owner;
        cc.lpCustColors = palette.as_mut_ptr();
        cc.Flags = CC_FULLOPEN | CC_RGBINIT;
        cc.rgbResult = rgb(initial);
        (ChooseColorW(&mut cc) != 0).then(|| rgb(cc.rgbResult))
    }
    pub unsafe fn para(self) -> Para {
        let mut p: Para = zeroed();
        p.cb = size_of::<Para>() as _;
        self.msg(WM_USER + 61, 0, mut_ptr(&mut p));
        p
    }
    pub unsafe fn indent(self, twips: i32) {
        let mut p = self.para();
        p.mask = 1;
        p.left = twips;
        self.msg(WM_USER + 71, 0, ptr(&p));
    }
    pub unsafe fn format_command(self, id: u16) {
        match id {
            GROW | SHRINK => {
                let current = self.format().height / 20;
                let next = if id == GROW {
                    SIZES
                        .iter()
                        .copied()
                        .find(|n| *n > current)
                        .unwrap_or(current + 2)
                } else {
                    SIZES
                        .iter()
                        .rev()
                        .copied()
                        .find(|n| *n < current)
                        .unwrap_or(current - 1)
                };
                self.size(next.clamp(1, 1638));
            }
            SUB | SUPER => {
                let bit = if id == SUB { SUBSCRIPT } else { SUPERSCRIPT };
                self.apply(Format {
                    mask: SCRIPT,
                    effects: if self.format().active(bit) { 0 } else { bit },
                    ..Default::default()
                });
            }
            AUTO_COLOR | CLEAR_MARK => {
                let mask = if id == AUTO_COLOR { COLOR } else { BACK };
                self.apply(Format {
                    mask,
                    effects: mask,
                    ..Default::default()
                });
            }
            PASTE_TEXT => {
                self.msg(WM_USER + 64, 13, 0);
            }
            _ => {
                let mut p = self.para();
                match id {
                    SINGLE..=DOUBLE => {
                        p.mask = 0x100;
                        p.spacing_rule = 5;
                        p.spacing = [20, 23, 30, 40][(id - SINGLE) as usize];
                    }
                    AFTER => {
                        p.mask = 0x80;
                        p.after = if p.after == 200 { 0 } else { 200 };
                    }
                    LIST_NONE..=LIST_LAST => {
                        p.mask = 0x20 | 4 | 0x2000 | 0x8000;
                        p.numbering = id - LIST_NONE;
                        p.offset = if p.numbering == 0 { 0 } else { 360 };
                        p.number_style = 0x200;
                        p.start = 1;
                    }
                    _ => return,
                }
                self.msg(WM_USER + 71, 0, ptr(&p));
            }
        }
    }
    pub unsafe fn paragraph_settings(self, values: [i32; 5], tabs: &[i32]) {
        let mut p = self.para();
        p.mask = 1 | 2 | 4 | 16 | 64 | 128;
        let [left, right, first, before, after] = values;
        p.left = left + first;
        p.offset = -first;
        p.right = right;
        p.before = before;
        p.after = after;
        // Retain imported tab alignment and leader bits when only indents or spacing change.
        if p.stops[..p.tabs.clamp(0, 32) as usize]
            .iter()
            .map(|v| v & 0xffffff)
            .eq(tabs.iter().copied())
        {
            p.mask &= !16;
        } else {
            p.tabs = tabs.len() as i16;
            p.stops.fill(0);
            p.stops[..tabs.len()].copy_from_slice(tabs);
        }
        self.msg(WM_USER + 71, 0, ptr(&p));
    }
    /// Puts `title` in the page's title line, its first paragraph, if that
    /// shows `old`, in the line's own formatting, as one step to undo.
    pub unsafe fn retitle(self, old: &str, title: &str) -> bool {
        let Ok(text) = self.raw_text() else { return false };
        let end = text.iter().position(|&c| c == 13 || c == 11 || c == 0).unwrap_or(text.len());
        if !String::from_utf16_lossy(&text[..end]).trim().eq_ignore_ascii_case(old.trim()) {
            return false;
        }
        let mut sel = Range::default();
        self.msg(WM_USER + 52, 0, mut_ptr(&mut sel));
        self.msg(WM_USER + 55, 0, ptr(&Range { start: 0, end: end as i32 }));
        // The new text takes the format of the line's first character.
        self.msg(EM_REPLACESEL, 1, wide(title).as_ptr() as _);
        // Keep the caret where it was, moved along with the text after it.
        let delta = title.encode_utf16().count() as i32 - end as i32;
        let shift = |v: i32| if v >= end as i32 { v + delta } else { v.min(end as i32 + delta) };
        self.msg(WM_USER + 55, 0, ptr(&Range { start: shift(sel.start), end: shift(sel.end) }));
        true
    }
    pub unsafe fn replace_all(self, needle: &str, value: &str) -> usize {
        if needle.is_empty() {
            return 0;
        }
        #[repr(C)]
        struct Search {
            range: Range,
            text: *const u16,
            found: Range,
        }
        let text = wide(needle);
        let replace = wide(value);
        let mut search = Search {
            range: Range { start: 0, end: -1 },
            text: text.as_ptr(),
            found: Range::default(),
        };
        let mut count = 0;
        let mask = self.msg(WM_USER + 69, 0, 0);
        let shown = self.pause_drawing();
        while self.msg(WM_USER + 124, 1, mut_ptr(&mut search)) >= 0 {
            self.msg(WM_USER + 55, 0, ptr(&search.found));
            self.msg(EM_REPLACESEL, 1, replace.as_ptr() as _);
            let mut sel = Range::default();
            self.msg(WM_USER + 52, 0, mut_ptr(&mut sel));
            if sel.start != sel.end {
                break;
            }
            search.range.start = sel.end;
            count += 1;
        }
        self.msg(WM_USER + 69, 0, mask);
        self.resume_drawing(shown);
        InvalidateRect(self.0, null(), 0);
        count
    }
    /// Stops drawing a visible editor, and returns whether it was visible.
    /// A hidden one is left alone: restarting drawing sets WS_VISIBLE,
    /// which would show a hidden notebook page's editor over the shown one.
    unsafe fn pause_drawing(self) -> bool {
        let visible = GetWindowLongW(self.0, GWL_STYLE) as u32 & WS_VISIBLE != 0;
        if visible {
            self.msg(WM_SETREDRAW, 0, 0);
        }
        visible
    }
    unsafe fn resume_drawing(self, visible: bool) {
        if visible {
            self.msg(WM_SETREDRAW, 1, 0);
        }
    }
    pub unsafe fn paragraph(self, id: u16) {
        let mut p = self.para();
        match id {
            LEFT | CENTER | RIGHT | JUSTIFY => {
                p.mask = 8;
                p.align = match id {
                    LEFT => 1,
                    CENTER => 3,
                    RIGHT => 2,
                    _ => 4,
                };
            }
            BULLET => {
                p.mask = 0x20 | 4;
                p.numbering = if p.numbering == 1 { 0 } else { 1 };
                p.offset = p.numbering as i32 * 360;
            }
            INDENT | OUTDENT => {
                p.mask = 1;
                p.left = (p.left + if id == INDENT { 360 } else { -360 }).clamp(0, 7200);
            }
            _ => return,
        }
        self.msg(WM_USER + 71, 0, ptr(&p));
    }
    pub unsafe fn find(self, needle: &str, replace: Option<&str>) -> bool {
        #[repr(C)]
        struct Find {
            search: Range,
            text: *const u16,
            found: Range,
        }
        if needle.is_empty() {
            return false;
        }
        let text = wide(needle);
        let mut sel = Range::default();
        self.msg(WM_USER + 52, 0, mut_ptr(&mut sel));
        let mut f = Find {
            search: sel,
            text: text.as_ptr(),
            found: Range::default(),
        };
        if let Some(value) = replace {
            if sel.end > sel.start
                && self.msg(WM_USER + 124, 1, mut_ptr(&mut f)) >= 0
                && f.found.start == sel.start
                && f.found.end == sel.end
            {
                self.msg(EM_REPLACESEL, 1, wide(value).as_ptr() as _);
                self.msg(WM_USER + 52, 0, mut_ptr(&mut sel));
            }
        }
        for start in [sel.end, 0] {
            f.search = Range { start, end: -1 };
            if self.msg(WM_USER + 124, 1, mut_ptr(&mut f)) >= 0 {
                self.msg(WM_USER + 55, 0, ptr(&f.found));
                self.msg(EM_SCROLLCARET, 0, 0);
                return true;
            }
        }
        false
    }
}

// Convert through Unicode runs directly so ODT and DOCX exports do not need Writer.
impl Editor {
    pub unsafe fn export_for(self, ext: &str) -> files::Result<Content> {
        if !matches!(ext, "odt" | "docx" | "pdf") {
            return self.export(files::is_text(ext));
        }
        let mut selection = Range::default();
        let mut scroll: POINT = zeroed();
        self.msg(WM_USER + 52, 0, mut_ptr(&mut selection));
        self.msg(WM_USER + 221, 0, mut_ptr(&mut scroll));
        let mask = self.msg(WM_USER + 69, 0, 0);
        let shown = self.pause_drawing();
        let text = self.capture();
        self.msg(WM_USER + 55, 0, ptr(&selection));
        self.msg(WM_USER + 222, 0, ptr(&scroll));
        self.msg(WM_USER + 69, 0, mask);
        self.resume_drawing(shown);
        InvalidateRect(self.0, null(), 0);
        text.map(Content::Document)
    }

    pub unsafe fn visible_text(self) -> files::Result<String> {
        // GT_USECRLF | GT_NOHIDDENTEXT excludes hidden hyperlink instructions.
        Ok(String::from_utf16_lossy(&self.text_units(9)?))
    }
    pub unsafe fn raw_text(self) -> files::Result<Vec<u16>> {
        self.text_units(4)
    }
    unsafe fn text_units(self, flags: u32) -> files::Result<Vec<u16>> {
        // GETTEXTEX returns a single UTF-16 CR between paragraphs, matching selection offsets.
        #[repr(C)]
        struct GetText {
            bytes: u32,
            flags: u32,
            codepage: u32,
            default_char: usize,
            used_default: usize,
        }
        let mut buf = vec![0u16; self.msg(WM_USER + 95, ptr(&[8u32, 1200]) as _, 0) as usize + 1];
        if flags == 9 {
            buf.resize(buf.len() * 2, 0);
        }
        let req = GetText {
            bytes: (buf.len() * 2) as u32,
            flags,
            codepage: 1200,
            default_char: 0,
            used_default: 0,
        };
        let len = self.msg(WM_USER + 94, ptr(&req) as _, buf.as_mut_ptr() as _);
        if len < 0 || (flags == 4 && len as usize + 1 != buf.len()) {
            return Err("Unable to read all the document text.".into());
        }
        buf.truncate(len as usize);
        // Wine's Rich Edit gives a picture as a space: mark it as Windows does.
        if flags == 4 && crate::raster::wine() {
            for cp in tools::object_positions(self) {
                if let Some(u @ 32) = buf.get_mut(cp as usize) {
                    *u = 0xfffc;
                }
            }
        }
        Ok(buf)
    }

    unsafe fn row_style(self, start: usize, cells_out: &mut [Vec<odt::Paragraph>]) -> Vec<usize> {
        let count = cells_out.len();
        // EM_GETTABLEPARMS, TABLEROWPARMS and TABLECELLPARMS (richedit.h).
        #[repr(C)]
        struct Row {
            row_size: u8,
            cell_size: u8,
            count: u8,
            rows: u8,
            margin: i32,
            indent: i32,
            height: i32,
            flags: u32,
            start: i32,
            level: u8,
            cell: u8,
        }
        #[repr(C)]
        #[derive(Clone, Copy, Default)]
        struct Cell {
            width: i32,
            flags: u16,
            shading: u16,
            borders: [i16; 4],
            colors: [u32; 6],
        }
        if !(1..=63).contains(&count) {
            return vec![];
        }
        let mut row = Row {
            row_size: size_of::<Row>() as u8,
            cell_size: size_of::<Cell>() as u8,
            count: count as u8,
            start: start as i32,
            ..zeroed()
        };
        let mut cells = vec![Cell::default(); count];
        if self.msg(
            WM_USER + 265,
            mut_ptr(&mut row) as _,
            cells.as_mut_ptr() as _,
        ) != 0
            || cells.iter().any(|c| c.width <= 0)
        {
            return vec![];
        }
        for (cell, props) in cells_out.iter_mut().zip(&cells) {
            let back = props.colors[4];
            if back < 0xffffff {
                if let Some(p) = cell.first_mut() {
                    p.layout.cell_fill = Some(rgb(back));
                }
            }
        }
        cells.iter().map(|c| c.width as usize).collect()
    }

    unsafe fn capture(self) -> files::Result<odt::Text> {
        let buf = self.raw_text()?;
        let mut doc = Vec::new();
        let mut pos = 0;
        // GT_RAWTEXT preserves the rich edit row boundary markers (U+FFF9 and U+FFFB)
        // and each cell terminator (BEL). Normal text would replace them with tabs.
        while pos < buf.len() {
            if buf[pos..].starts_with(&[0xfff9, 13]) {
                let mut rows = Vec::new();
                let mut widths = vec![];
                while buf[pos..].starts_with(&[0xfff9, 13]) {
                    let start = pos;
                    pos += 2;
                    let mut row = Vec::new();
                    while !buf[pos..].starts_with(&[0xfffb, 13]) {
                        let end = buf[pos..]
                            .iter()
                            .position(|&v| v == 7)
                            .ok_or("Incomplete table row.")?
                            + pos;
                        let mut cell = Vec::new();
                        for line in buf[pos..end].split(|v| *v == 13) {
                            cell.push(self.read_paragraph(pos, line)?);
                            pos += line.len() + 1;
                        }
                        row.push(cell);
                    }
                    pos += 2;
                    if row.is_empty() {
                        return Err("Empty table row.".into());
                    }
                    let sizes = self.row_style(start, &mut row);
                    if rows.is_empty() {
                        widths = sizes;
                    }
                    rows.push(row);
                }
                doc.push(odt::Block::Table(odt::Table { rows, widths }));
            } else {
                let end = buf[pos..]
                    .iter()
                    .position(|&v| v == 13)
                    .map_or(buf.len(), |n| pos + n);
                doc.push(odt::Block::Para(self.read_paragraph(pos, &buf[pos..end])?));
                pos = end;
                if pos < buf.len() {
                    pos += 1;
                }
            }
        }
        if buf.is_empty() || buf.last() == Some(&13) {
            doc.push(odt::Block::Para(self.read_paragraph(pos, &[])?));
        }
        Ok(doc)
    }

    unsafe fn read_paragraph(self, start: usize, line: &[u16]) -> files::Result<odt::Paragraph> {
        self.msg(EM_SETSEL, start, start as _);
        let p = self.para();
        // Rich Edit 4.1 returns border widths as left/top/right/bottom nibbles.
        let rule = if p.border_width & 0xf0 != 0 { 1 } else { 0 }
            | if p.border_width & 0xf000 != 0 { 2 } else { 0 };
        let mut para = odt::Paragraph {
            extra: layout::Extra {
                slot: p.style.max(0),
                ..Default::default()
            },
            layout: odt::Layout {
                cell_fill: None,
                align: p.align,
                left: p.left.saturating_add(p.offset),
                right: p.right,
                first: p.offset.saturating_neg(),
                before: p.before,
                after: p.after,
                tabs: p.stops[..p.tabs.clamp(0, 32) as usize]
                    .iter()
                    .filter_map(|&bits| {
                        let position = bits & 0xffffff;
                        let align = match (bits >> 24) & 15 {
                            0 => odt::TabAlign::Left,
                            1 => odt::TabAlign::Center,
                            2 => odt::TabAlign::Right,
                            3 => odt::TabAlign::Decimal,
                            _ => return None,
                        };
                        (position > 0 && position <= 30000)
                            .then_some(odt::TabStop { position, align })
                    })
                    .collect(),
                leading: match p.spacing_rule {
                    1 => odt::Leading::Multiple(360),
                    2 => odt::Leading::Multiple(480),
                    3 => odt::Leading::Minimum(p.spacing),
                    4 => odt::Leading::Exact(p.spacing),
                    5 if p.spacing != 20 => odt::Leading::Multiple(p.spacing.clamp(1, 200) * 12),
                    _ => odt::Leading::Single,
                },
                list: p.numbering.min(6),
                list_start: if p.numbering >= 2 && p.number_style & 0x8000 != 0 {
                    p.start
                } else {
                    0
                },
                rule,
            },
            runs: Vec::new(),
        };
        let mut from = 0;
        for field in links::fields(self, start, line) {
            self.runs(start + from, &line[from..field.start], &mut para)?;
            let mut label = odt::Paragraph::default();
            self.runs(
                start + field.label,
                &line[field.label..field.end],
                &mut label,
            )?;
            for (mut f, s) in label.runs {
                f.link = Some(field.url.clone());
                para.runs.push((f, s));
            }
            from = field.end;
        }
        self.runs(start + from, &line[from..], &mut para)?;
        Ok(para)
    }

    unsafe fn runs(
        self,
        start: usize,
        line: &[u16],
        para: &mut odt::Paragraph,
    ) -> files::Result<()> {
        if line.is_empty() {
            return Ok(());
        }
        self.msg(EM_SETSEL, start, (start + line.len()) as _);
        let f = self.format();
        let mask = FACE | SIZE | COLOR | BACK | 15 | SCRIPT;
        if f.mask & mask != mask && line.len() > 1 {
            let mut mid = line.len() / 2;
            if (0xdc00..=0xdfff).contains(&line[mid]) {
                mid += 1;
            }
            if mid < line.len() {
                self.runs(start, &line[..mid], para)?;
                return self.runs(start + mid, &line[mid..], para);
            }
        }
        let font = odt::Font {
            face: unwide(&f.face),
            size: f.height,
            effects: f.effects & (15 | SCRIPT),
            color: (f.effects & COLOR == 0).then(|| rgb(f.color)),
            back: (f.effects & BACK == 0).then(|| rgb(f.back)),
            link: None,
            attachment: None,
        };
        let value = String::from_utf16(line).map_err(|_| "Invalid UTF-16 in document.")?;
        if let Some((last, s)) = para.runs.last_mut() {
            if *last == font {
                s.push_str(&value);
                return Ok(());
            }
        }
        para.runs.push((font, value));
        Ok(())
    }

    pub(crate) unsafe fn stream_rtf(self, bytes: &[u8], selection: bool) -> bool {
        let mut reader = bytes;
        let mut stream = Stream {
            cookie: &mut reader as *mut _ as _,
            error: 0,
            callback: input,
        };
        self.msg(
            WM_USER + 73,
            if selection { 0x8002 } else { 2 },
            mut_ptr(&mut stream),
        );
        stream.error == 0
    }

    pub unsafe fn inside_table(self) -> bool {
        self.para().reserved & 0x4000 != 0
    }
    pub unsafe fn insert_rule(self) -> bool {
        self.insert_block(structure::rule(), 1)
    }
    pub unsafe fn insert_table(self, cols: usize, rows: usize) -> bool {
        if !(1..=63).contains(&cols) || !(1..=500).contains(&rows) {
            return false;
        }
        self.insert_block(structure::table(cols, rows), 2)
    }
    unsafe fn insert_block(self, block: odt::Block, advance: usize) -> bool {
        if self.para().reserved & 0x4000 != 0 {
            return false;
        }
        let mut sel = Range::default();
        self.msg(WM_USER + 52, 0, mut_ptr(&mut sel));
        let prefix = sel.start > 0 && self.msg(EM_LINEINDEX, usize::MAX, 0) != sel.start as isize;
        let doc = vec![block];
        let bytes = structure::rich(&doc, prefix, 9000);
        if !self.stream_rtf(&bytes, true) {
            return false;
        }
        let pos = sel.start as usize + usize::from(prefix) + advance;
        self.msg(EM_SETSEL, pos, pos as _);
        self.msg(EM_SCROLLCARET, 0, 0);
        true
    }

    unsafe fn install_document(self, doc: odt::Text, width: usize) -> bool {
        use odt::Block;
        if !self.stream_rtf(&structure::rich(&doc, false, width), false) {
            return false;
        }
        let Ok(raw) = self.raw_text() else {
            return false;
        };
        let mut pos = 0usize;
        let mut list = (0, 1);
        for block in doc {
            match block {
                Block::Para(p) => pos = self.apply_paragraph(pos, p, &raw, &mut list),
                Block::Table(table) => {
                    list = (0, 1);
                    for row in table.rows {
                        pos += 2;
                        for cell in row {
                            let mut cell_list = (0, 1);
                            for p in cell {
                                pos = self.apply_paragraph(pos, p, &raw, &mut cell_list);
                            }
                        }
                        pos += 2;
                    }
                }
            }
        }
        true
    }

    unsafe fn apply_paragraph(
        self,
        mut pos: usize,
        p: odt::Paragraph,
        raw: &[u16],
        list: &mut (u16, u16),
    ) -> usize {
        // Links can take a different number of characters than expected, which
        // would leave a picture without its size: go by where it really is.
        if !p.extra.images.is_empty() && raw.get(pos) != Some(&0xfffc) {
            let starts = |i: &usize| raw[*i] == 0xfffc && (*i == 0 || matches!(raw[*i - 1], 10 | 13));
            if let Some(i) = (0..raw.len()).filter(starts).min_by_key(|i| i.abs_diff(pos)) {
                pos = i;
            }
        }
        self.msg(EM_SETSEL, pos, pos as _);
        let mut para = self.para();
        para.mask = 1 | 2 | 4 | 8 | 0x20 | 0x40 | 0x80 | 0x100;
        if p.extra.slot > 0 {
            para.mask |= 0x400;
            para.style = p.extra.slot;
        }
        if !p.layout.tabs.is_empty() {
            para.mask |= 0x10;
            para.tabs = p.layout.tabs.len().min(32) as i16;
            for (stop, tab) in para.stops.iter_mut().zip(&p.layout.tabs) {
                let align = match tab.align {
                    odt::TabAlign::Left => 0,
                    odt::TabAlign::Center => 1,
                    odt::TabAlign::Right => 2,
                    odt::TabAlign::Decimal => 3,
                };
                *stop = tab.position | (align << 24);
            }
        }
        para.left = p.layout.left.saturating_add(p.layout.first);
        para.right = p.layout.right;
        para.offset = p.layout.first.saturating_neg();
        para.before = p.layout.before;
        para.after = p.layout.after;
        (para.spacing_rule, para.spacing) = match p.layout.leading {
            odt::Leading::Single => (0, 0),
            odt::Leading::Multiple(n) => (5, (n + 6) / 12),
            odt::Leading::Exact(n) => (4, n),
            odt::Leading::Minimum(n) => (3, n),
        };
        para.align = p.layout.align;
        if !p.extra.images.is_empty() {
            para.spacing_rule = 0;
            para.spacing = 0;
        }
        para.numbering = p.layout.list;
        // Rich Edit expects the same starting value on every paragraph
        // in a run. Only its first paragraph requests a restart.
        if list.0 != para.numbering || p.layout.list_start != 0 {
            *list = (para.numbering, p.layout.list_start.max(1));
        }
        if para.numbering >= 2 {
            para.mask |= 0x2000 | 0x8000;
            para.number_style = 0x200;
            para.start = list.1;
            if p.layout.list_start > 0 {
                para.number_style |= 0x8000;
            }
        }
        self.msg(WM_USER + 71, 0, ptr(&para));
        pos += p.extra.images.len();
        // A paragraph with runs but no text keeps the last run's format on
        // its paragraph mark, so typing on the empty line starts in it.
        let empty = !p.runs.is_empty() && p.runs.iter().all(|r| r.1.is_empty());
        for (font, s) in p.runs {
            if let Some(url) = &font.link {
                // When the display text equals the address Rich Edit can
                // normalize it into a URL with no hidden instruction.
                let code: Vec<_> = links::instruction(url).encode_utf16().collect();
                if raw.get(pos..).is_some_and(|s| s.starts_with(&code)) {
                    pos += code.len();
                }
            }
            let next = pos + s.encode_utf16().count() + usize::from(empty);
            self.msg(EM_SETSEL, pos, next as _);
            let mut fmt = Format {
                mask: FACE | SIZE | COLOR | BACK | 15 | SCRIPT,
                effects: font.effects,
                height: font.size,
                ..Default::default()
            };
            fmt.set_face(&font.face);
            if let Some(c) = font.color {
                fmt.color = rgb(c);
            } else {
                fmt.effects |= COLOR;
            }
            if let Some(c) = font.back {
                fmt.back = rgb(c);
            } else {
                fmt.effects |= BACK;
            }
            self.apply(fmt);
            pos = next - usize::from(empty);
        }
        pos + 1
    }
}

// Rich Edit represents table boundaries with a pair of hidden row markers.
// Take care to replace only the chosen table, retaining the enclosing document's undo stack.
struct GridRange {
    index: usize,
    start: usize,
    end: usize,
    row: usize,
    col: usize,
    row_start: usize,
    row_end: usize,
    cell_start: usize,
    cell_end: usize,
}
fn grid_range(text: &[u16], caret: usize) -> Option<GridRange> {
    let mut index = 0;
    let mut pos = 0;
    while pos < text.len() {
        if !text[pos..].starts_with(&[0xfff9, 13]) {
            pos += text[pos..].iter().position(|&v| v == 13)? + 1;
            index += 1;
            continue;
        }
        let start = pos;
        let mut row = 0;
        let mut found = None;
        while text[pos..].starts_with(&[0xfff9, 13]) {
            let row_start = pos;
            pos += 2;
            let mut col = 0;
            let mut cell_start = pos;
            let mut pick = None;
            while !text[pos..].starts_with(&[0xfffb, 13]) {
                let stop = pos + text[pos..].iter().position(|&v| v == 7)?;
                // Select Row and Select Table include Rich Edit's row prefix.
                // Resolve that prefix to the first cell for the next action.
                if (cell_start..=stop).contains(&caret)
                    || (col == 0 && (row_start..cell_start).contains(&caret))
                {
                    pick = Some((col, cell_start, stop));
                }
                pos = stop + 1;
                cell_start = pos;
                col += 1;
            }
            pos += 2;
            if let Some((col, cell_start, cell_end)) = pick {
                found = Some(GridRange {
                    index,
                    start,
                    end: pos,
                    row,
                    col,
                    row_start,
                    row_end: pos,
                    cell_start,
                    cell_end,
                });
            }
            row += 1;
        }
        if let Some(mut range) = found {
            range.end = pos;
            return Some(range);
        }
        index += 1;
    }
    None
}
impl Editor {
    pub unsafe fn add_nested(self, text: &str) -> files::Result<()> {
        let mut sel = Range::default();
        self.msg(WM_USER + 52, 0, mut_ptr(&mut sel));
        let span = grid_range(&self.raw_text()?, sel.start as usize)
            .ok_or("Place the cursor in a table cell.")?;
        let end = span.cell_end;
        self.msg(EM_SETSEL, end, end as _);
        let text = if end > span.cell_start {
            format!("\r{text}")
        } else {
            text.into()
        };
        self.msg(EM_REPLACESEL, 1, wide(&text).as_ptr() as _);
        Ok(())
    }
    pub unsafe fn table_action(self, id: u16) -> files::Result<()> {
        let mut sel = Range::default();
        self.msg(WM_USER + 52, 0, mut_ptr(&mut sel));
        let span = grid_range(&self.raw_text()?, sel.start as usize)
            .ok_or("Place the cursor in a table cell.")?;
        let select = |a: usize, b: usize| {
            self.msg(EM_SETSEL, a, b as _);
        };
        match id {
            SELECT_CELL => {
                select(span.cell_start, span.cell_end);
                return Ok(());
            }
            SELECT_ROW => {
                select(span.row_start, span.row_end);
                return Ok(());
            }
            SELECT_TABLE => {
                select(span.start, span.end);
                return Ok(());
            }
            _ => {}
        }
        let Content::Document(mut doc) = self.export_for("odt")? else {
            unreachable!()
        };
        let Some(odt::Block::Table(grid)) = doc.get_mut(span.index) else {
            return Err("Could not locate the table.".into());
        };
        let rows = &mut grid.rows;
        let width = rows[span.row].len();
        if rows.iter().any(|r| r.len() != width) {
            return Err("Only rectangular grids can be resized.".into());
        }
        let mut row = span.row;
        let mut col = span.col;
        match id {
            ROW_ABOVE | ROW_BELOW => {
                if rows.len() >= 500 {
                    return Err("The table has reached 500 rows.".into());
                }
                row += usize::from(id == ROW_BELOW);
                rows.insert(row, vec![structure::empty_cell(); width]);
            }
            COL_LEFT | COL_RIGHT => {
                if width >= 63 {
                    return Err("The table has reached 63 columns.".into());
                }
                col += usize::from(id == COL_RIGHT);
                if grid.widths.len() == width {
                    grid.widths.insert(col, grid.widths[span.col]);
                }
                for r in rows.iter_mut() {
                    r.insert(col, structure::empty_cell());
                }
            }
            DELETE_ROW => {
                rows.remove(row);
            }
            DELETE_COL => {
                if grid.widths.len() == width {
                    grid.widths.remove(col);
                }
                for r in rows.iter_mut() {
                    r.remove(col);
                }
            }
            DELETE_TABLE => rows.clear(),
            FIT_TABLE => {}
            _ => return Ok(()),
        }
        if rows.is_empty() || rows[0].is_empty() {
            select(span.start, span.end);
            self.msg(EM_REPLACESEL, 1, w!("") as _);
            return Ok(());
        }
        let table = std::mem::take(grid);
        let new_row = row.min(table.rows.len() - 1);
        let new_col = col.min(table.rows[0].len() - 1);
        let width = if id == FIT_TABLE {
            let mut rect = zeroed();
            GetClientRect(self.0, &mut rect);
            let (mut num, mut den) = (0u32, 0u32);
            self.msg(WM_USER + 224, mut_ptr(&mut num) as _, mut_ptr(&mut den));
            let dpi = GetDpiForWindow(self.0).max(1) as usize;
            ((rect.right - 12).max(1) as usize * 1440 * den.max(1) as usize
                / dpi
                / num.max(1) as usize)
                .clamp(720, 31000)
        } else {
            9000
        };
        let staged = Editor::create_with_width(
            GetParent(self.0),
            Content::Document(vec![odt::Block::Table(table)]),
            width,
        )?;
        let result = (|| -> files::Result<_> {
            let raw = staged.raw_text()?;
            let mut offset = 0;
            for _ in 0..new_row {
                offset += raw[offset..]
                    .windows(2)
                    .position(|p| p == [0xfffb, 13])
                    .ok_or("Invalid table row.")?
                    + 2;
            }
            offset += 2;
            for _ in 0..new_col {
                offset += raw[offset..]
                    .iter()
                    .position(|&c| c == 7)
                    .ok_or("Invalid table column.")?
                    + 1;
            }
            staged.msg(EM_SETSEL, 0, raw.len() as _);
            let mut bytes: Vec<u8> = Vec::new();
            let mut stream = Stream {
                cookie: &mut bytes as *mut _ as _,
                error: 0,
                callback: output,
            };
            staged.msg(WM_USER + 74, 0x8002, mut_ptr(&mut stream));
            if stream.error != 0 || bytes.is_empty() {
                return Err("Could not prepare the resized table.".into());
            }
            Ok((bytes, offset))
        })();
        DestroyWindow(staged.0);
        let (bytes, offset) = result?;
        select(span.start, span.end);
        if !self.stream_rtf(&bytes, true) {
            return Err("Table update failed.".into());
        }
        select(span.start + offset, span.start + offset);
        self.msg(EM_SCROLLCARET, 0, 0);
        Ok(())
    }
}
#[test]
fn arrows_and_layout() {
    let _lock = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let h = crate::scroll::test_host(800, 600);
        let app = App::create(h).unwrap();
        let e = app.edit.get();
        SetWindowTextW(e.0, wide(&"one\r\n".repeat(100)).as_ptr());
        theme::apply(&app, e.0);
        ShowWindow(e.0, SW_SHOW);
        assert_eq!(
            GetWindowLongW(e.0, GWL_STYLE) as u32 & (WS_VSCROLL | WS_HSCROLL),
            0
        );
        let pos = || {
            (
                e.msg(EM_LINEFROMCHAR, usize::MAX, 0),
                e.msg(EM_GETFIRSTVISIBLELINE, 0, 0),
            )
        };
        assert_eq!(pos(), (0, 0));
        e.vertical_arrow(VK_DOWN, 1);
        assert_eq!(pos(), (1, 1));
        e.vertical_arrow(VK_UP, 1);
        assert_eq!(pos(), (0, 0));
        for line in 1..=40 {
            e.vertical_arrow(VK_DOWN, 1);
            assert_eq!(pos(), (line, line));
        }
        for _ in 0..80 {
            e.vertical_arrow(VK_DOWN, 1);
        }
        assert_eq!(pos().0, 100);
        e.vertical_arrow(VK_UP, 1);
        assert_eq!(pos().0, 99);
        let before = pos();
        e.msg(WM_MOUSEWHEEL, 60 << 16, 0);
        assert_eq!(pos(), before);
        e.msg(WM_MOUSEWHEEL, 60 << 16, 0);
        assert!(
            pos().1 < before.1,
            "Wheel scroll should work without a visible bar"
        );
        assert_eq!(pos().0, before.0);
        assert_eq!(
            GetWindowLongW(e.0, GWL_STYLE) as u32 & (WS_VSCROLL | WS_HSCROLL),
            0
        );
        DestroyWindow(e.0);
        DeleteObject(app.small_font);
        let doc: odt::Text = [
            odt::Leading::Multiple(360),
            odt::Leading::Minimum(400),
            odt::Leading::Exact(480),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, leading)| {
            odt::Block::Para(odt::Paragraph {
                extra: Default::default(),
                layout: odt::Layout {
                    left: 540,
                    first: if i == 0 { -240 } else { 180 },
                    right: 480,
                    before: 120,
                    after: 180,
                    align: 1,
                    leading,
                    tabs: vec![
                        odt::TabStop {
                            position: 2160,
                            align: odt::TabAlign::Center,
                        },
                        odt::TabStop {
                            position: 5040,
                            align: odt::TabAlign::Right,
                        },
                    ],
                    ..Default::default()
                },
                runs: vec![(odt::Font::default(), "Layout\tCost\tTotal".into())],
            })
        })
        .collect();
        for ext in ["odt", "docx"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(format!("spacing.{ext}"));
            let bytes = if ext == "docx" {
                docx::encode(&doc)
            } else {
                odt::encode(&doc)
            }
            .unwrap();
            std::fs::write(&path, bytes).unwrap();
            let edit = Editor::create(h, files::load(&path).unwrap()).unwrap();
            files::save(&path, edit.export_for(ext).unwrap()).unwrap();
            let Content::Document(out) = files::load(&path).unwrap() else {
                panic!()
            };
            let mut expected = doc.clone();
            if ext == "docx" {
                for block in &mut expected {
                    let p = layout::head_mut(block).unwrap();
                    p.extra.placement.word_spacing = p.layout.before > 0;
                }
            }
            assert_eq!(out, expected, "{ext}");
            DestroyWindow(edit.0);
        }
        DestroyWindow(h);
        OleUninitialize();
    }
}
#[test]
fn table_menu_workflow() {
    let _lock = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let h = crate::scroll::test_host(800, 600);
        let e = Editor::create(h, Content::Document(structure::sample())).unwrap();
        let original = window_text(e.0);
        assert!(e.find("Cedar ridge", None));
        assert!(e.inside_table());
        e.table_action(ROW_BELOW).unwrap();
        let check = |cols: usize, rows: usize| {
            let Content::Document(doc) = e.export_for("docx").unwrap() else {
                panic!()
            };
            assert!(
                matches!(&doc[3],odt::Block::Table(t) if t.rows.len()==rows && t.rows[0].len()==cols),
                "{doc:?}"
            );
            assert_eq!(doc.len(), 7, "{:?}", window_text(e.0));
        };
        check(3, 4);
        e.table_action(COL_RIGHT).unwrap();
        check(4, 4);
        e.table_action(DELETE_COL).unwrap();
        check(3, 4);
        e.table_action(DELETE_ROW).unwrap();
        check(3, 3);
        e.table_action(FIT_TABLE).unwrap();
        check(3, 3);
        assert_eq!(window_text(e.0), original);
        assert!(e.find("Location", None));
        assert!(e.format().active(BOLD));
        e.table_action(DELETE_TABLE).unwrap();
        assert!(!window_text(e.0).contains("Cedar ridge"));
        e.msg(WM_UNDO, 0, 0);
        assert_eq!(window_text(e.0), original);
        DestroyWindow(h);
        OleUninitialize();
    }
}

#[cfg(test)]
mod paragraph_tests {
    #[test]
    fn a_picture_after_a_table_row_starts_its_paragraph() {
        let raw: Vec<u16> = "A2\tB2\t\r\n\u{fffc}\rnext".encode_utf16().collect();
        assert_eq!(super::paragraph_start(&raw, 8), 8);
        assert_eq!(super::paragraph_start(&raw, 12), 10);
        assert_eq!(super::paragraph_start(&raw, 3), 0);
    }
}
