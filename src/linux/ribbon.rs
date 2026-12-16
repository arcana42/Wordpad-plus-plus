//! The ribbon, laid out with the same proportions as the Windows version:
//! Clipboard, Font, Paragraph, Insert and Editing groups that scale with the
//! window width up to 1080 pixels and stay centered beyond it.
use gtk::{glib, prelude::*, subclass::prelude::*};
use std::{collections::HashMap, rc::Rc};

pub const HEIGHT: i32 = 81;
/// Offset of the ribbon below the title bar in the Windows coordinates.
const TOP: i32 = 42;

pub type Command = Rc<dyn Fn(&'static str, &gtk::Widget)>;
pub type Hover = Rc<dyn Fn(&'static str)>;

/// Help shown in the status bar when the pointer rests on a tool.
pub fn help(id: &str) -> &'static str {
    match id {
        "paste" => "Paste   Ctrl+V",
        "paste-menu" => "Paste options",
        "cut" => "Cut   Ctrl+X",
        "copy" => "Copy   Ctrl+C",
        "font" => "Font family",
        "size" => "Font size",
        "heading" => "Heading style",
        "bold" => "Bold   Ctrl+B",
        "italic" => "Italic   Ctrl+I",
        "underline" => "Underline   Ctrl+U",
        "strike" => "Strikethrough",
        "sub" => "Subscript",
        "super" => "Superscript",
        "color" => "Text color",
        "mark" => "Highlight color",
        "outdent" => "Decrease indent",
        "indent" => "Increase indent",
        "list" => "List style",
        "spacing" => "Line spacing",
        "align" => "Paragraph alignment",
        "undo" => "Undo   Ctrl+Z",
        "redo" => "Redo   Ctrl+Y",
        "clear" => "Clear formatting",
        "picture" => "Insert picture",
        "draw" => "Draw a picture",
        "table" => "Table",
        "date" => "Date and time",
        "link" => "Insert or edit link   Ctrl+K",
        "object" => "Embedded objects",
        "find" => "Find and replace   Ctrl+F",
        "replace" => "Replace   Ctrl+H",
        "all" => "Select all   Ctrl+A",
        "fold" => "Show or hide ribbon   Ctrl+F1",
        "file" => "File",
        "view" => "View",
        "preview" => "Page preview   Ctrl+Shift+P",
        "zoom-in" => "Zoom in",
        "zoom-out" => "Zoom out",
        "zoom-reset" => "Reset zoom",
        _ => "",
    }
}

/// Group positions for a window width, as (x, width).
fn groups(w: i32) -> Vec<(i32, i32)> {
    let specs = [120, 244, 138, 206, 108];
    let width = w.min(1080);
    let mut x = (w - width) / 2;
    specs
        .into_iter()
        .map(|size| {
            let a = x;
            x += size * width / 816;
            (a, x - a)
        })
        .collect()
}

/// Tool rectangles for a window width, in ribbon coordinates.
fn boxes(w: i32) -> HashMap<&'static str, (i32, i32, i32, i32)> {
    let mut out = HashMap::new();
    for (i, (x, span)) in groups(w).into_iter().enumerate() {
        let left = x + 6;
        let width = span - 12;
        let mut put = |id: &'static str, x: i32, y: i32, width: i32, h: i32| {
            out.insert(id, (left + x, y - TOP, (width - 1).max(1), h));
        };
        match i {
            0 => {
                let paste = (width * 45 / 100).min(width - 55);
                put("paste", 0, 48, paste, 52);
                put("paste-menu", 0, 100, paste, 18);
                put("cut", paste, 51, width - paste, 30);
                put("copy", paste, 83, width - paste, 30);
            }
            1 => {
                let step = width / 8;
                let name = width - 2 * step - 53;
                put("font", 0, 50, name, 29);
                put("size", name + 2, 50, 50, 29);
                put("heading", width - step * 2, 49, step * 2, 30);
                for (j, id) in [
                    "bold",
                    "italic",
                    "underline",
                    "strike",
                    "sub",
                    "super",
                    "color",
                    "mark",
                ]
                .into_iter()
                .enumerate()
                {
                    let x = j as i32 * width / 8;
                    put(id, x, 84, (j as i32 + 1) * width / 8 - x, 31);
                }
            }
            2 => {
                for (row, items) in [
                    ["outdent", "indent", "list", "spacing"],
                    ["align", "undo", "redo", "clear"],
                ]
                .into_iter()
                .enumerate()
                {
                    for (j, id) in items.into_iter().enumerate() {
                        let x = j as i32 * width / 4;
                        put(
                            id,
                            x,
                            49 + row as i32 * 35,
                            (j as i32 + 1) * width / 4 - x,
                            31,
                        );
                    }
                }
            }
            3 => {
                let cell = width / 5;
                for (j, id) in ["picture", "draw", "table"].into_iter().enumerate() {
                    put(id, j as i32 * cell, 48, cell, 69);
                }
                for (j, id) in ["date", "link", "object"].into_iter().enumerate() {
                    put(id, cell * 3, 46 + j as i32 * 24, width - cell * 3, 24);
                }
            }
            _ => {
                for (j, id) in ["find", "replace", "all"].into_iter().enumerate() {
                    put(id, 0, 46 + j as i32 * 24, width, 24);
                }
            }
        }
    }
    for (n, (x, _)) in groups(w).into_iter().skip(1).enumerate() {
        out.insert(["sep1", "sep2", "sep3", "sep4"][n], (x, 51 - TOP, 1, 62));
    }
    out
}

mod imp {
    use super::*;
    #[derive(Default)]
    pub struct RibbonBox;
    #[glib::object_subclass]
    impl ObjectSubclass for RibbonBox {
        const NAME: &'static str = "WordpadRibbon";
        type Type = super::RibbonBox;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for RibbonBox {
        fn dispose(&self) {
            while let Some(c) = self.obj().first_child() {
                c.unparent();
            }
        }
    }
    impl WidgetImpl for RibbonBox {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                (600, 816, -1, -1)
            } else {
                (HEIGHT, HEIGHT, -1, -1)
            }
        }
        fn size_allocate(&self, width: i32, _height: i32, _baseline: i32) {
            let boxes = boxes(width);
            let mut child = self.obj().first_child();
            while let Some(c) = child {
                let (x, y, w, h) = boxes
                    .get(c.widget_name().as_str())
                    .copied()
                    .unwrap_or((0, 0, 0, 0));
                let _ = c.measure(gtk::Orientation::Horizontal, -1);
                let _ = c.measure(gtk::Orientation::Vertical, w.max(0));
                c.size_allocate(&gtk::Allocation::new(x, y, w, h), -1);
                child = c.next_sibling();
            }
        }
    }
}
glib::wrapper! {
    /// Positions the tools by the Windows ribbon geometry.
    pub struct RibbonBox(ObjectSubclass<imp::RibbonBox>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
impl Default for RibbonBox {
    fn default() -> Self {
        glib::Object::new()
    }
}

pub struct Ribbon {
    pub root: RibbonBox,
    pub font: gtk::Label,
    pub size: gtk::Label,
    pub tools: HashMap<&'static str, gtk::Button>,
    pub ink: gtk::Box,
    pub marker: gtk::Box,
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class(class);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l
}
fn icon(name: &str, size: i32) -> gtk::Widget {
    super::icons::new(name, size)
}

/// Small tools drawn as lines, as on Windows: indent, outdent, spacing, justify
/// and the table grid.
fn lines(kind: &'static str) -> gtk::DrawingArea {
    let d = gtk::DrawingArea::new();
    d.set_content_width(if kind == "table" { 26 } else { 22 });
    d.set_content_height(if kind == "table" { 26 } else { 18 });
    d.set_halign(gtk::Align::Center);
    d.set_valign(gtk::Align::Center);
    d.set_draw_func(move |area, cr, w, _| {
        let p = super::style::palette();
        let active = area
            .parent()
            .and_then(|b| b.parent())
            .is_some_and(|b| b.has_css_class("active"));
        let ink = if active { p.accent } else { p.ink };
        let set = |c: u32| {
            let (r, g, b) = super::style::rgb(c);
            cr.set_source_rgb(r, g, b);
        };
        if kind == "table" {
            set(p.accent);
            let x = ((w - 23) / 2) as f64;
            for j in 0..=3 {
                cr.rectangle(x + j as f64 * 7., 2., 1., 19.);
                cr.rectangle(x, 2. + j as f64 * 6., 22., 1.);
            }
            let _ = cr.fill();
            return;
        }
        let x = ((w - 18) / 2) as f64;
        let pad = if kind == "justify" { 0. } else { 7. };
        set(ink);
        for j in 0..=3 {
            cr.rectangle(x + pad, 3. + j as f64 * 4., 18. - pad, 1.);
        }
        let _ = cr.fill();
        let layout = pangocairo::functions::create_layout(cr);
        let (text, color, size) = match kind {
            "indent" => ("›", p.accent, 15),
            "outdent" => ("‹", p.accent, 15),
            "spacing" => ("↕", ink, 12),
            _ => return,
        };
        let mut desc = gtk::pango::FontDescription::new();
        desc.set_absolute_size(size as f64 * gtk::pango::SCALE as f64);
        layout.set_font_description(Some(&desc));
        layout.set_text(text);
        let (_, lh) = layout.pixel_size();
        set(color);
        cr.move_to(x - 3., (18 - lh) as f64 / 2.);
        pangocairo::functions::show_layout(cr, &layout);
    });
    d
}

fn content(id: &'static str) -> (gtk::Widget, Option<gtk::Label>, Option<gtk::Box>) {
    let row = |name: &str, text: &str, small: bool| {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let i = icon(name, 16);
        i.set_size_request(24, -1);
        b.append(&i);
        let l = label(text, if small { "tiny-label" } else { "small-label" });
        l.set_xalign(0.);
        b.append(&l);
        b.upcast::<gtk::Widget>()
    };
    let big = |w: gtk::Widget, text: &str| {
        let b = gtk::Box::new(gtk::Orientation::Vertical, 1);
        b.set_valign(gtk::Align::Center);
        b.append(&w);
        b.append(&label(text, "big-label"));
        b.upcast::<gtk::Widget>()
    };
    let text = |markup: &str| {
        let l = gtk::Label::new(None);
        l.set_markup(markup);
        l.add_css_class("tool-text");
        l.upcast::<gtk::Widget>()
    };
    match id {
        "paste" => (
            big(icon("edit-paste-symbolic", 24).upcast(), "Paste"),
            None,
            None,
        ),
        "picture" => (
            big(icon("insert-image-symbolic", 24).upcast(), "Image"),
            None,
            None,
        ),
        "draw" => (
            big(icon("document-edit-symbolic", 24).upcast(), "Draw"),
            None,
            None,
        ),
        "table" => (big(lines("table").upcast(), "Table"), None, None),
        "paste-menu" => (icon("pan-down-symbolic", 16).upcast(), None, None),
        "cut" => (row("edit-cut-symbolic", "Cut", false), None, None),
        "copy" => (row("edit-copy-symbolic", "Copy", false), None, None),
        "date" => (row("x-office-calendar-symbolic", "Date", true), None, None),
        "link" => (row("insert-link-symbolic", "Link", true), None, None),
        "object" => (
            row("package-x-generic-symbolic", "Object", true),
            None,
            None,
        ),
        "find" => (row("edit-find-symbolic", "Find", true), None, None),
        "replace" => (
            row("edit-find-replace-symbolic", "Replace", true),
            None,
            None,
        ),
        "all" => (
            row("edit-select-all-symbolic", "Select all", true),
            None,
            None,
        ),
        "font" | "size" => {
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let value = label("", "small-label");
            value.set_xalign(0.);
            value.set_hexpand(true);
            value.set_margin_start(8);
            b.append(&value);
            let chevron = icon("pan-down-symbolic", 16);
            chevron.add_css_class("field-chevron");
            chevron.set_margin_end(6);
            b.append(&chevron);
            (b.upcast(), Some(value), None)
        }
        "heading" => {
            let b = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            b.set_halign(gtk::Align::Center);
            b.append(&label("H1", "small-label"));
            let chevron = icon("pan-down-symbolic", 16);
            b.append(&chevron);
            (b.upcast(), None, None)
        }
        "bold" => (text("<b>B</b>"), None, None),
        "italic" => (
            text("<i><span font_family='serif'>I</span></i>"),
            None,
            None,
        ),
        "underline" => (text("<u>U</u>"), None, None),
        "strike" => (text("<s>S</s>"), None, None),
        "sub" => (text("x₂"), None, None),
        "super" => (text("x²"), None, None),
        "color" | "mark" => {
            let b = gtk::Box::new(gtk::Orientation::Vertical, 1);
            b.set_halign(gtk::Align::Center);
            b.set_valign(gtk::Align::Center);
            if id == "color" {
                b.append(&text("<span weight='600'>A</span>"));
            } else {
                let i = icon("marker-symbolic", 16);
                b.append(&i);
            }
            let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            bar.add_css_class("wordpad-color-bar");
            bar.add_css_class(&super::style::fill_class(0));
            bar.set_halign(gtk::Align::Center);
            b.append(&bar);
            (b.upcast(), None, Some(bar))
        }
        "outdent" | "indent" | "spacing" => (lines(id).upcast(), None, None),
        "list" => (icon("view-list-bullet-symbolic", 16).upcast(), None, None),
        "align" => (
            icon("format-justify-center-symbolic", 16).upcast(),
            None,
            None,
        ),
        "undo" => (icon("edit-undo-symbolic", 16).upcast(), None, None),
        "redo" => (icon("edit-redo-symbolic", 16).upcast(), None, None),
        "clear" => (icon("edit-clear-symbolic", 16).upcast(), None, None),
        _ => (
            gtk::Box::new(gtk::Orientation::Horizontal, 0).upcast(),
            None,
            None,
        ),
    }
}

pub fn build(command: Command, hover: Hover) -> Ribbon {
    let root = RibbonBox::default();
    root.add_css_class("wordpad-ribbon");

    let mut tools = HashMap::new();
    let (mut font, mut size, mut ink, mut marker) = (None, None, None, None);
    for id in [
        "paste",
        "paste-menu",
        "cut",
        "copy",
        "font",
        "size",
        "heading",
        "bold",
        "italic",
        "underline",
        "strike",
        "sub",
        "super",
        "color",
        "mark",
        "outdent",
        "indent",
        "list",
        "spacing",
        "align",
        "undo",
        "redo",
        "clear",
        "picture",
        "draw",
        "table",
        "date",
        "link",
        "object",
        "find",
        "replace",
        "all",
    ] {
        let b = gtk::Button::new();
        b.set_widget_name(id);
        b.set_focus_on_click(false);
        b.set_overflow(gtk::Overflow::Hidden);
        let (child, value, bar) = content(id);
        b.set_child(Some(&child));
        if matches!(id, "font" | "size") {
            b.add_css_class("field");
        }
        b.update_property(&[gtk::accessible::Property::Label(help(id))]);
        let cmd = command.clone();
        b.connect_clicked(move |b| cmd(id, b.upcast_ref()));
        let motion = gtk::EventControllerMotion::new();
        let h = hover.clone();
        motion.connect_enter(move |_, _, _| h(help(id)));
        let h = hover.clone();
        motion.connect_leave(move |_| h(""));
        b.add_controller(motion);
        match id {
            "font" => font = value,
            "size" => size = value,
            "color" => ink = bar,
            "mark" => marker = bar,
            _ => {}
        }
        b.set_parent(&root);
        tools.insert(id, b);
    }
    for id in ["sep1", "sep2", "sep3", "sep4"] {
        let s = gtk::Box::new(gtk::Orientation::Vertical, 0);
        s.add_css_class("separator");
        s.set_widget_name(id);
        s.set_parent(&root);
    }
    Ribbon {
        root,
        font: font.unwrap(),
        size: size.unwrap(),
        tools,
        ink: ink.unwrap(),
        marker: marker.unwrap(),
    }
}

impl Ribbon {
    pub fn set_active(&self, id: &str, on: bool) {
        if let Some(b) = self.tools.get(id) {
            if on != b.has_css_class("active") {
                if on {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
                b.queue_draw();
                if let Some(c) = b.child() {
                    c.queue_draw();
                    let mut w = c.first_child();
                    while let Some(x) = w {
                        x.queue_draw();
                        w = x.next_sibling();
                    }
                }
            }
        }
    }
    pub fn set_enabled(&self, id: &str, on: bool) {
        if let Some(b) = self.tools.get(id) {
            b.set_sensitive(on);
        }
    }
    /// Show the last chosen text or highlight color under its button.
    pub fn set_swatch(bar: &gtk::Box, color: Option<u32>) {
        for c in bar.css_classes() {
            if c.starts_with("wordpad-fill-") {
                bar.remove_css_class(&c);
            }
        }
        match color {
            Some(c) => {
                bar.add_css_class(&super::style::fill_class(c));
                bar.set_opacity(1.);
            }
            None => bar.set_opacity(0.),
        }
    }
}

#[test]
fn ribbon_matches_windows_geometry() {
    let b = boxes(816);
    // Windows: Clipboard starts at 6, Paste is 45% of 108.
    assert_eq!(b["paste"], (6, 6, 47, 52));
    assert_eq!(b["sep1"].0, 120);
    let wide = boxes(1400);
    assert_eq!(wide["paste"].0, (1400 - 1080) / 2 + 6);
}
