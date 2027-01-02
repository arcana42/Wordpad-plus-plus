//! A PDF in the main window: its pages where the text of a document is, and its
//! pages by number in the side bar that a notebook has its own in. Its tools are
//! in the ribbon.
use super::{dialogs, menus, window::{open_link, show_chooser, Action, App}};
use crate::{crypt::{self, Password}, files::Result, pdf::view::{keyed, Cmd, Do, Entry, Tool, View, DRAFT, KEEPS_OLD, PAGE}};
use gtk::{cairo, gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{atomic::{AtomicBool, Ordering}, Arc},
};

/// The box that is typed in, and how to read it.
struct Typing(gtk::Widget, Box<dyn Fn() -> String>);
pub struct Pane {
    app: Weak<App>,
    window: gtk::ApplicationWindow,
    /// With what is typed in over the pages.
    pub root: gtk::Overlay,
    /// It has the same scroll bars as for a document.
    pub scroll: gtk::ScrolledWindow,
    area: super::widgets::Pages,
    down: gtk::Adjustment,
    across: gtk::Adjustment,
    /// The pages in the side bar.
    names: gtk::StringList,
    list: gtk::ListView,
    /// The colors that are open while the pages are used.
    flyout: RefCell<Option<gtk::Popover>>,
    pub view: RefCell<View>,
    typing: RefCell<Option<Typing>>,
    placing: Cell<bool>,
    printing: RefCell<(Option<gtk::PrintSettings>, Option<gtk::PageSetup>)>,
    pointer: Cell<(f64, f64)>,
}
thread_local! {
    static OPEN: RefCell<Vec<Weak<Pane>>> = const { RefCell::new(vec![]) };
}

/// Opens a PDF in place of the document of `app`, once its password is known.
pub fn open(app: &Rc<App>, path: PathBuf, password: Option<Password>) {
    // Many pages can be ready before they are looked at once.
    let waiting = Arc::new(AtomicBool::new(false));
    let notify = Arc::new(move || {
        if !waiting.swap(true, Ordering::AcqRel) {
            let waiting = waiting.clone();
            glib::idle_add_once(move || {
                waiting.store(false, Ordering::Release);
                let all: Vec<_> = OPEN.with(|o| o.borrow().iter().filter_map(Weak::upgrade).collect());
                all.iter().for_each(|w| w.refresh());
            });
        }
    });
    match View::open(&path, password.as_ref(), notify) {
        Ok(view) => app.show_pdf(&path, Pane::new(app, view)),
        Err(e) if e == crypt::LOCKED || e == crypt::WRONG => {
            let me = Rc::downgrade(app);
            app.unlock_password(&path.clone(), &e, move |p| {
                if let Some(app) = me.upgrade() {
                    open(&app, path, Some(p));
                }
            });
        }
        Err(e) => app.message(&e),
    }
}
impl Pane {
    fn new(app: &Rc<App>, view: View) -> Rc<Self> {
        let area = super::widgets::Pages::default();
        let scroll = gtk::ScrolledWindow::builder().child(&area).css_classes(["wordpad-scroll"]).build();
        let (down, across) = (scroll.vadjustment(), scroll.hadjustment());
        let root = gtk::Overlay::builder().child(&scroll).css_classes(["wordpad-pdf"]).build();
        let me = Rc::new(Self {
            app: Rc::downgrade(app), window: app.window.clone(), root, scroll, area, down, across, names: gtk::StringList::new(&[]), list: gtk::ListView::builder().build(), flyout: RefCell::default(), view: RefCell::new(view),
            typing: RefCell::default(), placing: Cell::new(false), printing: RefCell::default(), pointer: Cell::new((0., 0.)),
        });
        OPEN.with(|o| o.borrow_mut().push(Rc::downgrade(&me)));
        me.connect();
        me
    }
    /// Fills the side bar with the pages. There can be many, and just those
    /// that are seen have a widget.
    pub fn fill(self: &Rc<Self>, side: &gtk::Box) {
        let head = gtk::Label::builder().label("Pages").xalign(0.).build();
        head.add_css_class("wordpad-pdf-head");
        side.append(&head);
        let rows = gtk::SignalListItemFactory::new();
        rows.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            let label = gtk::Label::builder().xalign(0.).build();
            item.set_child(Some(&label));
        });
        rows.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
            if let Some(label) = item.child().and_downcast::<gtk::Label>() {
                label.set_text(&format!("Page {}", item.position() + 1));
                label.set_widget_name(&item.position().to_string());
            }
        });
        let chosen = gtk::SingleSelection::builder().model(&self.names).autoselect(false).build();
        let me = Rc::downgrade(self);
        chosen.connect_selected_notify(move |s| {
            let Some(w) = me.upgrade().filter(|w| !w.placing.get()) else { return };
            if s.selected() != gtk::INVALID_LIST_POSITION {
                w.go(s.selected() as usize);
            }
        });
        self.list.set_factory(Some(&rows));
        self.list.set_model(Some(&chosen));
        let all = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&self.list).build();
        side.append(&all);
    }
    /// The commands for a page of the side bar.
    pub fn page_menu(self: &Rc<Self>, side: &gtk::Widget, at: (f64, f64)) {
        let mut w = side.pick(at.0, at.1, gtk::PickFlags::DEFAULT);
        while let Some(row) = w.take_if(|w| w.css_name() != "row") {
            w = row.parent();
        }
        let Some(i) = w.and_then(|row| row.first_child()?.widget_name().parse::<usize>().ok()) else { return };
        self.go(i);
        let v = self.view.borrow();
        // One of the last can be seen without being the one in the middle.
        let rows = PAGE.iter().filter(|(cmd, _)| v.can_at(*cmd, i)).map(|(cmd, name)| {
            let (cmd, me) = (*cmd, Rc::downgrade(self));
            menus::item(name, menus::Icon::None, move || {
                if let Some(w) = me.upgrade() {
                    w.commit();
                    w.view.borrow_mut().command_at(cmd, i);
                    w.refresh();
                }
            })
        });
        menus::popup(side, rows.collect(), Some(at), false);
    }
    /// To a page.
    fn go(self: &Rc<Self>, i: usize) {
        self.commit();
        self.close_flyout();
        self.view.borrow_mut().go_page(i);
        self.refresh();
    }
    /// Closes the colors once the pages are used.
    pub fn keep_flyout(&self, p: gtk::Popover) {
        self.flyout.replace(Some(p));
    }
    /// Closes them for a press that isn't on them.
    pub fn leave_flyout(&self, pressed: Option<gdk::Surface>) {
        let inside = self.flyout.borrow().as_ref().and_then(|p| p.surface()) == pressed;
        if !inside {
            self.close_flyout();
        }
    }
    pub fn close_flyout(&self) {
        if let Some(p) = self.flyout.take().filter(|p| p.is_visible()) {
            p.popdown();
        }
    }
    /// To the page after or before this one.
    pub fn step(self: &Rc<Self>, on: bool) {
        self.commit();
        {
            let mut v = self.view.borrow_mut();
            let i = v.current();
            v.go_page(if on { i + 1 } else { i.saturating_sub(1) });
        }
        self.refresh();
    }
    /// Undoes in the box that is typed in, if there is one.
    pub fn typed(&self, what: &str) -> bool {
        let Some(Typing(w, _)) = &*self.typing.borrow() else { return false };
        let inner = w.downcast_ref::<gtk::Entry>().and_then(|e| e.delegate()).map(|d| d.upcast::<gtk::Widget>());
        WidgetExt::activate_action(inner.as_ref().unwrap_or(w), &format!("text.{what}"), None).is_ok()
    }
    /// The pages take the keys again.
    pub fn focus(&self) {
        self.area.grab_focus();
    }
    fn connect(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        self.area.set_draw_func(move |a, cr, w, h| {
            if let Some(me) = me.upgrade() {
                me.draw(cr, a.scale_factor() as f64, w, h);
            }
        });
        let me = Rc::downgrade(self);
        let was = Cell::new((0, 0));
        self.area.connect_resize(move |_, w, h| {
            // It is also called when the size is the same.
            if was.replace((w, h)) == (w, h) {
                return;
            }
            if let Some(w) = me.upgrade() {
                w.commit();
                w.refresh();
            }
        });
        for (a, down) in [(&self.down, true), (&self.across, false)] {
            let me = Rc::downgrade(self);
            a.connect_value_changed(move |a| {
                let Some(w) = me.upgrade().filter(|w| !w.placing.get()) else { return };
                w.commit();
                {
                    let mut v = w.view.borrow_mut();
                    let (x, y) = v.scrolled();
                    let to = a.value() as f32 * w.fine();
                    v.scroll_to(if down { (x, to) } else { (to, y) });
                }
                w.refresh();
            });
        }

        let drag = gtk::GestureDrag::new();
        let last = Cell::new((0i64, 0., 0.));
        let me = Rc::downgrade(self);
        drag.connect_drag_begin(move |_, x, y| {
            let Some(w) = me.upgrade() else { return };
            let now = glib::monotonic_time();
            let (then, lx, ly) = last.replace((now, x, y));
            let twice = now - then < 400_000 && (x - lx).abs() + (y - ly).abs() < 6.;
            w.area.grab_focus();
            w.close_flyout();
            w.commit();
            let s = w.fine();
            w.view.borrow_mut().press((x as f32 * s, y as f32 * s), twice);
            w.refresh();
        });
        let me = Rc::downgrade(self);
        drag.connect_drag_update(move |g, dx, dy| {
            let (Some(w), Some((x, y))) = (me.upgrade(), g.start_point()) else { return };
            let s = w.fine();
            if w.view.borrow_mut().moved(((x + dx) as f32 * s, (y + dy) as f32 * s)) {
                w.area.queue_draw();
            }
        });
        let me = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(w) = me.upgrade() {
                w.view.borrow_mut().release();
                w.refresh();
            }
        });
        // A finger that moves scrolls, and isn't for the pages any more.
        let me = Rc::downgrade(self);
        drag.connect_cancel(move |_, _| {
            if let Some(w) = me.upgrade() {
                w.view.borrow_mut().let_go();
                w.area.queue_draw();
            }
        });
        self.area.add_controller(drag);
        let motion = gtk::EventControllerMotion::new();
        let me = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(w) = me.upgrade() else { return };
            w.pointer.set((x, y));
            let s = w.fine();
            let mut v = w.view.borrow_mut();
            let (link, text) = v.over((x as f32 * s, y as f32 * s));
            w.area.set_cursor_from_name(Some(if link { "pointer" } else if v.tool == Tool::Draw { "crosshair" } else if text { "text" } else { "default" }));
        });
        self.area.add_controller(motion);
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let me = Rc::downgrade(self);
        wheel.connect_scroll(move |c, _, dy| {
            // Without Ctrl it scrolls, which the window does itself.
            let Some(w) = me.upgrade().filter(|_| c.current_event_state().contains(super::PRIMARY)) else { return glib::Propagation::Proceed };
            w.commit();
            let s = w.fine();
            let (x, y) = w.pointer.get();
            w.view.borrow_mut().zoom_by(1.1f32.powf(-dy as f32), Some((x as f32 * s, y as f32 * s)));
            w.refresh();
            glib::Propagation::Stop
        });
        self.area.add_controller(wheel);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, held| match me.upgrade() {
            Some(w) if w.key(key, held) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        self.root.add_controller(keys);
        let me = Rc::downgrade(self);
        glib::timeout_add_seconds_local(3, move || {
            let Some(w) = me.upgrade() else { return glib::ControlFlow::Break };
            let news = w.view.borrow_mut().keep(false);
            if news {
                w.refresh();
            }
            glib::ControlFlow::Continue
        });
    }
    /// Pixels of the screen for one of GTK's.
    fn fine(&self) -> f32 {
        self.area.scale_factor() as f32
    }
    fn draw(&self, cr: &cairo::Context, s: f64, w: i32, h: i32) {
        let map = self.view.borrow_mut().paint();
        let (mw, mh) = (map.width() as i32, map.height() as i32);
        let _ = (w, h);
        let Ok(surface) = cairo::ImageSurface::create_for_data(map.take(), cairo::Format::Rgb24, mw, mh, mw * 4) else { return };
        cr.scale(1. / s, 1. / s);
        let _ = cr.set_source_surface(surface, 0., 0.);
        let _ = cr.paint();
    }
    /// Shows everything as it is now.
    pub fn refresh(self: &Rc<Self>) {
        let s = self.fine();
        let (w, h) = (self.area.width() as f32 * s, self.area.height() as f32 * s);
        let back = if crate::prefs::get().dark { 0x141414 } else { 0x8d97a6 };
        let todo = {
            let mut v = self.view.borrow_mut();
            v.update();
            v.resize((w, h), s, back);
            let (all, at) = (v.extent(), v.scrolled());
            self.placing.set(true);
            for (a, at, room, all) in [(&self.down, at.1, h, all.1), (&self.across, at.0, w, all.0)] {
                // Touchpads move by less than a pixel, which adds up.
                let same = (a.value() as f32 * s - at).abs() < 1.;
                a.configure(if same { a.value() } else { (at / s) as f64 }, 0., (all / s) as f64, 40., (room / s * 0.9) as f64, (room / s) as f64);
            }
            self.placing.set(false);
            self.scroll.set_kinetic_scrolling(v.tool != Tool::Draw);
            self.show_page(v.count() as u32, v.current() as u32);
            std::mem::take(&mut v.todo)
        };
        self.area.queue_draw();
        if let Some(app) = self.app.upgrade() {
            app.update();
        }
        for t in todo {
            match t {
                Do::Say(text) => dialogs::message(self.window.upcast_ref(), &text, None),
                Do::Enter(entry) => self.enter(entry),
                Do::Link(url) => open_link(&self.area, url),
                Do::Ask(text, yes) => {
                    let me = Rc::downgrade(self);
                    dialogs::ask(self.window.upcast_ref(), "Fill in this form?", Some(&text), &[yes, "Cancel"], 1, move |r| {
                        if let (Some(w), Some(0)) = (me.upgrade(), r) {
                            w.view.borrow_mut().agreed();
                            w.refresh();
                        }
                    });
                }
                Do::Draft => self.ask_draft(DRAFT),
            }
        }
    }
    /// Asks for the password of unsaved changes until it is right.
    fn ask_draft(self: &Rc<Self>, why: &str) {
        let me = Rc::downgrade(self);
        let name = self.view.borrow().name();
        dialogs::password(&self.window.clone().upcast(), false, &format!("{name}\n{why}"), move |p| {
            let Some(w) = me.upgrade() else { return };
            let done = w.view.borrow_mut().open_draft(p.as_ref());
            match done {
                Ok(()) => w.refresh(),
                Err(e) => w.ask_draft(&e),
            }
        });
    }
    /// Shows in the side bar which page this is.
    fn show_page(&self, count: u32, at: u32) {
        let now = self.names.n_items();
        let Some(chosen) = self.list.model().and_downcast::<gtk::SingleSelection>() else { return };
        self.placing.set(true);
        if count < now {
            self.names.splice(count, now - count, &[]);
        } else if count > now {
            self.names.splice(now, 0, &vec![""; (count - now) as usize]);
        }
        if chosen.selected() != at {
            chosen.set_selected(at);
            let _ = WidgetExt::activate_action(&self.list, "list.scroll-to-item", Some(&at.to_variant()));
        }
        self.placing.set(false);
    }
    fn key(self: &Rc<Self>, key: gdk::Key, held: gdk::ModifierType) -> bool {
        let typing = self.typing.borrow().is_some();
        if key == gdk::Key::Escape {
            if typing {
                self.end(false);
            } else {
                self.view.borrow_mut().escape();
            }
            self.close_flyout();
            self.area.grab_focus();
            self.refresh();
            return true;
        }
        if held.contains(super::PRIMARY) {
            let name = match key {
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => "+".into(),
                gdk::Key::minus | gdk::Key::KP_Subtract => "-".into(),
                k => k.to_unicode().map(|c| c.to_uppercase().to_string()).unwrap_or_default(),
            };
            let shift = held.contains(gdk::ModifierType::SHIFT_MASK) && name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic();
            let name = if shift { format!("Shift+{name}") } else { name };
            let cmd = keyed(&name);
            // What is typed in has these itself.
            if typing && matches!(cmd, Some(Cmd::Copy | Cmd::SelectAll | Cmd::Undo | Cmd::Redo)) {
                return false;
            }
            return cmd.map(|c| self.run(c)).is_some();
        }
        if typing {
            return false;
        }
        let (step, page) = (48. * self.fine(), self.area.height() as f32 * self.fine() * 0.9);
        {
            let mut v = self.view.borrow_mut();
            match key {
                gdk::Key::Delete | gdk::Key::BackSpace => v.command(Cmd::Delete),
                gdk::Key::F3 => {
                    drop(v);
                    self.run(if held.contains(gdk::ModifierType::SHIFT_MASK) { Cmd::FindBack } else { Cmd::FindNext });
                    return true;
                }
                gdk::Key::Up => v.scroll_by((0., -step)),
                gdk::Key::Down => v.scroll_by((0., step)),
                gdk::Key::Left => v.scroll_by((-step, 0.)),
                gdk::Key::Right => v.scroll_by((step, 0.)),
                gdk::Key::Page_Up => v.scroll_by((0., -page)),
                gdk::Key::Page_Down | gdk::Key::space => v.scroll_by((0., page)),
                gdk::Key::Home => v.scroll_to((0., 0.)),
                gdk::Key::End => v.scroll_to((0., f32::MAX)),
                _ => return false,
            }
        }
        self.refresh();
        true
    }
    pub fn run(self: &Rc<Self>, cmd: Cmd) {
        self.commit();
        self.close_flyout();
        match cmd {
            Cmd::Save => self.save(None, None),
            Cmd::SaveAs => self.choose(|w, path| w.save(Some(path), None)),
            Cmd::Copy => {
                let text = self.view.borrow_mut().copied();
                if let Some(text) = text {
                    self.window.clipboard().set_text(&text);
                }
            }
            Cmd::Find | Cmd::FindNext | Cmd::FindBack => {
                if let Some(app) = self.app.upgrade() {
                    let text = app.sought(cmd == Cmd::Find);
                    if let Some(text) = text {
                        self.view.borrow_mut().find(&text, cmd == Cmd::FindBack);
                    }
                }
            }
            Cmd::Print => self.print(),
            _ => self.view.borrow_mut().command(cmd),
        }
        self.refresh();
    }
    fn told(&self, done: Result<()>) {
        if let Err(e) = done {
            dialogs::message(self.window.upcast_ref(), &e, None);
        }
    }

    fn print(self: &Rc<Self>) {
        let pages = match self.view.borrow().printable() {
            Ok(pages) => pages,
            Err(e) => return self.told(Err(e)),
        };
        let op = gtk::PrintOperation::new();
        op.set_job_name(&self.view.borrow().path.file_name().unwrap_or_default().to_string_lossy());
        op.set_n_pages(pages as i32);
        op.set_current_page(self.view.borrow().current() as i32);
        op.set_show_progress(true);
        op.set_unit(gtk::Unit::Points);
        op.set_embed_page_setup(true);
        {
            let s = self.printing.borrow();
            op.set_print_settings(s.0.as_ref());
            if let Some(setup) = &s.1 {
                op.set_default_page_setup(Some(setup));
            }
        }
        let failed = Rc::new(RefCell::new(None));
        let (me, why) = (Rc::downgrade(self), failed.clone());
        op.connect_draw_page(move |op, ctx, n| {
            let Some(w) = me.upgrade() else { return op.cancel() };
            let one = w.view.borrow_mut().printed(n as usize, (ctx.width() as f32, ctx.height() as f32), 300.);
            let done = one.and_then(|(map, [x, y, right, bottom])| {
                let (w, h) = (map.width() as i32, map.height() as i32);
                let picture = cairo::ImageSurface::create_for_data(map.take(), cairo::Format::Rgb24, w, h, w * 4).map_err(|e| e.to_string())?;
                let cr = ctx.cairo_context();
                cr.translate(x as f64, y as f64);
                cr.scale((right - x) as f64 / w as f64, (bottom - y) as f64 / h as f64);
                cr.set_source_surface(&picture, 0., 0.).map_err(|e| e.to_string())?;
                cr.paint().map_err(|e| e.to_string())
            });
            if let Err(e) = done {
                why.replace(Some(e));
                op.cancel();
            }
        });
        match op.run(gtk::PrintOperationAction::PrintDialog, Some(&self.window)) {
            Ok(gtk::PrintOperationResult::Apply) => drop(self.printing.replace((op.print_settings(), Some(op.default_page_setup())))),
            Ok(_) => {}
            Err(e) => drop(failed.replace(Some(e.to_string()))),
        }
        if let Some(e) = failed.take() {
            self.told(Err(format!("The PDF was not printed.\n\n{e}")));
        }
    }

    // ----- Files ------------------------------------------------------------------

    fn save(self: &Rc<Self>, to: Option<PathBuf>, then: Option<Action>) {
        let signed = self.view.borrow().signed(to.is_some());
        if !signed {
            return self.write(to, then);
        }
        let me = Rc::downgrade(self);
        let then = RefCell::new(then);
        let (ask, why) = self.view.borrow().sign_question(to.is_some());
        dialogs::ask(
            self.window.upcast_ref(),
            ask,
            Some(why),
            &["Save", "Cancel"],
            1,
            move |r| {
                if let (Some(w), Some(0)) = (me.upgrade(), r) {
                    w.write(to.clone(), then.take());
                }
            },
        );
    }
    fn write(self: &Rc<Self>, to: Option<PathBuf>, then: Option<Action>) {
        let done = self.view.borrow_mut().save(to.as_deref());
        if done.as_ref().is_err_and(|e| e == KEEPS_OLD) {
            // Nothing is written before the user knows that.
            let (me, then) = (Rc::downgrade(self), RefCell::new(then));
            dialogs::ask(self.window.upcast_ref(), "Save with what was deleted?", Some(KEEPS_OLD), &["Save anyway", "Cancel"], 1, move |r| {
                if let (Some(w), Some(0)) = (me.upgrade(), r) {
                    w.view.borrow_mut().allow_old();
                    w.write(to.clone(), then.take());
                }
            });
            return;
        }
        let ok = done.is_ok();
        self.told(done);
        self.refresh();
        let app = self.app.upgrade();
        if let (Some(app), Some(path), true) = (&app, &to, ok) {
            app.remember(path);
        }
        if let (Some(app), Some(then), true) = (app, then, ok) {
            app.perform(then);
        }
    }
    /// Does `then`, which closes this PDF, once its changes are saved or not
    /// wanted.
    pub fn leave(self: &Rc<Self>, then: Action) {
        self.commit();
        let Some(app) = self.app.upgrade() else { return };
        let done = self.view.borrow_mut().finish();
        let Err(why) = done else { return app.perform(then) };
        // The question says it already.
        let old = why.as_deref() == Some(KEEPS_OLD);
        self.refresh();
        let me = Rc::downgrade(self);
        let then = RefCell::new(Some(then));
        let name = self.view.borrow().name();
        dialogs::ask(self.window.upcast_ref(), &format!("Save changes to {name}?"), why.as_deref(), &["Save", "Don't save", "Cancel"], 0, move |r| {
            let (Some(w), Some(then)) = (me.upgrade(), then.take()) else { return };
            match r {
                Some(0) => {
                    if old {
                        w.view.borrow_mut().allow_old();
                    }
                    w.save(None, Some(then));
                }
                Some(1) => {
                    w.view.borrow_mut().discard();
                    if let Some(app) = w.app.upgrade() {
                        app.perform(then);
                    }
                }
                _ => {}
            }
        });
    }
    /// Asks for a name to save as.
    #[allow(deprecated)]
    fn choose(self: &Rc<Self>, done: impl Fn(&Rc<Self>, PathBuf) + 'static) {
        let d = gtk::FileChooserNative::new(Some("Save as"), Some(&self.window), gtk::FileChooserAction::Save, Some("_Save"), Some("_Cancel"));
        let path = self.view.borrow().path.clone();
        let f = gtk::FileFilter::new();
        f.set_name(Some("PDF document (*.pdf)"));
        f.add_suffix("pdf");
        d.add_filter(&f);
        d.set_current_name(&format!("{}.pdf", path.file_stem().unwrap_or_default().to_string_lossy()));
        if let Some(dir) = path.parent().filter(|d| d.is_dir()) {
            let _ = d.set_current_folder(Some(&gio::File::for_path(dir)));
        }
        let me = Rc::downgrade(self);
        show_chooser(d, move |d, r| {
            let (Some(w), Some(path)) = (me.upgrade(), d.file().and_then(|f| f.path()).filter(|_| r == gtk::ResponseType::Accept)) else { return };
            let named = crate::files::extension(&path) != "pdf";
            let path = if named { with_pdf(&path) } else { path };
            if named && path.exists() {
                return dialogs::message(w.window.upcast_ref(), "A PDF with this name is there already.", Some("Save it with another name, or write the name with .pdf at its end to replace it."));
            }
            done(&w, path);
        });
    }

    // ----- Typing ------------------------------------------------------------------

    fn enter(self: &Rc<Self>, entry: Entry) {
        let s = self.fine();
        let [x, y, right, bottom] = entry.area.map(|v| (v / s).round() as i32);
        let read: Box<dyn Fn() -> String>;
        let widget: gtk::Widget = if !entry.options.is_empty() {
            let list = gtk::DropDown::from_strings(&entry.options.iter().map(String::as_str).collect::<Vec<_>>());
            list.set_selected(entry.at.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
            let l = list.clone();
            // The number, or no number if none was chosen.
            read = Box::new(move || Some(l.selected()).filter(|n| *n != gtk::INVALID_LIST_POSITION).map_or(String::new(), |n| n.to_string()));
            let me = Rc::downgrade(self);
            list.connect_selected_notify(move |_| {
                let me = me.clone();
                glib::idle_add_local_once(move || {
                    if let Some(w) = me.upgrade() {
                        w.commit();
                        w.refresh();
                    }
                });
            });
            list.upcast()
        } else if entry.lines {
            let text = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).left_margin(2).build();
            text.buffer().set_text(&entry.text);
            let b = text.buffer();
            read = Box::new(move || b.text(&b.start_iter(), &b.end_iter(), true).into());
            text.upcast()
        } else {
            let text = gtk::Entry::builder().text(&entry.text).has_frame(false).build();
            let me = Rc::downgrade(self);
            text.connect_activate(move |_| {
                if let Some(w) = me.upgrade() {
                    w.commit();
                    w.area.grab_focus();
                    w.refresh();
                }
            });
            let t = text.clone();
            read = Box::new(move || t.text().into());
            text.upcast()
        };
        widget.add_css_class("wordpad-pdf-entry");
        let size = (entry.size / s).clamp(6., 200.);
        #[allow(deprecated)]
        if entry.options.is_empty() {
            let css = gtk::CssProvider::new();
            let style = format!("{} {}", if entry.face.2 { "italic" } else { "normal" }, if entry.face.1 { "bold" } else { "normal" });
            css.load_from_data(&format!(".wordpad-pdf-entry, .wordpad-pdf-entry text {{ font: {style} {size:.1}px \"{}\", sans-serif; min-height: 0; padding: 0 1px; background: white; color: black; }}\n.wordpad-pdf-entry {{ outline: 2px solid #3b82f6; border-radius: 0; box-shadow: none; }}", entry.face.0));
            widget.style_context().add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_USER);
        }
        widget.set_halign(gtk::Align::Start);
        widget.set_valign(gtk::Align::Start);
        widget.set_margin_start(x.max(0));
        widget.set_margin_top(y.max(0));
        widget.set_size_request((right - x).max(40), (bottom - y).max(12));
        self.root.add_overlay(&widget);
        widget.grab_focus();
        if let Some(list) = widget.downcast_ref::<gtk::DropDown>() {
            list.emit_by_name::<()>("activate", &[]);
        }
        self.typing.replace(Some(Typing(widget, read)));
    }
    /// Takes what was typed.
    pub fn commit(self: &Rc<Self>) {
        self.end(true)
    }
    fn end(self: &Rc<Self>, keep: bool) {
        let Some(Typing(widget, read)) = self.typing.take() else { return };
        let text = keep.then(&read);
        self.root.remove_overlay(&widget);
        self.view.borrow_mut().entered(text.as_deref());
    }
}
fn with_pdf(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".pdf");
    name.into()
}
