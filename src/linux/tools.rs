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

#[test]
fn list_labels() {
    assert_eq!(list_label(1, 3), "• ");
    assert_eq!(list_label(2, 12), "12. ");
    assert_eq!(list_label(3, 28), "ab. ");
    assert_eq!(list_label(6, 14), "XIV. ");
}
