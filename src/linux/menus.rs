//! Menus drawn in the Wordpad++ palette: the popup lists of the ribbon and
//! context menu, the two-column File and View flyouts and the color palettes.
use gtk::{gdk, glib, prelude::*};
use std::rc::Rc;

pub type Run = Rc<dyn Fn()>;

#[derive(Clone)]
pub enum Icon {
    None,
    Named(&'static str),
    Glyph(&'static str),
    Rule,
}

#[derive(Clone)]
pub struct Row {
    pub label: String,
    pub icon: Icon,
    pub checked: bool,
    pub enabled: bool,
    pub heading: u8,
    pub detail: String,
    pub run: Run,
}

pub enum Entry {
    Item(Row),
    Line,
    Note(String),
}

/// A menu item that runs `f`.
pub fn item(label: &str, icon: Icon, f: impl Fn() + 'static) -> Entry {
    Entry::Item(Row {
        label: label.into(),
        icon,
        checked: false,
        enabled: true,
        heading: 0,
        detail: String::new(),
        run: Rc::new(f),
    })
}
pub fn checked(entry: Entry, on: bool) -> Entry {
    match entry {
        Entry::Item(mut r) => {
            r.checked = on;
            Entry::Item(r)
        }
        e => e,
    }
}
pub fn enabled(entry: Entry, on: bool) -> Entry {
    match entry {
        Entry::Item(mut r) => {
            r.enabled = on;
            Entry::Item(r)
        }
        e => e,
    }
}
pub fn with_heading(entry: Entry, level: u8) -> Entry {
    match entry {
        Entry::Item(mut r) => {
            r.heading = level;
            Entry::Item(r)
        }
        e => e,
    }
}

fn icon_widget(icon: &Icon, checked: bool) -> gtk::Widget {
    let slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    slot.set_size_request(26, -1);
    slot.set_halign(gtk::Align::Start);
    let child: Option<gtk::Widget> = if checked {
        Some(glyph("✓", 13).upcast())
    } else {
        match icon {
            Icon::None => None,
            Icon::Named(name) => Some(super::icons::new(name, 16)),
            Icon::Glyph(s) => Some(glyph(s, 15).upcast()),
            Icon::Rule => {
                let line = gtk::DrawingArea::new();
                line.set_content_width(17);
                line.set_content_height(2);
                line.set_valign(gtk::Align::Center);
                line.set_draw_func(|_, cr, w, h| {
                    let (r, g, b) = super::style::rgb(super::style::palette().accent);
                    cr.set_source_rgb(r, g, b);
                    cr.rectangle(0., 0., w as f64, h as f64);
                    let _ = cr.fill();
                });
                Some(line.upcast())
            }
        }
    };
    if let Some(c) = child {
        c.set_halign(gtk::Align::Center);
        c.set_size_request(26, -1);
        slot.append(&c);
    }
    slot.upcast()
}
fn glyph(s: &str, size: i32) -> gtk::Label {
    let l = gtk::Label::new(None);
    l.set_markup(&format!(
        "<span size='{}'>{}</span>",
        size * 1024 * 3 / 4,
        glib::markup_escape_text(s)
    ));
    l.add_css_class("icon");
    l
}

fn row_button(row: &Row, width: i32) -> gtk::Button {
    let b = gtk::Button::new();
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.append(&icon_widget(&row.icon, row.checked));
    let label = gtk::Label::new(None);
    if row.heading > 0 {
        let size = 22 - row.heading as i32;
        label.set_markup(&format!(
            "<span size='{}' weight='600'>{}</span>",
            size * 1024 * 3 / 4,
            glib::markup_escape_text(&row.label)
        ));
    } else {
        label.set_text(&row.label);
    }
    label.add_css_class("menu-row");
    label.set_xalign(0.);
    label.set_hexpand(true);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    content.append(&label);
    if !row.detail.is_empty() {
        let d = gtk::Label::new(Some(&row.detail));
        d.add_css_class("detail");
        content.append(&d);
    }
    b.set_child(Some(&content));
    b.set_sensitive(row.enabled);
    b.set_size_request(width, if row.heading > 0 { 36 } else { 31 });
    b
}

thread_local! {
    static PENDING: std::cell::RefCell<Option<Run>> = const { std::cell::RefCell::new(None) };
}

/// Close the popover that contains `w`, then run `f` once the popover has
/// gone, so dialogs opened by `f` receive the pointer and keyboard.
pub fn then(w: &impl IsA<gtk::Widget>, f: Run) {
    match w.ancestor(gtk::Popover::static_type()) {
        Some(p) => {
            PENDING.with(|v| v.replace(Some(f)));
            p.downcast::<gtk::Popover>().unwrap().popdown();
        }
        None => f(),
    }
}

/// Close the popover that contains `w`.
pub fn close(w: &impl IsA<gtk::Widget>) {
    if let Some(p) = w.ancestor(gtk::Popover::static_type()) {
        p.downcast::<gtk::Popover>().unwrap().popdown();
    }
}

/// A popover in the menu palette, attached to `anchor` and removed when it
/// closes. Arrow keys move between items.
pub fn shell(anchor: &impl IsA<gtk::Widget>, child: &impl IsA<gtk::Widget>) -> gtk::Popover {
    let p = gtk::Popover::new();
    p.add_css_class("wordpad-menu");
    p.set_has_arrow(false);
    p.set_position(gtk::PositionType::Bottom);
    p.set_child(Some(child));
    p.set_parent(anchor);
    p.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
        // Give the window system time to release the menu's pointer grab, so a
        // dialog opened by the command gets every click.
        if PENDING.with(|v| v.borrow().is_some()) {
            glib::timeout_add_local_once(std::time::Duration::from_millis(150), || {
                if let Some(f) = PENDING.with(|v| v.take()) {
                    f();
                }
            });
        }
    });
    let keys = gtk::EventControllerKey::new();
    let pw = p.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        let dir = match key {
            gdk::Key::Up => gtk::DirectionType::Up,
            gdk::Key::Down => gtk::DirectionType::Down,
            gdk::Key::Left => gtk::DirectionType::Left,
            gdk::Key::Right => gtk::DirectionType::Right,
            _ => return glib::Propagation::Proceed,
        };
        if !pw.child_focus(dir) {
            // Wrap around at the ends of a list.
            let back = matches!(dir, gtk::DirectionType::Up | gtk::DirectionType::Left);
            pw.child_focus(if back {
                gtk::DirectionType::TabBackward
            } else {
                gtk::DirectionType::TabForward
            });
        }
        glib::Propagation::Stop
    });
    p.add_controller(keys);
    p
}

fn list(entries: Vec<Entry>) -> gtk::Box {
    let width = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Item(r) => Some(r.label.chars().count()),
            _ => None,
        })
        .max()
        .map_or(213, |n| {
            if n > 21 {
                304
            } else if n < 4 {
                70
            } else {
                213
            }
        });
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    for e in entries {
        match e {
            Entry::Item(row) => {
                let b = row_button(&row, width);
                let run = row.run.clone();
                b.connect_clicked(move |b| {
                    then(b, run.clone());
                                                        });
                root.append(&b);
            }
            Entry::Line => {
                let l = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                l.add_css_class("menu-line");
                root.append(&l);
            }
            Entry::Note(text) => {
                let l = gtk::Label::new(Some(&text));
                l.add_css_class("detail");
                l.set_xalign(0.);
                l.set_margin_start(36);
                l.set_size_request(-1, 31);
                root.append(&l);
            }
        }
    }
    root
}

/// Show a popup list under `anchor`, or at a point inside it.
pub fn popup(
    anchor: &impl IsA<gtk::Widget>,
    entries: Vec<Entry>,
    at: Option<(f64, f64)>,
    right: bool,
) -> gtk::Popover {
    let content = list(entries);
    let p = shell(anchor, &content);
    if let Some((x, y)) = at {
        p.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        p.set_halign(gtk::Align::Start);
    } else {
        p.set_halign(if right {
            gtk::Align::End
        } else {
            gtk::Align::Start
        });
    }
    p.popup();
    if let Some(first) = content.first_child() {
        first.grab_focus();
    }
    p
}

// ----- File and View --------------------------------------------------------

/// One row of a flyout. `split` adds an arrow that opens the right pane.
pub struct Flyout {
    pub root: gtk::Box,
    pub left: gtk::Box,
    pub right: gtk::Box,
}
impl Flyout {
    pub fn new(right_width: i32) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let left = gtk::Box::new(gtk::Orientation::Vertical, 0);
        left.set_size_request(200, -1);
        left.set_margin_end(3);
        let right = gtk::Box::new(gtk::Orientation::Vertical, 0);
        right.add_css_class("side");
        right.set_size_request(right_width, -1);
        root.append(&left);
        root.append(&right);
        Flyout { root, left, right }
    }
    pub fn line(target: &gtk::Box) {
        let l = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        l.add_css_class("menu-line");
        target.append(&l);
    }
    pub fn heading(target: &gtk::Box, text: &str) {
        let l = gtk::Label::new(Some(text));
        l.add_css_class("heading");
        l.set_xalign(0.);
        target.append(&l);
        Self::line(target);
    }
    /// A command row. With `split`, the row gets an arrow button and the
    /// arrow's handler is returned through `expand`.
    pub fn row(target: &gtk::Box, mut row: Row, height: i32, split: Option<Run>) -> gtk::Button {
        // In flyouts a checked command keeps its icon and shows the check on the right.
        if row.checked && !matches!(row.icon, Icon::None) {
            row.checked = false;
            row.detail = "✓".into();
        }
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let b = row_button(&row, if split.is_some() { 163 } else { 194 });
        b.set_size_request(-1, height);
        let run = row.run.clone();
        b.connect_clicked(move |b| {
            then(b, run.clone());
                                });
        line.append(&b);
        if let Some(open) = split {
            let arrow = gtk::Button::new();
            arrow.add_css_class("split");
            arrow.set_child(Some(&glyph("›", 15)));
            arrow.set_size_request(31, height);
            arrow.connect_clicked(move |_| open());
            line.append(&arrow);
        }
        target.append(&line);
        b
    }
    /// A recent document: file name with the folder underneath.
    pub fn recent(target: &gtk::Box, index: usize, name: &str, folder: &str, run: Run) {
        let b = gtk::Button::new();
        let v = gtk::Box::new(gtk::Orientation::Vertical, 0);
        v.set_margin_start(6);
        let _ = index;
        let t = gtk::Label::new(Some(name));
        t.add_css_class("recent-title");
        t.set_xalign(0.);
        t.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let f = gtk::Label::new(Some(folder));
        f.add_css_class("detail");
        f.set_xalign(0.);
        f.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        v.append(&t);
        v.append(&f);
        b.set_child(Some(&v));
        b.set_size_request(228, 42);
        b.connect_clicked(move |b| {
            then(b, run.clone());
                                });
        target.append(&b);
    }
    pub fn clear(target: &gtk::Box) {
        while let Some(c) = target.first_child() {
            target.remove(&c);
        }
    }
}

/// A plain row value for flyouts.
pub fn row(label: &str, icon: Icon, detail: &str, checked: bool, run: Run) -> Row {
    Row {
        label: label.into(),
        icon,
        checked,
        enabled: true,
        heading: 0,
        detail: detail.into(),
        run,
    }
}

// ----- color palettes -------------------------------------------------------

pub const THEME: [u32; 60] = [
    0xffffff, 0x000000, 0xeeece1, 0x1f497d, 0x4f81bd, 0xc0504d, 0x9bbb59, 0x8064a2, 0x4bacc6,
    0xf79646, 0xf2f2f2, 0x808080, 0xddd9c3, 0xc6d9f1, 0xdbe5f1, 0xf2dcdb, 0xebf1de, 0xe4dfec,
    0xdbeef3, 0xfde9d9, 0xd9d9d9, 0x595959, 0xc4bd97, 0x8db3e2, 0xb8cce4, 0xe6b8b7, 0xd7e4bd,
    0xccc1da, 0xb7dee8, 0xfbd5b5, 0xbfbfbf, 0x404040, 0x948a54, 0x548dd4, 0x95b3d7, 0xd99694,
    0xc3d69b, 0xb2a2c7, 0x92cddc, 0xfac090, 0xa6a6a6, 0x262626, 0x494429, 0x17365d, 0x366092,
    0x953735, 0x76923c, 0x5f497a, 0x31859b, 0xe36c0a, 0x808080, 0x0d0d0d, 0x1d1b10, 0x0f243e,
    0x244062, 0x632523, 0x4f6128, 0x403152, 0x205867, 0x974806,
];
pub const STANDARD: [u32; 10] = [
    0xc00000, 0xff0000, 0xffc000, 0xffff00, 0x92d050, 0x00b050, 0x00b0f0, 0x0070c0, 0x002060,
    0x7030a0,
];
pub const MARKERS: [u32; 15] = [
    0x000000, 0x00ff00, 0x00ffff, 0xff00ff, 0x0000ff, 0xff0000, 0x000080, 0x008080, 0x008000,
    0x800080, 0x800000, 0x808000, 0x808080, 0xc0c0c0, 0xffff00,
];

fn swatch(color: u32, size: i32, chosen: bool, pick: Rc<dyn Fn(Option<u32>)>) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("swatch");
    if chosen {
        b.add_css_class("chosen");
    }
    let fill = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    fill.add_css_class(&super::style::fill_class(color));
    fill.set_size_request(size - 6, size - 6);
    if chosen {
        let light = (color >> 16) * 299 + (color >> 8 & 255) * 587 + (color & 255) * 114 > 144000;
        let check = gtk::Label::new(None);
        check.set_markup(&format!(
            "<span foreground='{}' size='8000'>✓</span>",
            if light { "#101010" } else { "#ffffff" }
        ));
        check.set_hexpand(true);
        fill.append(&check);
    }
    b.set_child(Some(&fill));
    b.set_tooltip_text(Some(&format!("#{color:06X}")));
    b.connect_clicked(move |b| {
        close(b);
        pick(Some(color));
    });
    b
}

/// The text color or highlight palette. `pick(None)` resets the color;
/// `custom` opens a color chooser.
pub fn palette(
    anchor: &impl IsA<gtk::Widget>,
    highlight: bool,
    current: Option<u32>,
    pick: Rc<dyn Fn(Option<u32>)>,
    custom: Run,
) -> gtk::Popover {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 2);
    root.set_size_request(if highlight { 198 } else { 258 }, -1);
    let reset = {
        let pick = pick.clone();
        row(
            if highlight { "No color" } else { "Automatic" },
            Icon::Glyph(if highlight { "✕" } else { "A" }),
            "",
            current.is_none(),
            Rc::new(move || pick(None)),
        )
    };
    let grid = |colors: &[u32], n: usize, size: i32, split_first: bool| {
        let g = gtk::Grid::new();
        g.set_margin_start(9);
        g.set_margin_bottom(4);
        for (i, &c) in colors.iter().enumerate() {
            let b = swatch(c, size, current == Some(c), pick.clone());
            if split_first && i < n {
                b.set_margin_bottom(5);
            }
            g.attach(&b, (i % n) as i32, (i / n) as i32, 1, 1);
        }
        g
    };
    if highlight {
        Flyout::heading(&root, "Text highlight color");
        root.append(&grid(&MARKERS, 5, 36, false));
        Flyout::row(&root, reset, 32, None);
    } else {
        Flyout::row(&root, reset, 33, None);
        Flyout::heading(&root, "Theme colors");
        root.append(&grid(&THEME, 10, 24, true));
        Flyout::heading(&root, "Standard colors");
        root.append(&grid(&STANDARD, 10, 24, false));
    }
    Flyout::line(&root);
    Flyout::row(
        &root,
        row(
            "More colors…",
            Icon::Named("color-select-symbolic"),
            "",
            false,
            custom,
        ),
        32,
        None,
    );
    let p = shell(anchor, &root);
    p.set_halign(gtk::Align::Start);
    p.popup();
    p
}
