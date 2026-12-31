//! Small dialogs and popovers: messages, links, paragraph settings, the
//! table picker, color palettes and date formats.
use gtk::{gdk, glib, prelude::*};
use crate::crypt::{chosen, Password};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// Give a dialog window the palette of the main window.
pub fn themed(w: &gtk::Window) {
    w.add_css_class("wordpad");
    w.add_css_class("wordpad-dialog");
    if super::style::palette().panel == super::style::DARK.panel {
        w.add_css_class("wordpad-dark");
    }
}

/// Show a message with buttons; `done` receives the index of the chosen
/// button, or None when the dialog is dismissed.
pub fn ask(
    parent: &gtk::Window,
    text: &str,
    detail: Option<&str>,
    buttons: &[&str],
    default: usize,
    done: impl Fn(Option<usize>) + 'static,
) -> gtk::MessageDialog {
    let d = gtk::MessageDialog::builder()
        .transient_for(parent)
        .modal(true)
        .message_type(gtk::MessageType::Question)
        .text(text)
        .build();
    if let Some(detail) = detail {
        d.set_secondary_text(Some(detail));
    }
    themed(d.upcast_ref());
    for (i, b) in buttons.iter().enumerate() {
        d.add_button(b, gtk::ResponseType::Other(i as u16));
    }
    d.set_default_response(gtk::ResponseType::Other(default as u16));
    // Answer once. Closing a GtkDialog emits a second "response"
    // (DELETE_EVENT) before the first returns; reporting that one would
    // cancel the choice the user just made.
    let answered = Cell::new(false);
    d.connect_response(move |d, r| {
        if answered.replace(true) {
            return;
        }
        d.destroy();
        done(match r {
            gtk::ResponseType::Other(i) => Some(i as usize),
            _ => None,
        });
    });
    d.present();
    d
}

pub fn message(parent: &gtk::Window, text: &str, detail: Option<&str>) {
    let d = gtk::MessageDialog::builder()
        .transient_for(parent)
        .modal(true)
        .message_type(gtk::MessageType::Warning)
        .buttons(gtk::ButtonsType::Ok)
        .text(text)
        .build();
    if let Some(detail) = detail {
        d.set_secondary_text(Some(detail));
    }
    themed(d.upcast_ref());
    d.connect_response(|d, _| d.destroy());
    d.present();
}

fn dialog(parent: &gtk::Window, title: &str) -> (gtk::Window, gtk::Box, gtk::Box) {
    let w = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(title)
        .resizable(false)
        .build();
    themed(&w);
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 12);
    outer.set_margin_top(16);
    outer.set_margin_bottom(16);
    outer.set_margin_start(16);
    outer.set_margin_end(16);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    outer.append(&body);
    outer.append(&buttons);
    w.set_child(Some(&outer));
    let keys = gtk::EventControllerKey::new();
    let ww = w.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            ww.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(keys);
    (w, body, buttons)
}

/// Ask for a link's display text and web address. `done(label, Some(url))`
/// inserts or updates; `done(label, None)` removes the link.
pub fn link(
    parent: &gtk::Window,
    label: &str,
    url: &str,
    existing: bool,
    done: impl Fn(String, Option<String>) + 'static,
) {
    let (w, body, buttons) = dialog(parent, if existing { "Edit link" } else { "Insert link" });
    let grid = gtk::Grid::new();
    grid.set_row_spacing(8);
    grid.set_column_spacing(12);
    let text = gtk::Entry::new();
    text.set_text(label);
    text.set_width_chars(36);
    let address = gtk::Entry::new();
    address.set_text(if url.is_empty() { "https://" } else { url });
    address.set_activates_default(true);
    grid.attach(&gtk::Label::new(Some("Display text")), 0, 0, 1, 1);
    grid.attach(&text, 1, 0, 1, 1);
    grid.attach(&gtk::Label::new(Some("Web address")), 0, 1, 1, 1);
    grid.attach(&address, 1, 1, 1, 1);
    body.append(&grid);
    let note = gtk::Label::new(None);
    note.add_css_class("dim-label");
    note.set_xalign(0.);
    body.append(&note);
    let done = Rc::new(done);
    if existing {
        let remove = gtk::Button::with_label("Remove link");
        let (w2, t2, d2) = (w.clone(), text.clone(), done.clone());
        remove.connect_clicked(move |_| {
            d2(t2.text().to_string(), None);
            w2.close();
        });
        buttons.append(&remove);
    }
    let cancel = gtk::Button::with_label("Cancel");
    let w2 = w.clone();
    cancel.connect_clicked(move |_| w2.close());
    let ok = gtk::Button::with_label(if existing { "Update" } else { "Insert" });
    ok.add_css_class("suggested-action");
    {
        let (w, text, address, note, done) = (
            w.clone(),
            text.clone(),
            address.clone(),
            note.clone(),
            done.clone(),
        );
        ok.connect_clicked(move |_| {
            let url = address.text().trim().to_string();
            if !crate::links::valid(&url) {
                note.set_text("Enter a web address that starts with http:// or https://.");
                return;
            }
            let label = text.text().to_string();
            let label = if label.trim().is_empty() {
                url.clone()
            } else {
                label
            };
            done(label, Some(url));
            w.close();
        });
    }
    buttons.append(&cancel);
    buttons.append(&ok);
    w.set_default_widget(Some(&ok));
    w.present();
    if label.is_empty() {
        text.grab_focus();
    } else {
        address.grab_focus();
    }
}

/// Asks for a password: a new one, typed twice, with `new`, or the one of
/// the encrypted document `about`. `done` gets None when it is canceled.
pub fn password(
    parent: &gtk::Window,
    new: bool,
    about: &str,
    done: impl FnOnce(Option<Password>) + 'static,
) -> gtk::Window {
    let (w, body, buttons) = dialog(parent, if new { "Encryption" } else { "Password" });
    let label = |t: &str| {
        let l = gtk::Label::new(Some(t));
        l.set_xalign(0.);
        l.set_wrap(true);
        l.set_max_width_chars(44);
        l
    };
    let field = || {
        let e = gtk::PasswordEntry::new();
        e.set_show_peek_icon(true);
        e.set_activates_default(true);
        e.set_width_request(360);
        e
    };
    let (first, again) = (field(), field());
    if new {
        body.append(&label("Password"));
        body.append(&first);
        body.append(&label("Confirm password"));
        body.append(&again);
        body.append(&label(about));
    } else {
        body.append(&label(about));
        body.append(&first);
    }
    let problem = label("");
    problem.add_css_class("problem");
    problem.set_visible(false);
    body.append(&problem);
    let cancel = gtk::Button::with_label("Cancel");
    let w2 = w.clone();
    cancel.connect_clicked(move |_| w2.close());
    let ok = gtk::Button::with_label(if new { "Encrypt" } else { "Open" });
    ok.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&ok);
    w.set_default_widget(Some(&ok));
    // Answer once: with the password, or None however the window closes.
    let done = Rc::new(RefCell::new(Some(done)));
    {
        let (w, first, again, done) = (w.clone(), first.clone(), again.clone(), done.clone());
        ok.connect_clicked(move |_| {
            let text = first.text();
            match chosen(&text, if new { again.text() } else { text.clone() }.as_str()) {
                Ok(p) => {
                    let done = done.take();
                    w.close();
                    if let Some(done) = done {
                        done(Some(p));
                    }
                }
                Err(err) => {
                    problem.set_text(&err);
                    problem.set_visible(true);
                    first.grab_focus();
                }
            }
        });
    }
    w.connect_close_request(move |_| {
        if let Some(done) = done.take() {
            done(None);
        }
        glib::Propagation::Proceed
    });
    w.present();
    first.grab_focus();
    w
}

/// File → Sync: connects computers and phones. `closed` runs when it closes.
pub fn sync(parent: &gtk::Window, closed: impl Fn() + 'static) {
    use crate::sync::{self, Shown};
    let (w, body, buttons) = dialog(parent, "Sync");
    sync::watch(true);
    let label = |t: &str, width: i32| {
        let l = gtk::Label::new(Some(t));
        l.set_xalign(0.);
        l.set_wrap(true);
        l.set_max_width_chars(width);
        l
    };
    let columns = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    let left = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let right = gtk::Box::new(gtk::Orientation::Vertical, 8);
    left.set_hexpand(true);
    columns.append(&left);
    columns.append(&right);
    body.append(&columns);

    left.append(&label("Folder", 50));
    let folder = gtk::Entry::new();
    folder.set_text(&sync::usual_folder().to_string_lossy());
    folder.set_width_chars(40);
    left.append(&folder);
    let code = label("", 46);
    code.set_selectable(true);
    code.set_justify(gtk::Justification::Center);
    // Its rows stay as they are.
    code.set_wrap(false);
    code.set_height_request(146);
    let make = gtk::Button::with_label("Create code");
    let emoji = gtk::Button::with_label("Copy emojis");
    let copy = gtk::Button::with_label("Copy full code");
    let cancel = gtk::Button::with_label("Cancel code");
    let actions = gtk::Box::new(gtk::Orientation::Vertical, 6);
    for button in [&make, &copy, &emoji, &cancel] { actions.append(button); }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    row.append(&code);
    row.append(&actions);
    left.append(&row);
    left.append(&label("Creating a code allows local network access.",50));
    left.append(&label(sync::STUN, 50));
    let stun = gtk::Entry::new();
    stun.set_placeholder_text(Some(sync::STUN_LIKE));
    stun.set_text(&sync::shown().stun);
    let left_it = gtk::EventControllerFocus::new();
    let e = stun.downgrade();
    left_it.connect_leave(move |_| if let Some(e) = e.upgrade() { sync::stun(&e.text()) });
    stun.add_controller(left_it);
    left.append(&stun);
    let network = gtk::Button::with_label(sync::KEEP_OUT);
    left.append(&network);
    left.append(&label(sync::OTHER, 50));
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let typed = gtk::Entry::new();
    typed.set_hexpand(true);
    let connect = gtk::Button::with_label("Connect");
    connect.add_css_class("suggested-action");
    row.append(&typed);
    row.append(&connect);
    left.append(&row);

    let square = gtk::DrawingArea::new();
    square.set_content_width(208);
    square.set_content_height(208);
    let dots: Rc<RefCell<Option<(Vec<bool>, i32)>>> = Rc::default();
    let d = dots.clone();
    square.set_draw_func(move |_, cr, width, height| {
        let Some((dots, n)) = &*d.borrow() else { return };
        // Always dark on white, which phones need, with an empty border of
        // four dots, as the standard asks.
        cr.set_source_rgb(1., 1., 1.);
        let _ = cr.paint();
        cr.set_source_rgb(0., 0., 0.);
        let dot = (width.min(height) / (n + 8)) as f64;
        let edge = (width.min(height) as f64 - dot * *n as f64) / 2.;
        for (i, _) in dots.iter().enumerate().filter(|d| *d.1) {
            let (x, y) = (i as i32 % n, i as i32 / n);
            cr.rectangle(edge.floor() + x as f64 * dot, edge.floor() + y as f64 * dot, dot, dot);
        }
        let _ = cr.fill();
    });
    right.append(&square);
    let below = label(sync::PHONE, 24);
    right.append(&below);

    let line = label("", 72);
    line.set_height_request(40);
    line.set_yalign(0.);
    body.append(&line);
    let allow = gtk::Button::with_label("Allow");
    let close = gtk::Button::with_label("Close");
    buttons.append(&allow);
    buttons.append(&close);

    // Who `Allow` is for: the one whose name and ID can be read above it.
    let caller = Rc::new(RefCell::new(None));
    let update = {
        let caller = caller.clone();
        let (folder, code, cancel, copy, typed, connect, line, allow, network, stun) = (folder.clone(), code.clone(), cancel.clone(), copy.clone(), typed.clone(), connect.clone(), line.clone(), allow.clone(), network.clone(), stun.clone());
        let (make,emoji) = (make.clone(),emoji.clone());
        let had = RefCell::new(sync::shown().stun);
        let drawn = RefCell::new(String::new());
        Rc::new(move |s: &Shown| {
            network.set_visible(s.network);
            // One that is being typed, or can't be used, stays to be put right.
            let was = std::mem::replace(&mut *had.borrow_mut(), s.stun.clone());
            if was != s.stun && stun.text() != s.stun {
                stun.set_text(&s.stun);
            }
            let (text, words) = s.square();
            if *drawn.borrow() != text {
                dots.replace(sync::picture(&text));
                drawn.replace(text);
                below.set_text(words);
                square.queue_draw();
            }
            if let Some(at) = s.folder.as_ref().map(|f| f.to_string_lossy()).filter(|f| folder.text() != **f) {
                folder.set_text(&at);
            }
            folder.set_sensitive(s.folder.is_none());
            let tiles = s.tiles();
            let tiles = if tiles.is_empty() { "▫".repeat(13) } else {tiles};
            let host = s.tile_host().unwrap_or_default();
            let row = |start,count| tiles.chars().skip(start).take(count).collect::<String>();
            let internet = tiles.chars().count()==18;
            let rows = if internet { format!("{}\n{}\n{}",row(0,6),row(6,6),row(12,6)) }
                else { format!("{}\n{}\n{}",row(0,4),row(4,5),row(9,4)) };
            if code.text() != format!("{rows}\n{host}") {
                code.set_markup(&format!("<span size='xx-large'>{rows}</span>\n{host}"));
            }
            emoji.set_label(if internet {"Copy 18 emojis"} else if host.is_empty() {"Copy emojis"} else {"Copy emojis + IP"});
            make.set_label(if s.code.is_some() {"Refresh code"} else {"Create code"});
            cancel.set_visible(s.code.is_some());
            copy.set_visible(s.code.as_ref().is_some_and(|v| !v.0.is_empty()));
            emoji.set_visible(s.tile_host().is_some());
            typed.set_sensitive(!s.joining);
            connect.set_label(if s.joining { "Stop" } else { "Connect" });
            line.set_text(&s.line());
            allow.set_visible(s.caller.is_some());
            caller.replace(s.caller.clone());
        })
    };
    update(&sync::shown());
    let place = move || std::path::PathBuf::from(folder.text().trim());
    let act = |b: &gtk::Button, f: Box<dyn Fn(Shown)>| {
        let update = update.clone();
        b.connect_clicked(move |_| {
            f(sync::shown());
            update(&sync::shown());
        });
    };
    let p = place.clone();
    let server = stun.clone();
    act(&make, Box::new(move |_| sync::invite(server.text().into(), p())));
    let c = emoji.clipboard();
    act(&emoji, Box::new(move |s| c.set_text(&s.tile_copy())));
    let b = make.clone();
    stun.connect_activate(move |_| b.emit_clicked());
    act(&cancel, Box::new(|_| sync::cancel_invite()));
    act(&network, Box::new(|_| sync::keep_out()));
    let c = copy.clipboard();
    act(&copy, Box::new(move |s| if let Some((code, _)) = s.code { c.set_text(&code) }));
    let (p, t) = (place.clone(), typed.clone());
    act(&connect, Box::new(move |s| if s.joining { sync::stop_joining() } else { sync::join(t.text().into(), p()) }));
    act(&allow, Box::new(move |_| if let Some((id, name)) = caller.take() { sync::allow(id, name, place()) }));
    let b = connect.clone();
    typed.connect_activate(move |_| b.emit_clicked());
    let ww = w.clone();
    close.connect_clicked(move |_| ww.close());
    let weak = w.downgrade();
    let asking = Rc::new(Cell::new(false));
    glib::timeout_add_local(std::time::Duration::from_millis(400), move || {
        let Some(w) = weak.upgrade().filter(|w| w.is_visible()) else { return glib::ControlFlow::Break };
        let s = sync::shown();
        update(&s);
        if let (Some(question), false) = (&s.question, asking.replace(true)) {
            let asking = asking.clone();
            ask(w.upcast_ref(), question, None, &["Use this folder", "Cancel"], 1, move |r| {
                asking.set(false);
                sync::answer(r == Some(0));
            });
        } else if s.question.is_none() {
            asking.set(false);
        }
        glib::ControlFlow::Continue
    });
    w.connect_close_request(move |_| {
        sync::watch(false);
        closed();
        glib::Propagation::Proceed
    });
    w.present();
    make.grab_focus();
}

/// Indents and spacing in points; tab stops as a comma-separated list.
pub fn paragraph(
    parent: &gtk::Window,
    values: [i32; 5],
    tabs: Vec<i32>,
    done: impl Fn([i32; 5], Vec<i32>) + 'static,
) {
    let (w, body, buttons) = dialog(parent, "Paragraph and tabs");
    let grid = gtk::Grid::new();
    grid.set_row_spacing(8);
    grid.set_column_spacing(12);
    let names = [
        "Left indent",
        "Right indent",
        "First line",
        "Space before",
        "Space after",
    ];
    let mut spins = vec![];
    for (i, name) in names.iter().enumerate() {
        let min = if i < 3 { -720. } else { 0. };
        let s = gtk::SpinButton::with_range(min, 1584., 0.5);
        s.set_digits(1);
        s.set_value(values[i] as f64 / 20.);
        let l = gtk::Label::new(Some(name));
        l.set_xalign(0.);
        grid.attach(&l, 0, i as i32, 1, 1);
        grid.attach(&s, 1, i as i32, 1, 1);
        grid.attach(&gtk::Label::new(Some("pt")), 2, i as i32, 1, 1);
        spins.push(s);
    }
    let tab_entry = gtk::Entry::new();
    tab_entry.set_placeholder_text(Some("e.g. 36, 72, 144"));
    tab_entry.set_text(
        &tabs
            .iter()
            .map(|t| format!("{}", *t as f64 / 20.))
            .collect::<Vec<_>>()
            .join(", "),
    );
    let l = gtk::Label::new(Some("Tab stops"));
    l.set_xalign(0.);
    grid.attach(&l, 0, 5, 1, 1);
    grid.attach(&tab_entry, 1, 5, 1, 1);
    grid.attach(&gtk::Label::new(Some("pt")), 2, 5, 1, 1);
    body.append(&grid);
    let note = gtk::Label::new(None);
    note.set_xalign(0.);
    body.append(&note);
    let cancel = gtk::Button::with_label("Cancel");
    let w2 = w.clone();
    cancel.connect_clicked(move |_| w2.close());
    let ok = gtk::Button::with_label("Apply");
    ok.add_css_class("suggested-action");
    {
        let w = w.clone();
        ok.connect_clicked(move |_| {
            let mut v = [0; 5];
            for (i, s) in spins.iter().enumerate() {
                v[i] = (s.value() * 20.).round() as i32;
            }
            let mut stops = vec![];
            for part in tab_entry
                .text()
                .split([',', ';', ' '])
                .filter(|s| !s.is_empty())
            {
                match part.parse::<f64>() {
                    Ok(pt) if (0.0..=1584.).contains(&pt) => stops.push((pt * 20.).round() as i32),
                    _ => {
                        note.set_text("Tab stops must be numbers between 0 and 1584 points.");
                        return;
                    }
                }
            }
            stops.sort_unstable();
            stops.dedup();
            stops.truncate(32);
            done(v, stops);
            w.close();
        });
    }
    buttons.append(&cancel);
    buttons.append(&ok);
    w.set_default_widget(Some(&ok));
    w.present();
}

/// A grid to pick a table size, with exact column and row counts below.
pub fn table_picker(done: impl Fn(usize, usize) + 'static) -> gtk::Box {
    const COLS: usize = 10;
    const ROWS: usize = 8;
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.set_margin_top(6);
    root.set_margin_bottom(6);
    root.set_margin_start(6);
    root.set_margin_end(6);
    let label = gtk::Label::new(Some("Insert table"));
    root.append(&label);
    let grid = gtk::Grid::new();
    grid.add_css_class("wordpad-table-picker");
    let done = Rc::new(done);
    let cells: Rc<Vec<gtk::Button>> = Rc::new(
        (0..COLS * ROWS)
            .map(|i| {
                let b = gtk::Button::new();
                b.add_css_class("picker-cell");
                b.set_focus_on_click(false);
                grid.attach(&b, (i % COLS) as i32, (i / COLS) as i32, 1, 1);
                b
            })
            .collect(),
    );
    let mark = {
        let cells = cells.clone();
        let label = label.clone();
        Rc::new(move |c: usize, r: usize| {
            for (i, b) in cells.iter().enumerate() {
                if i % COLS <= c && i / COLS <= r {
                    b.add_css_class("chosen");
                } else {
                    b.remove_css_class("chosen");
                }
            }
            label.set_text(&format!("{} × {} table", c + 1, r + 1));
        })
    };
    for (i, b) in cells.iter().enumerate() {
        let (c, r) = (i % COLS, i / COLS);
        let motion = gtk::EventControllerMotion::new();
        let m = mark.clone();
        motion.connect_enter(move |_, _, _| m(c, r));
        b.add_controller(motion);
        let focus = gtk::EventControllerFocus::new();
        let m = mark.clone();
        focus.connect_enter(move |_| m(c, r));
        b.add_controller(focus);
        let d = done.clone();
        b.connect_clicked(move |b| {
            if let Some(p) = b.ancestor(gtk::Popover::static_type()) {
                p.downcast::<gtk::Popover>().unwrap().popdown();
            }
            d(c + 1, r + 1);
        });
    }
    root.append(&grid);
    let exact = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let cols = gtk::SpinButton::with_range(1., 63., 1.);
    cols.set_value(3.);
    let rows = gtk::SpinButton::with_range(1., 500., 1.);
    rows.set_value(3.);
    let create = gtk::Button::with_label("Create");
    create.add_css_class("wordpad-primary");
    exact.append(&gtk::Label::new(Some("Columns")));
    exact.append(&cols);
    exact.append(&gtk::Label::new(Some("Rows")));
    exact.append(&rows);
    exact.append(&create);
    let d = done.clone();
    create.connect_clicked(move |b| {
        if let Some(p) = b.ancestor(gtk::Popover::static_type()) {
            p.downcast::<gtk::Popover>().unwrap().popdown();
        }
        d(cols.value() as usize, rows.value() as usize);
    });
    root.append(&exact);
    root
}

/// A small sketch canvas. Choose a pen, draw with the mouse, then insert the
/// drawing as a PNG picture.
/// A pen stroke in the Draw dialog: colour, width and points.
pub type Stroke = (u32, f64, Vec<(f64, f64)>);

fn paint_strokes(cr: &gtk::cairo::Context, strokes: &[Stroke]) {
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    for (color, width, points) in strokes {
        cr.set_source_rgb(
            (color >> 16 & 255) as f64 / 255.,
            (color >> 8 & 255) as f64 / 255.,
            (color & 255) as f64 / 255.,
        );
        cr.set_line_width(*width);
        for (i, (x, y)) in points.iter().enumerate() {
            if i == 0 {
                cr.move_to(*x, *y);
                cr.line_to(*x + 0.01, *y);
            } else {
                cr.line_to(*x, *y);
            }
        }
        let _ = cr.stroke();
    }
}

/// The drawing as a PNG, at twice the size of the canvas.
pub fn sketch_png(strokes: &[Stroke], width: i32, height: i32) -> Option<Vec<u8>> {
    let (w, h) = (width.max(1), height.max(1));
    let surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::Rgb24, w * 2, h * 2).ok()?;
    if let Ok(cr) = gtk::cairo::Context::new(&surface) {
        cr.set_source_rgb(1., 1., 1.);
        let _ = cr.paint();
        cr.scale(2., 2.);
        paint_strokes(&cr, strokes);
    }
    let mut png = Vec::new();
    surface.write_to_png(&mut png).ok()?;
    Some(png)
}

pub fn draw(parent: &gtk::Window, done: impl Fn(Vec<u8>) + 'static) {
    use std::cell::RefCell;
    let (w, body, buttons) = dialog(parent, "Draw");
    w.set_resizable(true);
    let strokes: Rc<RefCell<Vec<Stroke>>> = Rc::default();
    let pen = Rc::new(Cell::new((0x000000u32, 3.0f64)));
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let mut first: Option<gtk::ToggleButton> = None;
    // The Windows pens: four inks and an eraser, then Undo and Clear.
    for (color, width, name) in [
        (0x000000u32, 3.0, "Black"),
        (0x1254b8, 3.0, "Blue"),
        (0xc00000, 3.0, "Red"),
        (0x22b14c, 3.0, "Green"),
        (0xffffff, 18.0, "Eraser"),
    ] {
        let b = gtk::ToggleButton::with_label(name);
        if let Some(f) = &first {
            b.set_group(Some(f));
        } else {
            b.set_active(true);
            first = Some(b.clone());
        }
        let pen = pen.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                pen.set((color, width));
            }
        });
        tools.append(&b);
    }
    let undo = gtk::Button::with_label("Undo");
    tools.append(&undo);
    let clear = gtk::Button::with_label("Clear");
    tools.append(&clear);
    body.append(&tools);
    let area = gtk::DrawingArea::new();
    area.set_content_width(560);
    area.set_content_height(360);
    area.set_hexpand(true);
    area.set_vexpand(true);
    let frame = gtk::Frame::new(None);
    frame.set_child(Some(&area));
    body.append(&frame);
    let paint = paint_strokes;
    {
        let strokes = strokes.clone();
        area.set_draw_func(move |_, cr, _, _| {
            cr.set_source_rgb(1., 1., 1.);
            let _ = cr.paint();
            paint(cr, &strokes.borrow());
        });
    }
    let drag = gtk::GestureDrag::new();
    {
        let strokes = strokes.clone();
        let pen = pen.clone();
        let area = area.clone();
        drag.connect_drag_begin(move |_, x, y| {
            let (c, wd) = pen.get();
            strokes.borrow_mut().push((c, wd, vec![(x, y)]));
            area.queue_draw();
        });
    }
    {
        let strokes = strokes.clone();
        let area2 = area.clone();
        drag.connect_drag_update(move |g, dx, dy| {
            if let Some((x, y)) = g.start_point() {
                if let Some(s) = strokes.borrow_mut().last_mut() {
                    s.2.push((x + dx, y + dy));
                }
            }
            area2.queue_draw();
        });
    }
    area.add_controller(drag);
    {
        let strokes = strokes.clone();
        let area = area.clone();
        undo.connect_clicked(move |_| {
            strokes.borrow_mut().pop();
            area.queue_draw();
        });
    }
    {
        let strokes = strokes.clone();
        let area = area.clone();
        clear.connect_clicked(move |_| {
            strokes.borrow_mut().clear();
            area.queue_draw();
        });
    }
    let cancel = gtk::Button::with_label("Cancel");
    let w2 = w.clone();
    cancel.connect_clicked(move |_| w2.close());
    let insert = gtk::Button::with_label("Insert");
    insert.add_css_class("suggested-action");
    {
        let w = w.clone();
        let area = area.clone();
        insert.connect_clicked(move |_| {
            let strokes = strokes.borrow();
            if strokes.is_empty() {
                w.close();
                return;
            }
            if let Some(png) = sketch_png(&strokes, area.width(), area.height()) {
                done(png);
            }
            w.close();
        });
    }
    buttons.append(&cancel);
    buttons.append(&insert);
    w.present();
}
