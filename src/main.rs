//! Wordpad++ entry point. Windows builds use Rich Edit, GDI and GDI+.
//! Linux builds use GTK 4, Cairo and Pango. Both share the native DOCX,
//! ODT, page layout and PDF code.
#![windows_subsystem = "windows"]

mod dark_chrome;

#[cfg(windows)]
include!("windows_main.rs");

#[cfg(target_os = "linux")]
include!("linux_main.rs");
