//! View settings and the default font, remembered between sessions in
//! settings.txt beside window-size.txt: the ruler, status bar, scroll bar,
//! dark mode, and the last font and size chosen. New blank documents, plain
//! text files and new notebook text boxes start in that font. Also whether
//! the File menu shows recent documents or version history.
use std::{cell::RefCell, fs, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefs {
    pub ruler: bool,
    pub status: bool,
    pub scrollbar: bool,
    pub dark: bool,
    /// The font face, at most 31 characters (the Windows face name limit).
    pub face: String,
    /// The font size in twips (1/20 point).
    pub size: i32,
    /// The File menu shows the document's version history instead of the
    /// recent documents.
    pub versions: bool,
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            ruler: false,
            status: false,
            scrollbar: false,
            dark: false,
            face: "Calibri".into(),
            size: 240,
            versions: false,
        }
    }
}
impl Prefs {
    /// Read settings, keeping the default for anything missing or invalid.
    pub fn parse(text: &str) -> Self {
        let mut p = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            let flag = match value {
                "1" | "true" => Some(true),
                "0" | "false" => Some(false),
                _ => None,
            };
            match (key, flag) {
                ("ruler", Some(v)) => p.ruler = v,
                ("status", Some(v)) => p.status = v,
                ("scrollbar", Some(v)) => p.scrollbar = v,
                ("dark", Some(v)) => p.dark = v,
                ("versions", Some(v)) => p.versions = v,
                ("font", _) if valid_face(value) => p.face = value.into(),
                ("size", _) => {
                    if let Ok(size) = value.parse::<i32>() {
                        if (20..=32760).contains(&size) {
                            p.size = size;
                        }
                    }
                }
                _ => {}
            }
        }
        p
    }
    pub fn format(&self) -> String {
        let flag = |v: bool| if v { "1" } else { "0" };
        format!(
            "ruler={}\nstatus={}\nscrollbar={}\ndark={}\nfont={}\nsize={}\nversions={}\n",
            flag(self.ruler),
            flag(self.status),
            flag(self.scrollbar),
            flag(self.dark),
            self.face,
            self.size,
            flag(self.versions)
        )
    }
}
pub fn valid_face(face: &str) -> bool {
    !face.is_empty()
        && face.chars().count() <= 31
        && face.trim() == face
        && !face.chars().any(char::is_control)
}

fn file() -> Option<PathBuf> {
    // Tests never read or change the user's settings.
    if cfg!(test) {
        None
    } else {
        crate::size_file().map(|p| p.with_file_name("settings.txt"))
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Prefs>> = const { RefCell::new(None) };
}

/// The settings, read from disk the first time.
pub fn get() -> Prefs {
    CURRENT.with(|c| {
        c.borrow_mut()
            .get_or_insert_with(|| {
                file()
                    .and_then(|f| fs::read_to_string(f).ok())
                    .map(|t| Prefs::parse(&t))
                    .unwrap_or_default()
            })
            .clone()
    })
}

/// Change the settings and write them out if anything changed.
pub fn update(change: impl FnOnce(&mut Prefs)) {
    let old = get();
    let mut new = old.clone();
    change(&mut new);
    if new == old {
        return;
    }
    if let Some(path) = file() {
        if let Some(dir) = path.parent() {
            if fs::create_dir_all(dir).is_ok() {
                // Write a new file and rename it, so a crash can't leave half.
                let temp = path.with_extension("txt.new");
                if fs::write(&temp, new.format()).is_ok() && fs::rename(&temp, &path).is_err() {
                    let _ = fs::remove_file(&temp);
                }
            }
        }
    }
    CURRENT.with(|c| *c.borrow_mut() = Some(new));
}

/// Remember the font chosen in the ribbon or the font dialog. A face name
/// that is too long to keep, or an out-of-range size, leaves that part alone.
pub fn remember_font(face: Option<&str>, size: Option<i32>) {
    update(|p| {
        if let Some(face) = face.filter(|f| valid_face(f)) {
            p.face = face.into();
        }
        if let Some(size) = size.filter(|s| (20..=32760).contains(s)) {
            p.size = size;
        }
    })
}

#[test]
fn settings_round_trip_and_reject_bad_values() {
    let p = Prefs {
        ruler: true,
        status: true,
        scrollbar: false,
        dark: true,
        face: "Times New Roman".into(),
        size: 280,
        versions: true,
    };
    assert_eq!(Prefs::parse(&p.format()), p);
    // Unknown keys, bad values and a missing file keep the defaults.
    let q = Prefs::parse("ruler=yes\nsize=5\nfont=\nfont=a\x07b\ncolour=1\nstatus=1\r\ndark = 1\n");
    assert_eq!(
        q,
        Prefs {
            status: true,
            dark: true,
            ..Prefs::default()
        }
    );
    assert_eq!(Prefs::parse(""), Prefs::default());
    assert!(!valid_face(&"x".repeat(32)));
    assert!(valid_face("Cascadia Mono"));
    // Tests keep the settings in memory only.
    update(|p| p.dark = true);
    assert!(get().dark);
    remember_font(Some("Georgia"), Some(18 * 20));
    remember_font(Some(&"y".repeat(40)), Some(1));
    assert_eq!((get().face.as_str(), get().size), ("Georgia", 360));
}
