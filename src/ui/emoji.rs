//! The emoji picker that right-clicking the document opens: every emoji the
//! system font can show, in categories with search and recently used ones,
//! and a Screen Clipping button.
//! Emoji are drawn in color with Direct2D and DirectWrite (reached through
//! their COM vtables), or with GDI if Direct2D is unavailable.
use super::*;
use std::{collections::HashMap, ffi::c_void, sync::OnceLock};
use windows_sys::core::GUID;

/// One emoji the picker offers.
pub(crate) struct Entry {
    pub emoji: &'static str,
    /// The name shown at the bottom of the picker.
    pub name: &'static str,
    /// The lowercase name and shortcodes, for search.
    keys: String,
    group: usize,
}

/// The category tabs: an emoji for the icon and the section title.
const TABS: [(&str, &str); 10] = [
    ("🕘", "Recently used"),
    ("😀", "Smileys & emotion"),
    ("👋", "People & body"),
    ("🐻", "Animals & nature"),
    ("🍔", "Food & drink"),
    ("✈️", "Travel & places"),
    ("⚽", "Activities"),
    ("💡", "Objects"),
    ("🔣", "Symbols"),
    ("🏁", "Flags"),
];
const RECENT_MAX: usize = 32;

/// The newest emoji version Segoe UI Emoji draws: 15.0 on Windows 11,
/// 12.0 on Windows 10.
fn newest_version() -> (u32, u32) {
    #[repr(C)]
    struct Info {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service: [u16; 128],
    }
    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll"));
        let Some(f) = GetProcAddress(ntdll, b"RtlGetVersion\0".as_ptr()) else {
            return (12, 0);
        };
        let get: unsafe extern "system" fn(*mut Info) -> i32 = std::mem::transmute(f);
        let mut info: Info = zeroed();
        info.size = size_of::<Info>() as u32;
        if get(&mut info) == 0 && info.major >= 10 && info.build >= 22000 {
            (15, 0)
        } else {
            (12, 0)
        }
    }
}

/// Every emoji in the picker, in Unicode order. Country and region flags are
/// left out: Windows draws them as pairs of letters.
pub(crate) fn catalog() -> &'static [Entry] {
    static ALL: OnceLock<Vec<Entry>> = OnceLock::new();
    ALL.get_or_init(|| {
        let (major, minor) = newest_version();
        emojis::iter()
            .filter(|e| {
                let v = e.unicode_version();
                (v.major(), v.minor()) <= (major, minor)
            })
            .filter(|e| {
                !e.as_str().chars().any(|c| {
                    ('\u{1f1e6}'..='\u{1f1ff}').contains(&c) || ('\u{e0020}'..='\u{e007f}').contains(&c)
                })
            })
            .map(|e| {
                let mut keys = e.name().to_lowercase();
                for s in e.shortcodes() {
                    keys.push(' ');
                    keys.push_str(&s.replace('_', " "));
                }
                Entry {
                    emoji: e.as_str(),
                    name: e.name(),
                    keys,
                    group: 1 + emojis::Group::iter().position(|g| g == e.group()).unwrap_or(0),
                }
            })
            .collect()
    })
}

/// An emoji's name with a capital first letter, as the picker shows it.
fn title_case(name: &str) -> String {
    let mut c = name.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Emoji whose name or shortcodes contain every word of `query`.
pub(crate) fn search(query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return vec![];
    }
    let all = catalog();
    // Each word of the query starts a word of the name or a shortcode, so
    // "cat" finds "cat face" but not "vacation".
    let mut found: Vec<usize> = (0..all.len())
        .filter(|&i| {
            words.iter().all(|w| {
                all[i].keys.split(|c: char| c == ' ' || c == '-' || c == ':').any(|k| k.starts_with(w.as_str()))
            })
        })
        .collect();
    // Names that start with the query come first.
    let first = &words[0];
    found.sort_by_key(|&i| !all[i].keys.starts_with(first.as_str()));
    found
}

thread_local! {
    static RECENT: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}
fn recent_file() -> Option<std::path::PathBuf> {
    // Tests keep the list in memory only.
    if cfg!(test) {
        None
    } else {
        crate::size_file().map(|p| p.with_file_name("emoji-recent.txt"))
    }
}
/// The emoji used most recently, newest first.
pub(crate) fn recent() -> Vec<String> {
    RECENT.with(|r| {
        r.borrow_mut()
            .get_or_insert_with(|| {
                recent_file()
                    .and_then(|f| std::fs::read_to_string(f).ok())
                    .map(|t| {
                        t.lines()
                            .filter(|l| catalog().iter().any(|e| e.emoji == *l))
                            .take(RECENT_MAX)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .clone()
    })
}
/// Puts `emoji` first in the recently used list.
pub(crate) fn remember(emoji: &str) {
    let mut list = recent();
    list.retain(|e| e != emoji);
    list.insert(0, emoji.to_owned());
    list.truncate(RECENT_MAX);
    if let Some(path) = recent_file() {
        if let Some(dir) = path.parent() {
            if std::fs::create_dir_all(dir).is_ok() {
                let _ = std::fs::write(&path, list.join("\n"));
            }
        }
    }
    RECENT.with(|r| *r.borrow_mut() = Some(list));
}

// Layout, in logical pixels.
const WIDTH: i32 = 360;
const TALL: i32 = 420;
const SEARCH: Box2 = Box2(10, 10, 340, 30);
const TAB_Y: i32 = 46;
const TAB: i32 = 34;
const GRID_TOP: i32 = 86;
const CELL: i32 = 42;
const COLUMNS: usize = 8;
const HEADER: i32 = 26;
const FOOTER: i32 = 32;

/// Direct2D drawing objects. Every pointer is a COM object we own.
pub(crate) struct D2d {
    factory: *mut c_void,
    pub(crate) target: *mut c_void,
    pub(crate) brush: *mut c_void,
    write: *mut c_void,
    formats: RefCell<HashMap<(i32, i32, &'static str, u32), *mut c_void>>,
}
#[repr(C)]
pub(crate) struct Color {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}
#[repr(C)]
struct RoundedRect {
    rect: RectF,
    rx: f32,
    ry: f32,
}
#[repr(C)]
struct TargetProperties {
    kind: u32,
    format: u32,
    alpha: u32,
    dpi_x: f32,
    dpi_y: f32,
    usage: u32,
    level: u32,
}
/// Method `index` of a COM object's vtable.
pub(crate) unsafe fn method(obj: *mut c_void, index: usize) -> *const c_void {
    *(*(obj as *const *const *const c_void)).add(index)
}
pub(crate) unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(method(obj, 2));
        f(obj);
    }
}
pub(crate) fn color(c: u32) -> Color {
    Color {
        r: (c >> 16 & 255) as f32 / 255.,
        g: (c >> 8 & 255) as f32 / 255.,
        b: (c & 255) as f32 / 255.,
        a: 1.,
    }
}
impl D2d {
    pub(crate) unsafe fn new() -> Option<Self> {
        let d2d = LoadLibraryW(w!("d2d1.dll"));
        let dw = LoadLibraryW(w!("dwrite.dll"));
        if d2d.is_null() || dw.is_null() {
            return None;
        }
        let create: unsafe extern "system" fn(u32, *const GUID, *const c_void, *mut *mut c_void) -> i32 =
            std::mem::transmute(GetProcAddress(d2d, b"D2D1CreateFactory\0".as_ptr())?);
        let write_factory: unsafe extern "system" fn(u32, *const GUID, *mut *mut c_void) -> i32 =
            std::mem::transmute(GetProcAddress(dw, b"DWriteCreateFactory\0".as_ptr())?);
        let mut me = D2d {
            factory: null_mut(),
            target: null_mut(),
            brush: null_mut(),
            write: null_mut(),
            formats: RefCell::default(),
        };
        // ID2D1Factory and IDWriteFactory.
        let factory_id = GUID::from_u128(0x06152247_6f50_465a_9245_118bfd3b6007);
        let write_id = GUID::from_u128(0xb859ee5a_d838_4b5b_a2e8_1adc7d93db48);
        if create(0, &factory_id, null(), &mut me.factory) < 0 || write_factory(0, &write_id, &mut me.write) < 0 {
            return None;
        }
        // CreateDCRenderTarget: 32-bit BGRA, premultiplied, at 96 DPI so that
        // one unit is one pixel.
        let props = TargetProperties { kind: 0, format: 87, alpha: 1, dpi_x: 96., dpi_y: 96., usage: 0, level: 0 };
        let f: unsafe extern "system" fn(*mut c_void, *const TargetProperties, *mut *mut c_void) -> i32 =
            std::mem::transmute(method(me.factory, 16));
        if f(me.factory, &props, &mut me.target) < 0 {
            return None;
        }
        // CreateSolidColorBrush.
        let f: unsafe extern "system" fn(*mut c_void, *const Color, *const c_void, *mut *mut c_void) -> i32 =
            std::mem::transmute(method(me.target, 8));
        if f(me.target, &color(0), null(), &mut me.brush) < 0 {
            return None;
        }
        Some(me)
    }
    /// An IDWriteTextFormat, made once for each size, weight, face and alignment.
    pub(crate) unsafe fn format(&self, size: f32, weight: i32, face: &'static str, align: u32) -> Option<*mut c_void> {
        // `align` is the text alignment, plus 16 to put the paragraph at the
        // top of its box instead of the middle.
        let key = ((size * 4.) as i32, weight, face, align);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Some(*f);
        }
        let mut format = null_mut();
        let f: unsafe extern "system" fn(
            *mut c_void, *const u16, *mut c_void, i32, i32, i32, f32, *const u16, *mut *mut c_void,
        ) -> i32 = std::mem::transmute(method(self.write, 15));
        if f(self.write, wide(face).as_ptr(), null_mut(), weight, 0, 5, size, w!("en-us"), &mut format) < 0 {
            return None;
        }
        let set: unsafe extern "system" fn(*mut c_void, u32) -> i32 = std::mem::transmute(method(format, 3));
        set(format, align & 15);
        let set: unsafe extern "system" fn(*mut c_void, u32) -> i32 = std::mem::transmute(method(format, 4));
        set(format, if align & 16 != 0 { 0 } else { 2 });
        let set: unsafe extern "system" fn(*mut c_void, u32) -> i32 = std::mem::transmute(method(format, 5));
        set(format, 1);
        self.formats.borrow_mut().insert(key, format);
        Some(format)
    }
}
impl Drop for D2d {
    fn drop(&mut self) {
        unsafe {
            for f in self.formats.borrow().values() {
                release(*f);
            }
            release(self.brush);
            release(self.target);
            release(self.write);
            release(self.factory);
        }
    }
}

/// Sets the color of the Direct2D brush.
pub(crate) unsafe fn set_brush(d: &D2d, c: u32) {
    Painter::brush(d, c);
}

/// Draws with GDI, or with Direct2D while a frame is open.
enum Painter<'a> {
    Gdi(Canvas<'a>),
    D2d(&'a D2d, &'a App),
}
impl Painter<'_> {
    fn app(&self) -> &App {
        match self {
            Painter::Gdi(c) => c.app,
            Painter::D2d(_, app) => app,
        }
    }
    fn rect(&self, b: Box2) -> RectF {
        let p = |n| self.app().px(n) as f32;
        RectF { left: p(b.0), top: p(b.1), right: p(b.0 + b.2), bottom: p(b.1 + b.3) }
    }
    unsafe fn brush(d: &D2d, c: u32) {
        let f: unsafe extern "system" fn(*mut c_void, *const Color) = std::mem::transmute(method(d.brush, 8));
        f(d.brush, &color(c));
    }
    unsafe fn fill(&self, b: Box2, c: u32) {
        match self {
            Painter::Gdi(canvas) => canvas.fill(b, c),
            Painter::D2d(d, _) => {
                Self::brush(d, c);
                let f: unsafe extern "system" fn(*mut c_void, *const RectF, *mut c_void) =
                    std::mem::transmute(method(d.target, 17));
                f(d.target, &self.rect(b), d.brush);
            }
        }
    }
    unsafe fn round(&self, b: Box2, c: u32, r: i32) {
        match self {
            Painter::Gdi(canvas) => canvas.round(b, c, r),
            Painter::D2d(d, app) => {
                Self::brush(d, c);
                let radius = app.px(r) as f32;
                let rounded = RoundedRect { rect: self.rect(b), rx: radius, ry: radius };
                let f: unsafe extern "system" fn(*mut c_void, *const RoundedRect, *mut c_void) =
                    std::mem::transmute(method(d.target, 19));
                f(d.target, &rounded, d.brush);
            }
        }
    }
    unsafe fn text(&self, b: Box2, s: &str, size: i32, c: u32, weight: i32, face: &'static str, align: u32) {
        match self {
            Painter::Gdi(canvas) => canvas.text(b, s, size, c, weight, face, align),
            Painter::D2d(d, app) => {
                let align = if align & DT_CENTER != 0 {
                    2
                } else if align & DT_RIGHT != 0 {
                    1
                } else {
                    0
                };
                let Some(format) = d.format(app.px(size) as f32, weight, face, align) else {
                    return;
                };
                Self::brush(d, c);
                let text: Vec<u16> = s.encode_utf16().collect();
                // DrawText with D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | CLIP.
                let f: unsafe extern "system" fn(
                    *mut c_void, *const u16, u32, *mut c_void, *const RectF, *mut c_void, u32, u32,
                ) = std::mem::transmute(method(d.target, 27));
                f(d.target, text.as_ptr(), text.len() as u32, format, &self.rect(b), d.brush, 4 | 2, 0);
            }
        }
    }
    unsafe fn emoji(&self, b: Box2, s: &str, size: i32, ink: u32) {
        self.text(b, s, size, ink, 400, "Segoe UI Emoji", DT_CENTER);
    }
    /// Limits drawing to `b` until `unclip`.
    unsafe fn clip(&self, b: Box2) {
        match self {
            Painter::Gdi(canvas) => {
                SaveDC(canvas.dc);
                let r = canvas.rect(b);
                IntersectClipRect(canvas.dc, r.left, r.top, r.right, r.bottom);
            }
            Painter::D2d(d, _) => {
                let f: unsafe extern "system" fn(*mut c_void, *const RectF, u32) =
                    std::mem::transmute(method(d.target, 45));
                f(d.target, &self.rect(b), 1);
            }
        }
    }
    unsafe fn unclip(&self) {
        match self {
            Painter::Gdi(canvas) => {
                RestoreDC(canvas.dc, -1);
            }
            Painter::D2d(d, _) => {
                let f: unsafe extern "system" fn(*mut c_void) = std::mem::transmute(method(d.target, 46));
                f(d.target);
            }
        }
    }
}

pub(crate) struct Picker<'a> {
    app: &'a App,
    pub hwnd: HWND,
    pub search: HWND,
    bounds: Box2,
    /// Section titles and their content offsets.
    headers: RefCell<Vec<(i32, &'static str)>>,
    /// Where each category starts, for the tabs.
    tops: RefCell<Vec<(usize, i32)>>,
    /// The emoji shown: x, content y, catalog index.
    pub cells: RefCell<Vec<(i32, i32, usize)>>,
    height: Cell<i32>,
    scroll: Cell<i32>,
    hot: Cell<Option<usize>>,
    hot_tab: Cell<Option<usize>>,
    hot_clip: Cell<bool>,
    hot_bar: Cell<bool>,
    /// Where the pointer is, or None once the keyboard has taken over.
    mouse: Cell<Option<(i32, i32)>>,
    /// While the scroll bar is dragged: how far down its thumb it is held.
    grab: Cell<Option<i32>>,
    /// The part being painted, in logical pixels.
    dirty: Cell<Box2>,
    pub selected: Cell<Option<usize>>,
    d2d: RefCell<Option<D2d>>,
    font: HFONT,
    field: HBRUSH,
}

impl<'a> Picker<'a> {
    /// Opens the picker at `at` (logical client coordinates).
    pub(crate) unsafe fn open(app: &'a App, at: POINT) -> Option<Box<Self>> {
        let (w, h) = app.dimensions();
        let height = TALL.min(h - 4).max(GRID_TOP + FOOTER + CELL * 3);
        let x = at.x.min(w - WIDTH - 3).max(0);
        let y = at.y.min(h - height - 2).max(0);
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: w!("WordpadPlusPlusEmoji"),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..zeroed()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            0,
            class.lpszClassName,
            w!("Emoji"),
            WS_CHILD | WS_CLIPCHILDREN,
            app.px(x),
            app.px(y),
            app.px(WIDTH),
            app.px(height),
            app.hwnd,
            null_mut(),
            class.hInstance,
            null(),
        );
        if hwnd.is_null() {
            return None;
        }
        let colors = menu_colors(app.dark.get());
        let search = CreateWindowExW(
            0,
            w!("EDIT"),
            null(),
            WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32,
            app.px(SEARCH.0 + 32),
            app.px(SEARCH.1 + 6),
            app.px(SEARCH.2 - 40),
            app.px(SEARCH.3 - 12),
            hwnd,
            null_mut(),
            class.hInstance,
            null(),
        );
        let font = font(app.px(14), 400, "Segoe UI");
        SendMessageW(search, WM_SETFONT, font as usize, 0);
        // EM_SETCUEBANNER
        SendMessageW(search, 0x1501, 1, w!("Search emoji") as isize);
        let picker = Box::new(Picker {
            app,
            hwnd,
            search,
            bounds: Box2(x, y, WIDTH, height),
            headers: RefCell::default(),
            tops: RefCell::default(),
            cells: RefCell::default(),
            height: Cell::new(0),
            scroll: Cell::new(0),
            hot: Cell::new(None),
            hot_tab: Cell::new(None),
            hot_clip: Cell::new(false),
            hot_bar: Cell::new(false),
            mouse: Cell::new(None),
            grab: Cell::new(None),
            dirty: Cell::new(Box2(0, 0, WIDTH, height)),
            selected: Cell::new(None),
            d2d: RefCell::new(D2d::new()),
            font,
            field: CreateSolidBrush(rgb(colors.side)),
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &*picker as *const Picker as isize);
        picker.refilter();
        SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_SHOWWINDOW);
        SetFocus(search);
        Some(picker)
    }
    fn grid_height(&self) -> i32 {
        self.bounds.3 - GRID_TOP - FOOTER
    }
    /// Lays out the emoji for the search text, or every category.
    pub(crate) unsafe fn refilter(&self) {
        let query = window_text(self.search);
        let all = catalog();
        let mut sections: Vec<(usize, &'static str, Vec<usize>)> = vec![];
        if query.trim().is_empty() {
            let recent: Vec<usize> = recent()
                .iter()
                .filter_map(|r| all.iter().position(|e| e.emoji == r))
                .collect();
            if !recent.is_empty() {
                sections.push((0, TABS[0].1, recent));
            }
            for (tab, &(_, title)) in TABS.iter().enumerate().skip(1) {
                sections.push((tab, title, (0..all.len()).filter(|&i| all[i].group == tab).collect()));
            }
        } else {
            let found = search(&query);
            sections.push((usize::MAX, if found.is_empty() { "No emoji found" } else { "Search results" }, found));
        }
        let mut headers = vec![];
        let mut tops = vec![];
        let mut cells = vec![];
        let mut y = 0;
        for (tab, title, items) in sections {
            tops.push((tab, y));
            headers.push((y, title));
            y += HEADER;
            for (n, i) in items.into_iter().enumerate() {
                cells.push((10 + (n % COLUMNS) as i32 * CELL, y + (n / COLUMNS) as i32 * CELL, i));
            }
            let rows = cells.iter().filter(|c| c.1 >= y).count().div_ceil(COLUMNS) as i32;
            y += rows * CELL + 6;
        }
        self.height.set(y);
        self.selected.set((!cells.is_empty()).then_some(0));
        *self.headers.borrow_mut() = headers;
        *self.tops.borrow_mut() = tops;
        *self.cells.borrow_mut() = cells;
        self.mouse.set(None);
        self.hot.set(None);
        self.scroll.set(0);
        InvalidateRect(self.hwnd, null(), 0);
    }
    fn set_scroll(&self, v: i32) {
        let max = (self.height.get() - self.grid_height()).max(0);
        let v = v.clamp(0, max);
        if self.scroll.replace(v) == v {
            return;
        }
        // The emoji now under the pointer is the one pointed at.
        if self.grab.get().is_none() {
            self.hot.set(self.mouse.get().and_then(|(x, y)| self.cell_at(x, y)));
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }
    /// The scroll bar's thumb: its top and height.
    fn thumb(&self) -> Option<(i32, i32)> {
        let (total, gh) = (self.height.get(), self.grid_height());
        (total > gh).then(|| {
            let len = (gh * gh / total).max(32);
            (GRID_TOP + (gh - len) * self.scroll.get() / (total - gh), len)
        })
    }
    fn on_bar(&self, x: i32, y: i32) -> bool {
        self.thumb().is_some() && x >= self.bounds.2 - 14 && x < self.bounds.2 && y >= GRID_TOP && y < GRID_TOP + self.grid_height()
    }
    /// Takes hold of the scroll bar. Pressing beside the thumb brings it
    /// there first.
    unsafe fn grab_bar(&self, y: i32) {
        let Some((top, len)) = self.thumb() else { return };
        let held = if y >= top && y < top + len { y - top } else { len / 2 };
        self.grab.set(Some(held));
        self.hot.set(None);
        SetCapture(self.hwnd);
        self.drag_bar(y);
        InvalidateRect(self.hwnd, null(), 0);
    }
    unsafe fn drag_bar(&self, y: i32) {
        let (Some(held), Some((_, len))) = (self.grab.get(), self.thumb()) else { return };
        let (total, gh) = (self.height.get(), self.grid_height());
        let room = (gh - len).max(1);
        self.set_scroll(((y - held - GRID_TOP) * (total - gh) + room / 2) / room);
        // Follow the pointer closely instead of waiting for it to rest.
        UpdateWindow(self.hwnd);
    }
    /// Notes where the pointer is and repaints only what that changes.
    unsafe fn point_at(&self, at: Option<(i32, i32)>) {
        self.mouse.set(at);
        let find = |f: &dyn Fn(i32, i32) -> Option<usize>| at.and_then(|(x, y)| f(x, y));
        let cell = find(&|x, y| self.cell_at(x, y));
        let tab = find(&|x, y| self.tab_at(x, y));
        let clip = at.is_some_and(|(x, y)| self.clip_box().inside(x, y));
        let bar = at.is_some_and(|(x, y)| self.on_bar(x, y));
        let Box2(_, _, w, h) = self.bounds;
        let old = self.hot.replace(cell);
        if old != cell {
            for n in [old, cell].into_iter().flatten() {
                if let Some(&(x, y, _)) = self.cells.borrow().get(n) {
                    self.repaint(Box2(x, GRID_TOP + y - self.scroll.get(), CELL, CELL));
                }
            }
            self.repaint(Box2(0, h - FOOTER, w, FOOTER));
        }
        let old = self.hot_tab.replace(tab);
        if old != tab {
            for t in [old, tab].into_iter().flatten() {
                self.repaint(Box2(10 + t as i32 * TAB, TAB_Y, TAB, TAB));
            }
        }
        if self.hot_clip.replace(clip) != clip {
            self.repaint(self.clip_box());
        }
        if self.hot_bar.replace(bar) != bar {
            self.repaint(Box2(w - 14, GRID_TOP, 14, self.grid_height()));
        }
    }
    unsafe fn repaint(&self, b: Box2) {
        let p = |v| self.app.px(v);
        let r = RECT { left: p(b.0) - 1, top: p(b.1) - 1, right: p(b.0 + b.2) + 1, bottom: p(b.1 + b.3) + 1 };
        InvalidateRect(self.hwnd, &r, 0);
    }
    /// Whether any of `b` is being painted.
    fn painting(&self, b: Box2) -> bool {
        let d = self.dirty.get();
        b.0 < d.0 + d.2 && d.0 < b.0 + b.2 && b.1 < d.1 + d.3 && d.1 < b.1 + b.3
    }
    /// The cell under a point in the picker.
    fn cell_at(&self, x: i32, y: i32) -> Option<usize> {
        if y < GRID_TOP || y >= GRID_TOP + self.grid_height() {
            return None;
        }
        let cy = y - GRID_TOP + self.scroll.get();
        self.cells
            .borrow()
            .iter()
            .position(|&(cx, top, _)| Box2(cx, top, CELL, CELL).inside(x, cy))
    }
    fn tab_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..TABS.len()).find(|&t| Box2(10 + t as i32 * TAB, TAB_Y, TAB, TAB).inside(x, y))
    }
    /// Scrolls to a category.
    pub(crate) fn show_tab(&self, tab: usize) {
        let top = self.tops.borrow().iter().find(|t| t.0 == tab).map(|t| t.1);
        if let Some(top) = top {
            self.mouse.set(None);
            self.hot.set(None);
            self.set_scroll(top);
            unsafe { InvalidateRect(self.hwnd, null(), 0) };
            let first = self.cells.borrow().iter().position(|c| c.1 >= top);
            self.selected.set(first);
        }
    }
    /// The category the grid shows now.
    fn current_tab(&self) -> Option<usize> {
        let at = self.scroll.get() + 1;
        self.tops.borrow().iter().rev().find(|t| t.1 <= at).map(|t| t.0)
    }
    /// Moves the keyboard selection by arrow key, keeping it in view.
    pub(crate) fn step(&self, key: u16) {
        let cells = self.cells.borrow();
        let Some(cur) = self.selected.get().filter(|&i| i < cells.len()) else {
            return;
        };
        let (x, y, _) = cells[cur];
        let next = match key {
            VK_LEFT => cur.checked_sub(1),
            VK_RIGHT => (cur + 1 < cells.len()).then_some(cur + 1),
            VK_UP | VK_DOWN => {
                // The nearest cell in the row above or below.
                let row = if key == VK_UP {
                    cells.iter().filter(|c| c.1 < y).map(|c| c.1).max()
                } else {
                    cells.iter().filter(|c| c.1 > y).map(|c| c.1).min()
                };
                row.and_then(|r| {
                    (0..cells.len()).filter(|&i| cells[i].1 == r).min_by_key(|&i| (cells[i].0 - x).abs())
                })
            }
            VK_HOME => Some(0),
            VK_END => cells.len().checked_sub(1),
            _ => None,
        };
        drop(cells);
        if let Some(n) = next {
            // The keyboard's choice is the one named, not the one that
            // happens to be under a resting pointer.
            self.mouse.set(None);
            self.hot.set(None);
            self.selected.set(Some(n));
            self.reveal(n);
        }
    }
    fn reveal(&self, n: usize) {
        let Some(&(_, y, _)) = self.cells.borrow().get(n) else { return };
        let s = self.scroll.get();
        if y < s {
            // Show the section title too when the first row is chosen.
            self.set_scroll(if self.headers.borrow().iter().any(|h| h.0 + HEADER == y) { y - HEADER } else { y });
        } else if y + CELL > s + self.grid_height() {
            self.set_scroll(y + CELL - self.grid_height());
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }
    pub(crate) fn emoji(&self, n: usize) -> Option<&'static Entry> {
        self.cells.borrow().get(n).map(|c| &catalog()[c.2])
    }
    unsafe fn draw(&self, p: &Painter) {
        let colors = menu_colors(self.app.dark.get());
        let Box2(_, _, w, h) = self.bounds;
        p.fill(Box2(0, 0, w, h), colors.line);
        p.fill(Box2(1, 1, w - 2, h - 2), colors.panel);
        // The search box.
        p.round(SEARCH, colors.side, 5);
        p.fill(Box2(SEARCH.0 + 6, SEARCH.1 + SEARCH.3 - 2, SEARCH.2 - 12, 2), colors.accent);
        p.text(Box2(SEARCH.0 + 6, SEARCH.1, 22, SEARCH.3), "\u{e721}", 14, colors.dim, 400, ICON, DT_CENTER);
        // Category tabs.
        let current = if window_text(self.search).trim().is_empty() { self.current_tab() } else { None };
        let mx = self.hot_tab.get();
        for (t, (icon, _)) in TABS.iter().enumerate() {
            let b = Box2(10 + t as i32 * TAB, TAB_Y, TAB, TAB);
            if !self.painting(b) {
                continue;
            }
            let has = self.tops.borrow().iter().any(|x| x.0 == t);
            if current == Some(t) || mx == Some(t) {
                p.round(b, colors.hover, 4);
            }
            if current == Some(t) {
                p.fill(Box2(b.0 + 9, b.1 + b.3 - 3, b.2 - 18, 2), colors.accent);
            }
            p.emoji(b, icon, if has { 18 } else { 15 }, colors.ink);
        }
        p.fill(Box2(10, GRID_TOP - 3, w - 20, 1), colors.line);
        // The grid.
        let gh = self.grid_height();
        let s = self.scroll.get();
        p.clip(Box2(1, GRID_TOP, w - 2, gh));
        for &(y, title) in self.headers.borrow().iter() {
            if y + HEADER >= s && y <= s + gh {
                p.text(Box2(14, GRID_TOP + y - s, w - 28, HEADER), title, 13, colors.dim, 600, "Segoe UI", DT_LEFT);
            }
        }
        let all = catalog();
        for (n, &(x, y, i)) in self.cells.borrow().iter().enumerate() {
            if y + CELL < s || y > s + gh {
                continue;
            }
            let b = Box2(x, GRID_TOP + y - s, CELL, CELL);
            if !self.painting(b) {
                continue;
            }
            if self.hot.get() == Some(n) {
                p.round(b, colors.hover, 5);
            }
            if self.selected.get() == Some(n) {
                p.round(b, colors.hover, 5);
                p.fill(Box2(b.0 + 10, b.1 + b.3 - 3, b.2 - 20, 2), colors.accent);
            }
            p.emoji(b, all[i].emoji, 24, colors.ink);
        }
        p.unclip();
        // The scroll bar.
        if let Some((top, len)) = self.thumb() {
            let held = self.grab.get().is_some();
            let (wide, c) = if held || self.hot_bar.get() { (8, if held { colors.accent } else { colors.dim }) } else { (5, colors.dim) };
            p.round(Box2(w - 3 - wide, top, wide, len), c, wide / 2);
        }
        // The emoji pointed at or chosen and its name, on the left.
        p.fill(Box2(10, h - FOOTER, w - 20, 1), colors.line);
        let b = self.clip_box();
        if let Some(e) = self.hot.get().or(self.selected.get()).and_then(|n| self.emoji(n)) {
            let row = Box2(12, h - FOOTER + 1, b.0 - 18, FOOTER - 2);
            p.emoji(Box2(row.0, row.1, 26, row.3), e.emoji, 17, colors.ink);
            p.text(Box2(row.0 + 32, row.1, row.2 - 32, row.3), &title_case(e.name), 13, colors.ink, 400, "Segoe UI", DT_LEFT);
        }
        // The Screen Clipping button, on the right.
        if self.hot_clip.get() {
            p.round(b, colors.hover, 5);
        }
        p.text(Box2(b.0 + 6, b.1, 24, b.3), "\u{e8c6}", 14, colors.accent, 400, ICON, DT_CENTER);
        p.text(Box2(b.0 + 34, b.1, b.2 - 40, b.3), "Screen Clipping", 13, colors.ink, 400, "Segoe UI", DT_LEFT);
    }
    /// The Screen Clipping button at the bottom right of the picker.
    fn clip_box(&self) -> Box2 {
        let Box2(_, _, w, h) = self.bounds;
        Box2(w - 8 - 146, h - FOOTER + 3, 146, FOOTER - 6)
    }
    unsafe fn paint(&self, dc: HDC) {
        let mut r: RECT = zeroed();
        GetClientRect(self.hwnd, &mut r);
        let mut failed = false;
        if let Some(d) = self.d2d.borrow().as_ref() {
            let bind: unsafe extern "system" fn(*mut c_void, HDC, *const RECT) -> i32 =
                std::mem::transmute(method(d.target, 57));
            if bind(d.target, dc, &r) >= 0 {
                let begin: unsafe extern "system" fn(*mut c_void) = std::mem::transmute(method(d.target, 48));
                begin(d.target);
                self.draw(&Painter::D2d(d, self.app));
                let end: unsafe extern "system" fn(*mut c_void, *mut u64, *mut u64) -> i32 =
                    std::mem::transmute(method(d.target, 49));
                if end(d.target, null_mut(), null_mut()) >= 0 {
                    return;
                }
            }
            failed = true;
        }
        if failed {
            // Fall back to GDI from now on.
            self.d2d.replace(None);
        }
        let mem = CreateCompatibleDC(dc);
        let bitmap = CreateCompatibleBitmap(dc, r.right, r.bottom);
        let old = SelectObject(mem, bitmap);
        SetBkMode(mem, TRANSPARENT as _);
        self.draw(&Painter::Gdi(Canvas { dc: mem, app: self.app }));
        BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bitmap);
        DeleteDC(mem);
    }
    /// Whether colour emoji are drawn with Direct2D.
    #[cfg(test)]
    pub(crate) fn color(&self) -> bool {
        self.d2d.borrow().is_some()
    }
    /// Paints into a memory bitmap, as WM_PAINT would.
    #[cfg(test)]
    pub(crate) unsafe fn paint_test(&self) {
        let dc = GetDC(self.hwnd);
        self.paint(dc);
        ReleaseDC(self.hwnd, dc);
    }
}
impl Drop for Picker<'_> {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(self.hwnd) != 0 {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                DestroyWindow(self.hwnd);
            }
            DeleteObject(self.font);
            DeleteObject(self.field);
        }
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    let picker = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Picker;
    if picker.is_null() {
        return DefWindowProcW(h, msg, w, l);
    }
    let picker = &*picker;
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let dc = BeginPaint(h, &mut ps);
            let (r, dpi) = (ps.rcPaint, picker.app.dpi);
            let l = |v: i32| v * 96 / dpi;
            picker.dirty.set(Box2(l(r.left) - 1, l(r.top) - 1, l(r.right - r.left) + 3, l(r.bottom - r.top) + 3));
            picker.paint(dc);
            picker.dirty.set(Box2(0, 0, picker.bounds.2, picker.bounds.3));
            EndPaint(h, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_CAPTURECHANGED => {
            if picker.grab.take().is_some() {
                InvalidateRect(h, null(), 0);
            }
            0
        }
        WM_COMMAND if (w >> 16) as u32 == EN_CHANGE => {
            picker.refilter();
            0
        }
        WM_CTLCOLOREDIT => {
            let colors = menu_colors(picker.app.dark.get());
            SetTextColor(w as HDC, rgb(colors.ink));
            SetBkColor(w as HDC, rgb(colors.side));
            picker.field as isize
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

thread_local! {
    /// While the picker is open, and when it last closed.
    static SHOWN: Cell<(bool, Option<std::time::Instant>)> = const { Cell::new((false, None)) };
}
/// Whether the picker is open or has just closed, so that a second request
/// for the same right-click is ignored.
pub(crate) fn recently_shown() -> bool {
    SHOWN.with(|s| {
        let (open, closed) = s.get();
        open || closed.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400))
    })
}

impl App {
    /// Right-clicking the document: shows the emoji picker at `point`
    /// (client pixels) and inserts the emoji chosen.
    pub(crate) unsafe fn emoji_picker(&self, point: POINT) {
        if recently_shown() {
            return;
        }
        let at = POINT { x: point.x * 96 / self.dpi, y: point.y * 96 / self.dpi };
        let target = self.typing_editor();
        let restore = target.0;
        let Some(picker) = Picker::open(self, at) else { return };
        SHOWN.with(|s| s.set((true, None)));
        let chosen = choose(&picker);
        SHOWN.with(|s| s.set((false, Some(std::time::Instant::now()))));
        drop(picker);
        if IsWindow(self.hwnd) == 0 {
            return;
        }
        if IsWindow(restore) != 0 {
            SetFocus(restore);
        }
        match chosen {
            Some(Chosen::Emoji(emoji)) => insert(target, emoji),
            Some(Chosen::Clip) => {
                if let Err(err) = self.screen_clipping() {
                    self.message(&err, MB_ICONWARNING);
                }
            }
            None => {}
        }
        self.update();
    }
}

/// Types `emoji` into `e`, replacing the selection (undoable).
pub(crate) unsafe fn insert(e: Editor, emoji: &str) {
    e.msg(EM_REPLACESEL, 1, wide(emoji).as_ptr() as _);
    remember(emoji);
}

/// What the picker was closed with.
#[derive(Debug, PartialEq)]
pub(crate) enum Chosen {
    Emoji(&'static str),
    /// The Screen Clipping button.
    Clip,
}

/// Runs the picker until an emoji or Screen Clipping is chosen, or it is
/// dismissed.
unsafe fn choose(picker: &Picker) -> Option<Chosen> {
    let app = picker.app;
    let (hwnd, search) = (picker.hwnd, picker.search);
    let mut msg: MSG = zeroed();
    let logical = |l: isize| ((l as i16 as i32) * 96 / app.dpi, ((l >> 16) as i16 as i32) * 96 / app.dpi);
    let mut last = None;
    while IsWindow(hwnd) != 0 && matches!(GetFocus(), f if f == search || f == hwnd) {
        let status = GetMessageW(&mut msg, null_mut(), 0, 0);
        if status <= 0 {
            if status == 0 {
                PostQuitMessage(msg.wParam as _);
            }
            return None;
        }
        let ours = msg.hwnd == hwnd || msg.hwnd == search;
        match msg.message {
            WM_CLOSE | WM_NCLBUTTONDOWN | WM_SYSKEYDOWN => {
                if !ours {
                    PostMessageW(msg.hwnd, msg.message, msg.wParam, msg.lParam);
                }
                return None;
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN if !ours => {
                if msg.message == WM_LBUTTONDOWN {
                    PostMessageW(msg.hwnd, msg.message, msg.wParam, msg.lParam);
                }
                return None;
            }
            WM_MOUSEWHEEL => {
                let delta = (msg.wParam >> 16) as i16 as i32;
                picker.set_scroll(picker.scroll.get() - delta * CELL * 3 / 120);
                continue;
            }
            WM_MOUSEMOVE if msg.hwnd == hwnd => {
                let (x, y) = logical(msg.lParam);
                if picker.grab.get().is_some() {
                    picker.drag_bar(y);
                    continue;
                }
                // Windows also reports a pointer that hasn't moved.
                if last == Some((x, y)) {
                    continue;
                }
                last = Some((x, y));
                picker.point_at(last);
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as _, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut t);
                continue;
            }
            WM_MOUSELEAVE if msg.hwnd == hwnd => {
                last = None;
                picker.point_at(None);
                continue;
            }
            WM_LBUTTONUP if picker.grab.get().is_some() => {
                picker.grab.set(None);
                ReleaseCapture();
                let (x, y) = logical(msg.lParam);
                picker.point_at(Some((x, y)));
                InvalidateRect(hwnd, null(), 0);
                continue;
            }
            WM_LBUTTONDOWN if msg.hwnd == hwnd => {
                let (x, y) = logical(msg.lParam);
                if let Some(n) = picker.cell_at(x, y) {
                    return picker.emoji(n).map(|e| Chosen::Emoji(e.emoji));
                }
                if picker.clip_box().inside(x, y) {
                    return Some(Chosen::Clip);
                }
                if let Some(t) = picker.tab_at(x, y) {
                    if !window_text(search).is_empty() {
                        SetWindowTextW(search, w!(""));
                    }
                    picker.show_tab(t);
                } else if picker.on_bar(x, y) {
                    picker.grab_bar(y);
                }
                SetFocus(search);
                continue;
            }
            WM_KEYDOWN | WM_CHAR if msg.message == WM_KEYDOWN || msg.wParam == 27 || msg.wParam == 13 => {
                if msg.message == WM_CHAR {
                    // Esc and Enter were handled as keys; don't beep.
                    continue;
                }
                let key = msg.wParam as u16;
                match key {
                    VK_ESCAPE => {
                        if window_text(search).is_empty() {
                            return None;
                        }
                        SetWindowTextW(search, w!(""));
                        continue;
                    }
                    VK_RETURN => {
                        if let Some(e) = picker.selected.get().and_then(|n| picker.emoji(n)) {
                            return Some(Chosen::Emoji(e.emoji));
                        }
                        continue;
                    }
                    VK_UP | VK_DOWN | VK_HOME | VK_END => {
                        picker.step(key);
                        continue;
                    }
                    VK_LEFT | VK_RIGHT if window_text(search).is_empty() => {
                        picker.step(key);
                        continue;
                    }
                    VK_PRIOR | VK_NEXT => {
                        let page = picker.grid_height() - CELL;
                        picker.set_scroll(picker.scroll.get() + if key == VK_PRIOR { -page } else { page });
                        continue;
                    }
                    VK_TAB => {
                        // The next (or, with Shift, previous) category.
                        let back = GetKeyState(VK_SHIFT as i32) < 0;
                        let tabs: Vec<usize> = picker.tops.borrow().iter().map(|t| t.0).filter(|&t| t < TABS.len()).collect();
                        if let Some(cur) = picker.current_tab().and_then(|c| tabs.iter().position(|&t| t == c)) {
                            let n = if back { (cur + tabs.len() - 1) % tabs.len() } else { (cur + 1) % tabs.len() };
                            picker.show_tab(tabs[n]);
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_search_and_recent() {
        let all = catalog();
        assert!(all.len() > 1300, "{}", all.len());
        assert!(all.iter().all(|e| !e.emoji.starts_with('\u{1f1fa}')), "no country flags");
        assert!(all.iter().any(|e| e.emoji == "🏁"));
        assert!(all.iter().any(|e| e.emoji == "😀") && all.iter().any(|e| e.emoji == "🍕"));
        let found = search("party");
        let first: Vec<_> = found.iter().take(2).map(|&i| all[i].emoji).collect();
        assert!(first.contains(&"🎉") && first.contains(&"🥳"), "{first:?}");
        assert!(search("CAT face").iter().any(|&i| all[i].emoji == "🐱"));
        assert!(search("tada").iter().any(|&i| all[i].emoji == "🎉"), "shortcodes are searched");
        assert!(search("zzqx").is_empty() && search("  ").is_empty());
        assert!(!search("cat").iter().any(|&i| all[i].keys.contains("vacation") || all[i].keys.contains("location")));
        assert!(search("cat").iter().any(|&i| all[i].emoji == "🐈"));
        for e in ["😀", "🍕", "😀"] {
            remember(e);
        }
        assert_eq!(recent()[..2], ["😀".to_owned(), "🍕".to_owned()]);
        for i in 0..40 {
            remember(all[i].emoji);
        }
        assert_eq!(recent().len(), RECENT_MAX);
    }

    #[test]
    fn right_click_asks_for_the_picker() {
        unsafe {
            crate::scroll::with_editor(|app| {
                let e = app.edit.get();
                let mut m: MSG = zeroed();
                while PeekMessageW(&mut m, app.hwnd, WM_CONTEXTMENU, WM_CONTEXTMENU, PM_REMOVE) != 0 {}
                // Rich Edit never sees the click: the window gets the request.
                SendMessageW(e.0, WM_RBUTTONDOWN, 2, 40 | 30 << 16);
                assert_eq!(SendMessageW(e.0, WM_RBUTTONUP, 0, 40 | 30 << 16), 0);
                assert_ne!(PeekMessageW(&mut m, app.hwnd, WM_CONTEXTMENU, WM_CONTEXTMENU, PM_REMOVE), 0);
                assert_eq!(m.wParam, e.0 as usize);
                let mut at = POINT { x: 40, y: 30 };
                ClientToScreen(e.0, &mut at);
                assert_eq!((m.lParam as i16 as i32, (m.lParam >> 16) as i16 as i32), (at.x, at.y));
                // A second request for the same click is ignored.
                SHOWN.with(|s| s.set((false, Some(std::time::Instant::now()))));
                assert!(recently_shown());
                SHOWN.with(|s| s.set((false, None)));
                assert!(!recently_shown());
            });
        }
    }

    #[test]
    fn picker_searches_browses_and_inserts() {
        unsafe {
            crate::scroll::with_editor(|app| {
                ShowWindow(app.hwnd, SW_SHOW);
                let e = app.edit.get();
                e.msg(EM_REPLACESEL, 1, wide("Hello world").as_ptr() as _);
                e.msg(EM_SETSEL, 6, 11);
                let picker = Picker::open(app, POINT { x: 700, y: 600 }).unwrap();
                // It stays inside the window.
                let mut r: RECT = zeroed();
                GetWindowRect(picker.hwnd, &mut r);
                let mut client: RECT = zeroed();
                GetClientRect(app.hwnd, &mut client);
                let mut corner = POINT { x: client.right, y: client.bottom };
                ClientToScreen(app.hwnd, &mut corner);
                assert!(r.right <= corner.x && r.bottom <= corner.y);
                // Every category, each tab scrolling to its own.
                let total = picker.cells.borrow().len();
                assert!(total >= catalog().len(), "{total}");
                picker.show_tab(4);
                let n = picker.selected.get().unwrap();
                assert_eq!(picker.emoji(n).unwrap().group, 4);
                assert!(picker.scroll.get() > 0);
                assert_eq!(picker.current_tab(), Some(4));
                picker.step(VK_DOWN);
                assert_eq!(picker.selected.get(), Some(n + COLUMNS));
                picker.step(VK_RIGHT);
                picker.step(VK_UP);
                assert_eq!(picker.selected.get(), Some(n + 1));
                picker.paint_test();
                // Search narrows the grid as you type.
                SetWindowTextW(picker.search, w!("party"));
                assert!(["🎉", "🥳"].contains(&picker.emoji(0).unwrap().emoji));
                assert!(picker.cells.borrow().len() < 10);
                picker.paint_test();
                // Down then Enter, from the keyboard, picks the emoji.
                // The scroll bar: hold the thumb and drag it to the end and
                // back, as far past the ends as the pointer goes.
                SetWindowTextW(picker.search, w!(""));
                let (total, gh) = (picker.height.get(), picker.grid_height());
                let (top, len) = picker.thumb().unwrap();
                assert!(top == GRID_TOP && picker.on_bar(WIDTH - 6, top + 5));
                picker.grab_bar(top + 5);
                assert_eq!(picker.scroll.get(), 0, "taking hold doesn't move it");
                picker.drag_bar(top + 5 + (gh - len) / 2);
                assert!((picker.scroll.get() - (total - gh) / 2).abs() < 60);
                picker.drag_bar(5000);
                assert_eq!(picker.scroll.get(), total - gh);
                picker.drag_bar(-5000);
                assert_eq!(picker.scroll.get(), 0);
                ReleaseCapture();
                assert!(picker.grab.get().is_none());
                // Scrolling under a resting pointer names the new emoji, and
                // moving between parts updates each of them.
                picker.point_at(Some((30, GRID_TOP + 200)));
                let was = picker.hot.get().unwrap();
                picker.set_scroll(CELL * 3);
                assert!(picker.hot.get().unwrap() > was);
                let b = picker.clip_box();
                picker.point_at(Some((b.0 + 5, b.1 + 5)));
                assert!(picker.hot.get().is_none() && picker.hot_clip.get());
                picker.step(VK_DOWN);
                assert!(picker.hot.get().is_none() && picker.mouse.get().is_none());
                // A full scroll through every emoji repaints quickly.
                let (began, mut frames) = (std::time::Instant::now(), 0);
                for y in (0..total - gh).step_by(CELL as usize * 3) {
                    picker.set_scroll(y);
                    UpdateWindow(picker.hwnd);
                    frames += 1;
                }
                eprintln!("emoji menu: {frames} frames, {:?} each", began.elapsed() / frames);
                let began = std::time::Instant::now();
                for n in 0..100 {
                    picker.point_at(Some((30 + CELL * (n % 8), GRID_TOP + 100)));
                    UpdateWindow(picker.hwnd);
                }
                eprintln!("emoji menu: hover {:?} each", began.elapsed() / 100);
                picker.point_at(None);
                SetWindowTextW(picker.search, w!("pizza"));
                assert_eq!(GetFocus(), picker.search, "typing goes to the search box");
                PostMessageW(picker.search, WM_KEYDOWN, VK_RETURN as usize, 0);
                assert_eq!(choose(&picker), Some(Chosen::Emoji("🍕")));
                // The pizza's name shows at the bottom left, and the button
                // at the bottom right chooses Screen Clipping.
                assert_eq!(title_case(picker.emoji(0).unwrap().name), "Pizza");
                let b = picker.clip_box();
                assert!(b.0 > picker.bounds.2 / 2 && b.0 + b.2 <= picker.bounds.2 - 8, "on the right");
                let (x, y) = (app.px(b.0 + b.2 / 2), app.px(b.1 + b.3 / 2));
                PostMessageW(picker.hwnd, WM_LBUTTONDOWN, 1, (x | y << 16) as isize);
                assert_eq!(choose(&picker), Some(Chosen::Clip));
                SetFocus(picker.search);
                // Esc clears the search first, then closes.
                PostMessageW(picker.search, WM_KEYDOWN, VK_ESCAPE as usize, 0);
                PostMessageW(picker.search, WM_KEYDOWN, VK_ESCAPE as usize, 0);
                assert_eq!(choose(&picker), None);
                assert!(window_text(picker.search).is_empty());
                eprintln!("colour emoji with Direct2D: {}", picker.color());
                drop(picker);
                insert(e, "🍕");
                assert_eq!(window_text(e.0), "Hello 🍕");
                assert_eq!(recent()[0], "🍕");
                // Recently used comes first next time.
                let again = Picker::open(app, POINT { x: 10, y: 10 }).unwrap();
                assert_eq!(again.emoji(0).unwrap().emoji, "🍕");
                assert_eq!(again.headers.borrow()[0].1, "Recently used");
                drop(again);
                e.msg(EM_UNDO, 0, 0);
                assert_eq!(window_text(e.0), "Hello world");
            });
        }
    }
}
