//! GTK 4 front end for Linux.
pub mod autosave;
pub mod canvas;
pub mod clip;
pub mod clipboard;
pub mod dialogs;
pub mod gdi;
pub mod icons;
pub mod menus;
pub mod open;
pub mod package;
pub mod preview;
pub mod ribbon;
pub mod rtf;
pub mod style;
pub mod widgets;
pub mod window;

use gtk::{gio, glib, prelude::*};

pub const APP_ID: &str = "io.github.arcana42.WordpadPlusPlus";

/// The shortcut modifier: Command on macOS, Ctrl elsewhere. Accelerators use
/// GTK's matching <Primary>.
pub const PRIMARY: gtk::gdk::ModifierType = if cfg!(target_os = "macos") {
    gtk::gdk::ModifierType::META_MASK
} else {
    gtk::gdk::ModifierType::CONTROL_MASK
};

/// Show shortcuts the macOS way (⌘⇧P rather than Ctrl+Shift+P) on macOS.
#[cfg(target_os = "macos")]
pub fn keys(text: &'static str) -> &'static str {
    use std::{cell::RefCell, collections::HashMap};
    thread_local! {
        static SHOWN: RefCell<HashMap<&'static str, &'static str>> = RefCell::default();
    }
    if !text.contains("Ctrl+") {
        return text;
    }
    SHOWN.with(|m| {
        *m.borrow_mut().entry(text).or_insert_with(|| {
            let mac = text.replace("Ctrl+Shift+", "⇧⌘").replace("Ctrl+", "⌘");
            Box::leak(mac.into_boxed_str())
        })
    })
}
#[cfg(not(target_os = "macos"))]
pub fn keys(text: &'static str) -> &'static str {
    text
}

/// Where Wordpad++ keeps files it can make again: ~/Library/Caches on macOS,
/// $XDG_CACHE_HOME or ~/.cache elsewhere.
fn cache_dir() -> Option<std::path::PathBuf> {
    let home = || std::env::var_os("HOME").map(std::path::PathBuf::from);
    if cfg!(target_os = "macos") {
        return home().map(|h| h.join("Library/Caches"));
    }
    std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| home().map(|h| h.join(".cache")))
}

/// In Wordpad++.app, GTK and the libraries under it come from
/// Contents/Resources: point them there before GTK starts. The image loader
/// list needs absolute paths, so it is written out for this location.
#[cfg(target_os = "macos")]
fn use_bundle() {
    use std::path::PathBuf;
    let Some(res) = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("Resources")))
        .filter(|r| r.join("lib").is_dir())
    else {
        return;
    };
    let set = |key: &str, value: PathBuf| std::env::set_var(key, value);
    set("XDG_DATA_DIRS", res.join("share"));
    set("GSETTINGS_SCHEMA_DIR", res.join("share/glib-2.0/schemas"));
    set("FONTCONFIG_PATH", res.join("etc/fonts"));
    set("FONTCONFIG_FILE", res.join("etc/fonts/fonts.conf"));
    set("GTK_DATA_PREFIX", res.clone());
    set("GTK_EXE_PREFIX", res.clone());
    set("GTK_PATH", res.join("lib/gtk-4.0"));
    let loaders = res.join("lib/gdk-pixbuf-2.0/2.10.0");
    if let (Ok(template), Some(cache)) = (
        std::fs::read_to_string(loaders.join("loaders.cache.in")),
        cache_dir().map(|c| c.join("Wordpad++")),
    ) {
        let file = cache.join("loaders.cache");
        let text = template.replace("@LOADERS@", &loaders.join("loaders").to_string_lossy());
        if std::fs::create_dir_all(&cache).is_ok()
            && (std::fs::read_to_string(&file).ok().as_deref() == Some(text.as_str())
                || std::fs::write(&file, &text).is_ok())
        {
            set("GDK_PIXBUF_MODULE_FILE", file);
        }
    }
}

/// PNG images in the bundled multi-resolution application icon, by size.
fn icons() -> Vec<(u32, &'static [u8])> {
    let ico: &'static [u8] = include_bytes!("../wordpad.ico");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    ico[6..]
        .chunks_exact(16)
        .take(count)
        .filter_map(|e| {
            let size = if e[0] == 0 { 256 } else { e[0] as u32 };
            let len = u32::from_le_bytes(e[8..12].try_into().ok()?) as usize;
            let start = u32::from_le_bytes(e[12..16].try_into().ok()?) as usize;
            let png = ico.get(start..start + len)?;
            png.starts_with(b"\x89PNG").then_some((size, png))
        })
        .collect()
}

/// Write the application icon into a hicolor icon theme folder.
fn export_icons(root: &std::path::Path) -> std::io::Result<()> {
    for (size, png) in icons() {
        let dir = root.join(format!("{size}x{size}")).join("apps");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(format!("{APP_ID}.png")), png)?;
    }
    Ok(())
}

/// Make the icon available to GTK when Wordpad++ is not installed.
fn register_icon() {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let theme = gtk::IconTheme::for_display(&display);
    if theme.has_icon(APP_ID) {
        return;
    }
    if let Some(dir) = cache_dir().map(|b| b.join("wordpad-plus-plus").join("icons")) {
        if let Some((_, png)) = icons().into_iter().find(|i| i.0 == 128) {
            if std::fs::create_dir_all(&dir).is_ok()
                && std::fs::write(dir.join(format!("{APP_ID}.png")), png).is_ok()
            {
                theme.add_search_path(&dir);
            }
        }
    }
}

/// Each process shows one document window, as on Windows. Pass a file path
/// as the first argument to open it.
pub fn run() -> glib::ExitCode {
    #[cfg(target_os = "macos")]
    use_bundle();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--export-icons") {
        let Some(dir) = args.get(2) else {
            eprintln!("usage: wordpad-plus-plus --export-icons <hicolor folder>");
            return glib::ExitCode::FAILURE;
        };
        return match export_icons(std::path::Path::new(dir)) {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                glib::ExitCode::FAILURE
            }
        };
    }
    // Report the application ID as the window class too (X11 takes it from
    // the program name), so desktops match windows to WordpadPlusPlus.desktop
    // through its StartupWMClass under X11 and Wayland alike.
    glib::set_prgname(Some(APP_ID));
    let app = gtk::Application::new(
        Some(APP_ID),
        gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::NON_UNIQUE,
    );
    app.connect_startup(|_| {
        style::install();
        register_icon();
        gtk::Window::set_default_icon_name(APP_ID);
    });
    app.connect_activate(|app| {
        window::open_window(app, None);
    });
    app.connect_open(|app, files, _| {
        let path = files.first().and_then(|f| f.path());
        window::open_window(app, path);
    });
    app.run()
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_samples {
    use crate::odt::{Block, Font, Layout, Paragraph, Table};

    /// A document that exercises the editor: headings, lists, a link, a
    /// picture, a table with a nested grid, and a rule.
    pub fn showcase() -> Vec<Block> {
        let run = |s: &str, f: Font| (f, s.to_string());
        let para = |runs: Vec<(Font, String)>, layout: Layout| {
            Block::Para(Paragraph {
                runs,
                layout,
                ..Default::default()
            })
        };
        let bold = Font {
            effects: 1,
            ..Default::default()
        };
        let mut doc = crate::structure::sample();
        let list = |style: u16, s: &str| {
            para(
                vec![run(s, Font::default())],
                Layout {
                    list: style,
                    left: 720,
                    first: -360,
                    ..Default::default()
                },
            )
        };
        doc.insert(2, list(1, "Binoculars and a field guide"));
        doc.insert(3, list(1, "Water, snacks and a light jacket"));
        doc.insert(4, list(2, "Walk the ridge at dawn"));
        doc.insert(5, list(2, "Count species at the lake"));
        let link = Font {
            link: Some("https://example.com/birds".into()),
            ..Default::default()
        };
        doc.insert(
            6,
            para(
                vec![
                    run("Read the ", Font::default()),
                    run("bird survey", link),
                    run(" for details. ", Font::default()),
                    run(
                        "Highlighted",
                        Font {
                            back: Some(0xffff00),
                            ..Default::default()
                        },
                    ),
                    run(" and ", Font::default()),
                    run(
                        "red",
                        Font {
                            color: Some(0xc00000),
                            ..bold.clone()
                        },
                    ),
                    run(" text.", Font::default()),
                ],
                Layout::default(),
            ),
        );
        let png = crate::raster::png_for_tests();
        let mut pic = Paragraph::default();
        pic.extra
            .images
            .push(crate::pages::picture(png, false).unwrap());
        pic.runs.push(run(
            "A picture anchored at the start of this paragraph.",
            Font::default(),
        ));
        doc.push(Block::Para(pic));
        let inner = Table {
            rows: vec![vec![
                vec![Paragraph {
                    runs: vec![run("Nested A", Font::default())],
                    ..Default::default()
                }],
                vec![Paragraph {
                    runs: vec![run("Nested B", Font::default())],
                    ..Default::default()
                }],
            ]],
            widths: vec![],
        };
        let t = Table {
            rows: vec![vec![
                vec![Paragraph {
                    runs: vec![run("Outer cell", bold.clone())],
                    ..Default::default()
                }],
                vec![crate::layout::nested(inner)],
            ]],
            widths: vec![4000, 5000],
        };
        doc.push(Block::Table(t));
        doc.push(para(
            vec![run("The end.", Font::default())],
            Layout::default(),
        ));
        doc
    }

    #[test]
    #[ignore = "writes sample documents to WORDPADPP_SAMPLES"]
    fn write_samples() {
        let dir = std::path::PathBuf::from(std::env::var("WORDPADPP_SAMPLES").unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        let doc = showcase();
        std::fs::write(
            dir.join("Showcase.docx"),
            crate::docx::encode(&doc).unwrap(),
        )
        .unwrap();
        std::fs::write(dir.join("Showcase.odt"), crate::odt::encode(&doc).unwrap()).unwrap();
        std::fs::write(dir.join("Showcase.rtf"), super::rtf::encode(&doc)).unwrap();
        std::fs::write(
            dir.join("Field notes.odt"),
            crate::odt::encode(&crate::structure::sample()).unwrap(),
        )
        .unwrap();
    }
}
