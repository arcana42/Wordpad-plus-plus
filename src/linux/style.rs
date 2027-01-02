//! The Wordpad++ look: a sapphire title bar, ribbon, menus, dialogs and
//! status bar around a white page, or glassy black around a charcoal page in
//! dark mode. Colors follow the Windows version.
use crate::dark_chrome as glass;
use gtk::gdk;
use std::cell::{Cell, RefCell};

/// Chrome colors as 0xRRGGBB.
#[derive(Clone, Copy)]
pub struct Palette {
    pub panel: u32,
    pub paper: u32,
    pub ink: u32,
    pub dim: u32,
    pub line: u32,
    pub accent: u32,
    pub hover: u32,
    pub active: u32,
    pub field: u32,
}
pub const LIGHT: Palette = Palette {
    panel: 0x101722,
    paper: 0xffffff,
    ink: 0xe9f0fc,
    dim: 0x9aabc3,
    line: 0x26334b,
    accent: 0x71a7ff,
    hover: 0x26334b,
    active: 0x19345f,
    field: 0x1a273a,
};
pub const DARK: Palette = Palette {
    panel: 0x141414,
    paper: 0x1f1f1f,
    ink: 0xf5f5f5,
    dim: 0xbdbdbd,
    line: 0x2a2a2a,
    accent: 0x76caff,
    hover: 0x2c2c2c,
    active: 0x22333f,
    field: 0x232323,
};
thread_local! {
    static DARK_MODE: Cell<bool> = const { Cell::new(false) };
    static FILLS: RefCell<(Option<gtk::CssProvider>, Vec<u32>)> = const { RefCell::new((None, Vec::new())) };
}
pub fn set_dark(on: bool) {
    DARK_MODE.with(|d| d.set(on));
}
pub fn palette() -> Palette {
    if DARK_MODE.with(|d| d.get()) {
        DARK
    } else {
        LIGHT
    }
}
pub fn rgb(c: u32) -> (f64, f64, f64) {
    (
        (c >> 16 & 255) as f64 / 255.,
        (c >> 8 & 255) as f64 / 255.,
        (c & 255) as f64 / 255.,
    )
}

/// Rules shared by both palettes. `{p}` stands for the palette prefix.
const SHARED: &str = r#"
{p} { background-color: @panel; color: @ink; }
{p} headerbar.wordpad-titlebar { background: @panel; color: @ink; min-height: 42px; padding: 0 0 0 4px; border: none; box-shadow: none; }
{p} headerbar.wordpad-titlebar .title { font-size: 13px; font-weight: normal; color: @ink; }
{p} headerbar.wordpad-titlebar button { color: @ink; background: none; border: none; box-shadow: none; border-radius: 5px; min-height: 32px; padding: 0 9px; margin: 0 1px; }
{p} headerbar.wordpad-titlebar button.wordpad-menu-title { font-size: 14px; }
{p} headerbar.wordpad-titlebar button:hover, {p} headerbar.wordpad-titlebar button:checked { background: @hover; }
{p} headerbar.wordpad-titlebar windowcontrols button { border-radius: 0; min-width: 46px; min-height: 42px; margin: 0; padding: 0; }
{p} headerbar.wordpad-titlebar windowcontrols button image, {p} headerbar.wordpad-titlebar windowcontrols button .wp-icon { background: none; color: @ink; }
{p} headerbar.wordpad-titlebar windowcontrols button.close:hover { background: #c42b1c; }
{p} headerbar.wordpad-titlebar windowcontrols button.close:hover image, {p} headerbar.wordpad-titlebar windowcontrols button.close:hover .wp-icon { color: white; }

{p} .wordpad-ribbon { background: @panel; }
{p} .wordpad-ribbon button { color: @ink; background: none; border: none; box-shadow: none; border-radius: 5px; padding: 0; margin: 0; min-width: 0; min-height: 0; outline-color: @accent; }
{p} .wordpad-ribbon button:hover { background: @hover; }
{p} .wordpad-ribbon button.active { background: @active; color: @accent; }
{p} .wordpad-ribbon button image, {p} .wordpad-ribbon .accent, {p} .wordpad-ribbon button .wp-icon { color: @accent; }
{p} .wordpad-ribbon .big-label { font-size: 12px; }
{p} .wordpad-ribbon .small-label { font-size: 13px; }
{p} .wordpad-ribbon .tiny-label { font-size: 11px; }
{p} .wordpad-ribbon .tool-text { font-size: 16px; }
{p} .wordpad-ribbon .separator { background: none; min-width: 1px; }

{p} popover.wordpad-menu > contents { background: @menu-panel; color: @menu-ink; border: 1px solid @menu-line; border-radius: 6px; padding: 3px; box-shadow: 0 4px 14px rgba(0,0,0,0.35); }
{p} popover.wordpad-menu button { background: none; border: none; box-shadow: none; color: @menu-ink; border-radius: 5px; padding: 0 8px 0 4px; min-height: 31px; outline-color: @menu-accent; }
{p} popover.wordpad-menu button:hover, {p} popover.wordpad-menu button:focus { background: @menu-hover; }
{p} popover.wordpad-menu button:disabled { color: @menu-dim; }
{p} popover.wordpad-menu .icon, {p} popover.wordpad-menu image, {p} popover.wordpad-menu .wp-icon { color: @menu-accent; }
{p} popover.wordpad-menu .detail { color: @menu-dim; font-size: 12px; }
{p} popover.wordpad-menu .heading { color: @menu-accent; font-weight: 600; font-size: 14px; padding: 6px 10px; }
{p} popover.wordpad-menu .menu-line { background: @menu-line; min-height: 1px; margin: 4px 9px; }
{p} popover.wordpad-menu .side { background: @menu-side; border-left: 1px solid @menu-line; border-radius: 0 5px 5px 0; }
{p} popover.wordpad-menu .menu-row { font-size: 14px; }
{p} popover.wordpad-menu .recent-title { font-size: 14px; font-weight: 500; }
{p} popover.wordpad-menu .pane-switch { font-size: 14px; padding: 0 6px; min-height: 30px; border-bottom: 2px solid transparent; border-radius: 5px 5px 0 0; }
{p} popover.wordpad-menu .pane-switch:checked { color: @menu-accent; font-weight: 600; background: @menu-hover; border-bottom-color: @menu-accent; }
{p} popover.wordpad-menu .split { border-left: 1px solid @menu-line; border-radius: 0 5px 5px 0; }
{p} popover.wordpad-menu .swatch { padding: 0; min-width: 0; min-height: 0; border-radius: 0; border: 2px solid transparent; }
{p} popover.wordpad-menu .swatch:hover { border-color: #ffc153; background: none; }
{p} popover.wordpad-menu .swatch.chosen { border-color: @menu-accent; }
{p} popover.wordpad-menu .swatch > box { border: 1px solid @menu-line; }
{p} popover.wordpad-menu .picker-cell { min-width: 15px; min-height: 15px; padding: 0; margin: 1px; border-radius: 1px; border: 1px solid @menu-line; background: @menu-panel; }
{p} popover.wordpad-menu .picker-cell.chosen { background: @menu-hover; border-color: @menu-accent; }
{p} popover.wordpad-menu entry, {p} popover.wordpad-menu spinbutton { background: @field; color: @menu-ink; border: 1px solid @menu-line; }
{p} popover.wordpad-menu button.wordpad-primary { background: #1254b8; color: white; padding: 0 14px; }

{p} .wordpad-findbar { background: @panel; padding: 7px 18px; box-shadow: inset 0 -1px @line; }
{p} .wordpad-findbar entry { background: @find-field; color: @find-ink; border: none; border-radius: 5px; border-bottom: 2px solid @line; min-height: 30px; box-shadow: none; }
{p} .wordpad-findbar entry:focus-within { border-bottom-color: @accent; outline: none; }
{p} .wordpad-findbar button { background: none; border: none; box-shadow: none; color: @accent; font-size: 14px; border-radius: 5px; padding: 0 6px; min-height: 32px; }
{p} .wordpad-findbar button:hover { background: @hover; }
{p} .wordpad-findbar button.close { color: @ink; }

{p} .wordpad-status { background: @panel; color: @dim; font-size: 12px; min-height: 30px; box-shadow: inset 0 1px @line; padding: 0 0 0 18px; }
{p} .wordpad-status .divider { background: @line; min-width: 1px; margin: 7px 0; }
{p} .wordpad-status button { background: none; border: none; box-shadow: none; color: @ink; font-size: 12px; border-radius: 5px; padding: 0 6px; min-height: 26px; min-width: 0; }
{p} .wordpad-status button:hover { background: @hover; }
{p} .wordpad-status button image, {p} .wordpad-status button .wp-icon { color: @accent; }
{p} .wordpad-status .zoom { color: @dim; }

{p} .wordpad-page-area { background: @paper; box-shadow: inset 0 1px @page-edge; }
{p} textview.wordpad-page, {p} textview.wordpad-page text { background-color: @paper; color: @text; }
{p} picture.wordpad-float.selected { outline: 2px solid @accent; outline-offset: 1px; }
{p} box.wordpad-float-handle { background: @accent; border: 1px solid white; border-radius: 2px; min-width: 8px; min-height: 8px; }
{p} textview.wordpad-cell, {p} textview.wordpad-cell text { background-color: transparent; color: @text; }
{p} textview.wordpad-area, {p} textview.wordpad-area text { background-color: @paper; color: @text; }
{p} .wordpad-header-summary { background: @paper; color: @header-ink; font-size: 13px; padding: 0 18px; min-height: 31px; box-shadow: inset 0 -1px @header-line; }
{p} .wordpad-table-cell { border: 1px solid @cell-border; margin-right: -1px; margin-bottom: -1px; }
{p} .wordpad-ruler { background: @panel; }
{p} .wordpad-tab-strip { background: @panel; }
{p} .wordpad-tab-strip > scrolledwindow { box-shadow: inset 0 -1px @line; }
{p} .wordpad-tabs { padding: 5px 14px 0 0; }
{p} .wordpad-toc-slot { padding: 5px 0 0 8px; }
{p} .wordpad-toc-slot button.wordpad-tab { background: @field; color: @ink; border: 1px solid @line; border-bottom: none; border-radius: 6px 6px 0 0; box-shadow: none; padding: 2px 14px; min-height: 24px; font-size: 12px; opacity: 0; }
{p} .wordpad-toc-slot button.wordpad-tab:hover { background: @hover; opacity: 1; }
{p} .wordpad-toc-slot button.wordpad-tab:hover:not(.active) { box-shadow: inset 0 -1px @line; }
{p} .wordpad-toc-slot button.wordpad-tab.active { background: @paper; color: @text; border-color: @accent; opacity: 1; }
{p} .wordpad-tabs button.wordpad-tab { background: @field; color: @ink; border: 1px solid @line; border-bottom: none; border-radius: 6px 6px 0 0; box-shadow: none; padding: 2px 14px; min-height: 24px; font-size: 12px; }
{p} .wordpad-tabs button.wordpad-tab:hover { background: @hover; }
{p} .wordpad-tabs button.wordpad-tab.active { background: @paper; color: @text; border-color: @accent; }
{p} .wordpad-page-strip { background: @panel; box-shadow: inset -1px 0 @line; }
{p} .wordpad-page-tabs { padding: 10px 0 10px 8px; }
{p} .wordpad-page-tabs button.wordpad-page-tab { background: none; color: @ink; border: 1px solid transparent; border-right: none; border-radius: 6px 0 0 6px; box-shadow: none; padding: 4px 12px; min-height: 26px; font-size: 12px; }
{p} .wordpad-page-tabs button.wordpad-page-tab { border-radius: 5px; margin-right: 8px; border: 1px solid transparent; }
{p} .wordpad-page-tabs button.wordpad-page-tab:hover,
{p} .wordpad-page-tabs button.wordpad-page-tab.active { background: @hover; border-color: transparent; }
{p} .wordpad-page-tabs button.wordpad-page-tab.subpage { font-style: italic; }
{p} .wordpad-page-tabs button.wordpad-page-tab:disabled { opacity: 0.45; }
{p} .wordpad-page-tabs button.wordpad-page-tab .detail { font-size: 11px; opacity: 0.6; }
{p} .wordpad-ribbon.pdf button:disabled { opacity: 0.35; }
{p} .wordpad-ribbon.pdf.narrow .big-label, {p} .wordpad-ribbon.pdf.narrow .tiny-label { font-size: 10px; }
{p} .wordpad-pdf-head { color: @ink; opacity: 0.7; font-size: 11px; font-weight: 600; padding: 9px 12px 2px 12px; }
{p} .wordpad-page-tabs listview { background: none; }
{p} .wordpad-page-tabs listview > row { background: none; color: @ink; border-radius: 5px; margin-right: 8px; padding: 4px 12px; min-height: 26px; font-size: 12px; outline-offset: -2px; }
{p} .wordpad-page-tabs listview > row:hover, {p} .wordpad-page-tabs listview > row:selected { background: @hover; color: @ink; }
{p} .wordpad-page-tabs button.wordpad-toc-row { background: none; color: @ink; border: none; border-radius: 5px; box-shadow: none; padding: 3px 6px; min-height: 24px; font-size: 12px; margin-right: 8px; }
{p} .wordpad-page-tabs button.wordpad-toc-row:hover { background: @hover; }
{p} .wordpad-page-tabs button.wordpad-toc-row.active { background: @paper; color: @text; box-shadow: inset 2px 0 @accent; }
{p} .wordpad-page-tabs button.wordpad-toc-row.subpage { font-style: italic; }

{p} scrolledwindow.wordpad-scroll > scrollbar.vertical { background: @scroll-strip; border: none; min-width: 18px; }
{p} scrolledwindow.wordpad-scroll > scrollbar.vertical slider { background: @scroll-thumb; min-width: 6px; border-radius: 6px; border: none; margin: 0 6px; }
{p} scrolledwindow.wordpad-scroll > scrollbar.vertical button { color: @scroll-thumb; min-height: 16px; min-width: 18px; padding: 0; }

{p} window.wordpad-dialog, {p}.wordpad-dialog { background: @panel; color: @ink; }
{p} .wordpad-dialog entry, {p} .wordpad-dialog spinbutton, {p}.wordpad-dialog entry, {p}.wordpad-dialog spinbutton { background: @field; color: @ink; border: 1px solid @line; }
{p} .wordpad-dialog button, {p}.wordpad-dialog button { background: @hover; color: @ink; border: none; box-shadow: none; }
{p} .wordpad-dialog button:hover, {p}.wordpad-dialog button:hover { background: @active; }
{p} .wordpad-dialog button.suggested-action, {p}.wordpad-dialog button.suggested-action { background: #1254b8; color: white; }
{p} .wordpad-dialog headerbar, {p}.wordpad-dialog headerbar { background: @panel; color: @ink; box-shadow: inset 0 -1px @line; }
{p} .wordpad-dialog .problem, {p}.wordpad-dialog .problem { color: @ink; font-weight: 600; }
{p} .wordpad-dialog .dim-label, {p}.wordpad-dialog .dim-label { color: @dim; }

popover.wordpad-menu button:disabled, .wordpad-dialog button:disabled { opacity: 0.45; }
.wordpad-toast { background: rgba(23,35,53,0.92); color: white; padding: 6px 14px; border-radius: 14px; }
.wordpad-preview { background: #5d6b80; }
.wordpad-color-bar { min-height: 3px; min-width: 16px; border: 1px solid alpha(currentColor, 0.5); }
"#;

fn hex(c: u32) -> String {
    format!("#{c:06x}")
}
fn css() -> String {
    let mut out = String::new();
    for (prefix, p, menu, extra) in [
        (
            ".wordpad",
            LIGHT,
            [
                0x101722, 0x152136, 0xf0f5ff, 0xaebed7, 0x334765, 0x88b8ff, 0x234577,
            ],
            [
                0xffffff, 0x101722, 0xdddddd, 0x172335, 0x425775, 0xd8e0ec, 0x849abd, 0xf5f7fa,
                0x8194ad,
            ],
        ),
        (
            ".wordpad.wordpad-dark",
            DARK,
            [
                0x1b1b1b, 0x161616, 0xf5f5f5, 0xbdbdbd, 0x333333, 0x76caff, 0x26343e,
            ],
            [
                0x232323, 0xf5f5f5, 0x0c0c0c, 0xe8e8e8, 0xc2ccdc, 0x394351, 0x6d7a8d, 0x1a1a1a,
                0x8a8a8a,
            ],
        ),
    ] {
        let mut block = SHARED.replace("{p}", prefix);
        let names = [
            ("@menu-panel", menu[0]),
            ("@menu-side", menu[1]),
            ("@menu-ink", menu[2]),
            ("@menu-dim", menu[3]),
            ("@menu-line", menu[4]),
            ("@menu-accent", menu[5]),
            ("@menu-hover", menu[6]),
            ("@find-field", extra[0]),
            ("@find-ink", extra[1]),
            ("@page-edge", extra[2]),
            ("@text", extra[3]),
            ("@header-ink", extra[4]),
            ("@header-line", extra[5]),
            ("@cell-border", extra[6]),
            ("@scroll-strip", extra[7]),
            ("@scroll-thumb", extra[8]),
            ("@panel", p.panel),
            ("@paper", p.paper),
            ("@ink", p.ink),
            ("@dim", p.dim),
            ("@line", p.line),
            ("@accent", p.accent),
            ("@hover", p.hover),
            ("@active", p.active),
            ("@field", p.field),
        ];
        for (name, value) in names {
            block = block.replace(name, &hex(value));
        }
        out.push_str(&block);
    }
    let stops = |colors: &[(i32, u32)]| {
        colors.iter().map(|(p, c)| format!("{} {p}%", hex(*c)))
            .collect::<Vec<_>>().join(", ")
    };
    let hover = hex(LIGHT.hover);
    let ink = hex(LIGHT.ink);
    // Dark mode outlines the page you're on in the accent blue.
    let dark_accent = hex(DARK.accent);
    let dark_row = hex(crate::shared::DARK_ROW);
    let top = stops(&glass::TOP);
    let side = stops(&glass::SIDE);
    let menu_hover = hex(glass::MENU_HOVER);
    let menu_line = hex(glass::MENU_EDGE);
    out.push_str(&format!(r#"
.wordpad:not(.wordpad-dark) .wordpad-toc-slot button.wordpad-tab.active,
.wordpad:not(.wordpad-dark) .wordpad-page-tabs button.wordpad-page-tab.active,
.wordpad:not(.wordpad-dark) .wordpad-page-tabs button.wordpad-toc-row.active {{
    background: {hover}; color: {ink};
}}
.wordpad headerbar.wordpad-titlebar button.wordpad-menu-title:hover,
.wordpad headerbar.wordpad-titlebar button.wordpad-menu-title:checked,
.wordpad popover.wordpad-menu.notebook-menu button:hover,
.wordpad popover.wordpad-menu.notebook-menu button:focus {{
    background: {menu_hover};
}}
.wordpad popover.wordpad-menu.notebook-menu .side {{
    background: transparent;
    border-left-color: {menu_line};
}}
.wordpad popover.wordpad-menu.notebook-menu > contents {{
    background: linear-gradient(to right, {top});
    background-size: 280% 100%;
    background-position: left top;
    border-color: {menu_line};
    color: #f5f5f5;
}}
.wordpad popover.wordpad-menu.notebook-menu button {{ color: #f5f5f5; }}
.wordpad popover.wordpad-menu.notebook-menu .menu-line {{ background: {menu_line}; }}
.wordpad popover.wordpad-menu.notebook-menu .split {{ border-left-color: {menu_line}; }}
.wordpad.wordpad-dark .wordpad-tab-strip,
.wordpad.wordpad-dark headerbar.wordpad-titlebar,
.wordpad.wordpad-dark .wordpad-ribbon {{
    background: linear-gradient(to right, {top});
}}
.wordpad.wordpad-dark headerbar.wordpad-titlebar {{ box-shadow: none; }}
.wordpad.wordpad-dark .wordpad-tabs button.wordpad-tab:not(.active) {{
    background: transparent;
    border-color: transparent;
}}
.wordpad.wordpad-dark .wordpad-tabs button.wordpad-tab:not(.active):not(:hover)
    + button.wordpad-tab:not(.active):not(:hover) {{
    background-image: linear-gradient(#373b43, #373b43);
    background-position: left center;
    background-repeat: no-repeat;
    background-size: 1px 55%;
}}
.wordpad.wordpad-dark .wordpad-tabs button.wordpad-tab:not(.active):hover {{
    background: #1c2028;
    border-radius: 6px;
}}
.wordpad.wordpad-dark .wordpad-page-strip {{
    background: linear-gradient(to bottom, {side});
}}
.wordpad.wordpad-dark .wordpad-toc-slot button.wordpad-tab:hover,
.wordpad.wordpad-dark .wordpad-toc-slot button.wordpad-tab.active {{
    background: {dark_row};
}}
.wordpad.wordpad-dark .wordpad-page-tabs button.wordpad-page-tab,
.wordpad.wordpad-dark .wordpad-page-tabs button.wordpad-toc-row {{
    border-radius: 3px;
}}
.wordpad.wordpad-dark .wordpad-page-tabs button.wordpad-page-tab:hover,
.wordpad.wordpad-dark .wordpad-page-tabs button.wordpad-toc-row:hover {{
    background: {dark_row};
}}
.wordpad.wordpad-dark .wordpad-page-tabs button.wordpad-page-tab.active {{
    background: {dark_row}; color: #e8e8e8; border-color: {dark_accent};
}}
.wordpad.wordpad-dark .wordpad-page-tabs button.wordpad-toc-row.active {{
    background: {dark_row}; color: #e8e8e8;
}}
"#));
    out
}

pub fn install() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_data(&css());
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

/// A CSS class that paints a background color, for table cells and swatches.
pub fn fill_class(rgb: u32) -> String {
    let name = format!("wordpad-fill-{rgb:06x}");
    FILLS.with(|f| {
        let mut f = f.borrow_mut();
        if !f.1.contains(&rgb) {
            f.1.push(rgb);
            let css: String =
                f.1.iter()
                    .map(|c| format!(".wordpad-fill-{c:06x} {{ background-color: #{c:06x}; }}\n"))
                    .collect();
            if f.0.is_none() {
                if let Some(display) = gdk::Display::default() {
                    let p = gtk::CssProvider::new();
                    gtk::style_context_add_provider_for_display(
                        &display,
                        &p,
                        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
                    );
                    f.0 = Some(p);
                }
            }
            if let Some(p) = &f.0 {
                p.load_from_data(&css);
            }
        }
    });
    name
}
