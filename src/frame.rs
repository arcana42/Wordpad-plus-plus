use super::*;
pub const DARK: u16 = 44;
pub const MINIMIZE: u16 = 46;
pub const MAXIMIZE: u16 = 47;
pub const TABLE: u16 = 48;
pub const RULE: u16 = 49;
pub const ROW_ABOVE: u16 = 50;
pub const ROW_BELOW: u16 = 51;
pub const COL_LEFT: u16 = 52;
pub const COL_RIGHT: u16 = 53;
pub const SELECT_CELL: u16 = 54;
pub const SELECT_ROW: u16 = 55;
pub const SELECT_TABLE: u16 = 56;
pub const DELETE_ROW: u16 = 57;
pub const DELETE_COL: u16 = 58;
pub const DELETE_TABLE: u16 = 59;
pub const FIT_TABLE: u16 = 60;
pub const ALIGN_MENU: u16 = 87;
pub const PREVIEW: u16 = 61;
pub const ONE_COLUMN: u16 = 62;
pub const TWO_COLUMNS: u16 = 63;
pub const THREE_COLUMNS: u16 = 64;
pub const PICTURE: u16 = 65;
pub const FLOAT_SIDE: u16 = 66;
pub const REMOVE_PIC: u16 = 67;
pub const NESTED: u16 = 68;
pub const SHRINK_PIC: u16 = 69;
pub const GROW_PIC: u16 = 70;

pub const FOLD: u16 = 72;
pub const GROW: u16 = 73;
pub const SHRINK: u16 = 74;
pub const SUB: u16 = 75;
pub const SUPER: u16 = 76;
pub const LIST: u16 = 77;
pub const SPACING: u16 = 78;
pub const PARAGRAPH: u16 = 79;
pub const DATE: u16 = 80;
pub const DRAW: u16 = 81;
pub const LINK: u16 = 95;
pub const REPLACE_OPEN: u16 = 83;
pub const PASTE_MENU: u16 = 84;
pub const PASTE_TEXT: u16 = 85;
pub const STATUS: u16 = 86;
pub const CLEAR_MARK: u16 = 89;
pub const AUTO_COLOR: u16 = 90;
pub const REPLACE_ALL: u16 = 91;
pub const PAGE_SETUP: u16 = 94;
pub const SCROLL_MENU: u16 = 93;
pub const HEADING: u16 = 360;
pub const CLEAR_FORMAT: u16 = 361;
pub const AUTO_SAVE: u16 = 364;
pub const ENCRYPT: u16 = 365;
/// File → Sync, and its pane.
pub const SYNC: u16 = 366;
pub const SYNC_CONNECT: u16 = 367;
pub const SYNC_FOLDER: u16 = 368;
pub const SHOW_SCROLL: u16 = 362;
pub const BROWSE_OBJECT: u16 = 363;
pub const HEADING_FIRST: u16 = 370;
pub const HEADING_LAST: u16 = 376;
pub const OBJECT_FIRST: u16 = 400;
/// OneNote: next and previous page, section tabs and page tabs.
pub const NEXT_PAGE: u16 = 2998;
pub const PREVIOUS_PAGE: u16 = 2999;
pub const SECTION_FIRST: u16 = 3000;
pub const SECTION_LAST: u16 = 3999;
pub const PAGE_FIRST: u16 = 4000;
pub const PAGE_LAST: u16 = 5999;
/// The Table of Contents tab above the sidebar, its rows, and View → Sidebar.
pub const TOC_TAB: u16 = 6000;
pub const TOC_FIRST: u16 = 6001;
pub const TOC_LAST: u16 = 7999;
pub const SHOW_SIDEBAR: u16 = 8000;
/// The sidebar's right-click menu.
pub const NEW_PAGE: u16 = 8001;
pub const NEW_SUBPAGE: u16 = 8002;
pub const RENAME_TAB: u16 = 8003;
pub const SCROLL_HERE: u16 = 350;
pub const SCROLL_TOP: u16 = 351;
pub const SCROLL_BOTTOM: u16 = 352;
pub const PAGE_UP: u16 = 353;
pub const PAGE_DOWN: u16 = 354;
pub const LINE_UP: u16 = 355;
pub const LINE_DOWN: u16 = 356;
pub const SINGLE: u16 = 300;
pub const LINE_115: u16 = 301;
pub const LINE_150: u16 = 302;
pub const DOUBLE: u16 = 303;
pub const AFTER: u16 = 304;
pub const LIST_NONE: u16 = 310;
pub const LIST_LAST: u16 = 316;
/// OneNote's tags, in notebooks.
pub const TAG_TO_DO: u16 = 317;
pub const TAG_IMPORTANT: u16 = 318;
pub const TAG_QUESTION: u16 = 319;
pub const DATE_FIRST: u16 = 320;
pub const DATE_LAST: u16 = 326;
pub const NOWRAP: u16 = 330;
pub const WINDOW_WRAP: u16 = 331;
pub const PAGE_WRAP: u16 = 332;
pub const INCHES: u16 = 340;
pub const CM: u16 = 341;
pub const POINTS: u16 = 342;
pub const PICAS: u16 = 343;
pub const RIBBON_BOTTOM: i32 = 123;
#[derive(Clone, Copy)]
pub struct Caption {
    pub background: u32,
    pub foreground: u32,
    pub hover: u32,
}
impl Caption {
    pub unsafe fn system() -> Self {
        use windows_sys::Win32::System::Registry::*;
        let value = |key: &str, name: &str| {
            let mut n = 0u32;
            let result = RegGetValueW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                &mut n as *mut _ as _,
                &mut 4u32,
            );
            (result == 0).then_some(n)
        };
        let dwm = r"Software\Microsoft\Windows\DWM";
        let personalize = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
        let dark = value(personalize, "SystemUsesLightTheme") == Some(0);
        let mut bg = if dark { 0x202020 } else { 0xf3f5f9 };
        if value(dwm, "ColorPrevalence") == Some(1) {
            if let Some(color) = value(dwm, "AccentColor") {
                bg = rgb(color);
            }
        }
        let light_ink = ((bg >> 16) * 299 + (bg >> 8 & 255) * 587 + (bg & 255) * 114) < 140000;
        let foreground = if light_ink { 0xffffff } else { 0x14223a };
        let tint = |v: u32| {
            if light_ink {
                v + (255 - v) / 8
            } else {
                v * 91 / 100
            }
        };
        Self {
            background: bg,
            foreground,
            hover: tint(bg >> 16) << 16 | tint(bg >> 8 & 255) << 8 | tint(bg & 255),
        }
    }
}
impl App {
    pub unsafe fn non_client(&self, l: isize) -> isize {
        let h = self.hwnd;
        let mut point = POINT {
            x: l as i16 as _,
            y: (l >> 16) as i16 as _,
        };
        ScreenToClient(h, &mut point);
        let mut r = zeroed();
        GetClientRect(h, &mut r);
        let (x, y) = (point.x, point.y);
        if IsZoomed(h) == 0 {
            let d = self.px(5);
            let hit = match (x < d, x >= r.right - d, y < d, y >= r.bottom - d) {
                (true, _, true, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, true, _, true) => HTBOTTOMRIGHT,
                (true, _, _, _) => HTLEFT,
                (_, true, _, _) => HTRIGHT,
                (_, _, true, _) => HTTOP,
                (_, _, _, true) => HTBOTTOM,
                _ => 0,
            };
            if hit != 0 {
                return hit as _;
            }
        }
        if y < self.px(42) && self.hit(point) == 0 {
            return HTCAPTION as _;
        }
        HTCLIENT as _
    }
}
