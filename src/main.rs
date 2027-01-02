//! Wordpad++ entry point. Windows builds use Rich Edit, GDI and GDI+.
//! Linux and macOS builds use GTK 4, Cairo and Pango (the `linux` module).
//! All share the native DOCX, ODT, page layout and PDF code.
#![windows_subsystem = "windows"]

mod dark_chrome;

// Shared by every platform: documents, formats, layout and PDF, settings,
// recovery drafts and version history.
mod crypt;
mod charts;
mod docx;
mod files;
mod margins;
mod odt;
mod onenote;
mod onenote_write;
mod note_tags;
mod note_text;
mod book;
mod obsidian;
mod tabs;
mod outline;
mod pages;
mod pdf;
mod preserve;
mod prefs;
mod jxl;
mod history;
mod ink;
mod drafts;
mod shared;
mod swap;
mod conflicts;
mod watch;
mod sync;
mod recent;
mod shapes;

#[cfg(windows)]
include!("windows_main.rs");

#[cfg(not(windows))]
include!("linux_main.rs");

#[cfg(test)]
mod tests;
