// Linux and macOS crate root, included from main.rs. The document modules
// are declared in main.rs and shared with Windows. Platform code lives in
// src/linux.
// The Rich Edit projection helpers in layout.rs and structure.rs are Windows-only.
#[allow(dead_code)]
mod layout;
#[allow(dead_code)]
mod structure;

#[path = "linux/edit.rs"]
mod edit;
mod links {
    pub use crate::shared::{instruction, valid};
}
mod linux;
#[path = "linux/raster.rs"]
mod raster;
#[path = "linux/tools.rs"]
mod tools;
mod ui {
    pub use crate::linux::gdi::font;
}

// Names the shared drawing code expects from the crate root. On Linux the
// GDI subset in linux::gdi draws with Cairo.
#[allow(unused_imports)]
use files::Content;
#[allow(unused_imports)]
use linux::gdi::*;
#[allow(unused_imports)]
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::Arc,
};

#[allow(dead_code)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
#[allow(dead_code)]
fn unwide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&v| v == 0).unwrap_or(s.len())])
}
/// Convert 0xRRGGBB to a GDI COLORREF (0x00BBGGRR), as on Windows.
#[allow(dead_code)]
fn rgb(hex: u32) -> u32 {
    hex.swap_bytes() >> 8
}

/// Settings and drafts follow the XDG base directory specification:
/// $XDG_DATA_HOME/Wordpad++ or ~/.local/share/Wordpad++. On macOS they go in
/// ~/Library/Application Support/Wordpad++.
#[cfg(target_os = "macos")]
fn size_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())?;
    Some(home.join("Library/Application Support/Wordpad++/window-size.txt"))
}
#[cfg(not(target_os = "macos"))]
fn size_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|h| h.join(".local").join("share"))
        })?;
    Some(base.join("Wordpad++").join("window-size.txt"))
}

fn main() -> std::process::ExitCode {
    match linux::run().value() {
        0 => std::process::ExitCode::SUCCESS,
        _ => std::process::ExitCode::FAILURE,
    }
}
