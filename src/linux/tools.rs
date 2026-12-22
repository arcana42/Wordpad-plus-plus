//! Locale-aware date stamps and list labels.
use gtk::glib;

/// Date and time formats offered by Insert → Date, in the user's locale.
pub fn dates() -> [String; 7] {
    let now = glib::DateTime::now_local().ok();
    let f = |fmt: &str| {
        now.as_ref()
            .and_then(|d| d.format(fmt).ok())
            .map(|s| s.to_string())
            .unwrap_or_default()
    };
    [
        f("%x  %X"),
        f("%x"),
        f("%A, %e %B %Y").replace("  ", " "),
        f("%Y-%m-%d"),
        f("%b %-d, %Y"),
        f("%X"),
        f("%H:%M"),
    ]
}

pub use crate::shared::list_label;

