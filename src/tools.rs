//! Ribbon commands and embedded Windows objects.
use super::*;
use files::Result;
use windows_sys::Win32::Globalization::{GetDateFormatW, GetTimeFormatW};
#[path = "panel.rs"]
mod panel;
pub fn dates() -> [String; 7] {
    let formatted = |time: bool, flags: u32, pattern: &str| {
        let mut buf = [0u16; 256];
        let s = wide(pattern);
        let fmt = if pattern.is_empty() {
            null()
        } else {
            s.as_ptr()
        };
        unsafe {
            if time {
                GetTimeFormatW(0x400, flags, null(), fmt, buf.as_mut_ptr(), 256);
            } else {
                GetDateFormatW(0x400, flags, null(), fmt, buf.as_mut_ptr(), 256);
            }
        }
        unwide(&buf)
    };
    let date = formatted(false, 1, "");
    let time = formatted(true, 1, "");
    [
        format!("{date}  {time}"),
        date,
        formatted(false, 2, ""),
        formatted(false, 0, "yyyy-MM-dd"),
        formatted(false, 0, "MMM d, yyyy"),
        time,
        formatted(true, 0, ""),
    ]
}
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
pub unsafe fn open(app: &App, id: u16) -> Result<()> {
    panel::show(app, id)
}

#[path = "ole.rs"]
mod ole;
pub use ole::{browse_object, capture_objects, embedded_objects, enable_storage, object_positions};

type Raw = *mut std::ffi::c_void;
#[derive(Default)]
struct ComPtr(Raw);
impl ComPtr {
    // Slots are defined by IUnknown and IRichEditOle in richole.h.
    unsafe fn slot(&self, i: usize) -> Raw {
        let table = *(self.0 as *const *const Raw);
        *table.add(i)
    }
}
impl Drop for ComPtr {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                let release: unsafe extern "system" fn(Raw) -> u32 =
                    std::mem::transmute(self.slot(2));
                release(self.0);
            }
        }
    }
}
unsafe fn interface(e: Editor) -> Result<ComPtr> {
    let mut ole = ComPtr::default();
    e.msg(WM_USER + 60, 0, mut_ptr(&mut ole.0));
    if ole.0.is_null() {
        Err("This editor does not support OLE.".into())
    } else {
        Ok(ole)
    }
}
pub unsafe fn has_objects(e: Editor) -> bool {
    if let Ok(ole) = interface(e) {
        let count: unsafe extern "system" fn(Raw) -> i32 = std::mem::transmute(ole.slot(4));
        return count(ole.0) > 0;
    }
    false
}
