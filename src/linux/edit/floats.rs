//! Pictures placed freely on a OneNote page. Such a picture keeps a
//! placeholder character in its paragraph, which takes no room in the text,
//! and is shown over the page at its position. Moving one replaces its
//! placeholder, so undo, cut, paste and delete work as for any picture.
//!
//! Any picture, placed or in the text (in documents too), is resized by
//! dragging its bottom right corner.
use super::*;

/// A widget showing a placed picture over the page. GTK cannot take a
/// widget back out of a text view's overlay, so widgets are kept and reused:
/// one without a picture is hidden.
pub(super) struct Float {
    paintable: Rc<RefCell<Option<Picture>>>,
    widget: gtk::Picture,
}

/// A picture being dragged out of the text.
pub(super) struct Drag {
    offset: i32,
    picture: layout::Picture,
    texture: gdk::Texture,
    /// Where the picture was drawn, in buffer pixels.
    origin: (i32, i32),
    /// Whether the picture has moved far enough to be dragged.
    moving: bool,
    /// Dragging its corner resizes the picture where it is.
    resize: bool,
}

impl Editor {
    /// Lets pictures be dragged out of the text and placed anywhere on the
    /// page, as on OneNote pages.
    pub fn set_free_pictures(&self, on: bool) {
        self.free.set(on);
        self.schedule_floats();
    }

    /// Buffer pixels for a position on the page, in twips.
    pub fn float_px(&self, at: (i32, i32)) -> (i32, i32) {
        let z = self.zoom.get();
        (
            self.base + (at.0 as f64 / 15. * z).round() as i32,
            (at.1 as f64 / 15. * z).round() as i32,
        )
    }
    /// A position on the page, in twips, for buffer pixels.
    pub fn float_at(&self, x: i32, y: i32) -> (i32, i32) {
        let z = self.zoom.get().max(0.1);
        (
            (((x - self.base) as f64 / z) * 15.).round().max(0.) as i32,
            ((y as f64 / z) * 15.).round().max(0.) as i32,
        )
    }
    fn picture_px(&self, p: &layout::Picture) -> (i32, i32) {
        let z = self.zoom.get();
        let (w, h) = p.display_size();
        (
            (w as f64 / 15. * z).round().max(1.) as i32,
            (h as f64 / 15. * z).round().max(1.) as i32,
        )
    }

    /// Every picture in the buffer, with its offset.
    fn buffer_pictures(&self) -> Vec<(i32, Picture)> {
        let (a, b) = self.buffer.bounds();
        let text = self.buffer.slice(&a, &b, true);
        let mut out = vec![];
        for (i, c) in text.chars().enumerate() {
            if c != OBJECT {
                continue;
            }
            if let Some(p) = self
                .buffer
                .iter_at_offset(i as i32)
                .paintable()
                .and_then(|p| p.downcast::<Picture>().ok())
            {
                out.push((i as i32, p));
            }
        }
        out
    }
    /// The picture at a text offset.
    #[cfg(test)]
    pub fn pictures_at(&self, at: i32) -> Option<layout::Picture> {
        self.buffer.iter_at_offset(at).paintable()?.downcast::<Picture>().ok()?.picture()
    }
    /// The pictures in the text, in order.
    #[cfg(test)]
    pub fn all_pictures(&self) -> Vec<layout::Picture> {
        self.buffer_pictures().into_iter().filter_map(|(_, p)| p.picture()).collect()
    }
    /// Where the placed picture with this data is, as a text offset.
    pub fn placed_offset(&self, data: &std::sync::Arc<[u8]>) -> Option<i32> {
        self.buffer_pictures()
            .into_iter()
            .find(|(_, p)| p.picture().is_some_and(|q| std::sync::Arc::ptr_eq(&q.data, data)))
            .map(|(i, _)| i)
    }
    pub(super) fn offset_of(&self, p: &Picture) -> Option<i32> {
        self.buffer_pictures().into_iter().find(|(_, q)| q == p).map(|(i, _)| i)
    }

    /// Updates the placed pictures after the text changed.
    pub(super) fn schedule_floats(&self) {
        if self.cell || self.float_pending.replace(true) {
            return;
        }
        let w = self.weak();
        glib::idle_add_local_once(move || {
            if let Some(e) = Editor::up(&w) {
                e.float_pending.set(false);
                e.sync_floats();
            }
        });
    }

    /// Shows each placed picture over the page, at its position and size,
    /// outlined when its placeholder is selected.
    pub fn sync_floats(&self) {
        if self.cell {
            return;
        }
        self.sync_areas();
        let placed: Vec<(i32, Picture)> =
            self.buffer_pictures().into_iter().filter(|(_, p)| p.placed()).collect();
        let mut floats = self.floats.borrow_mut();
        // Free the widgets of pictures no longer in the text.
        for f in floats.iter() {
            let gone = f.paintable.borrow().as_ref().is_some_and(|p| !placed.iter().any(|(_, q)| q == p));
            if gone {
                f.paintable.replace(None);
                f.widget.set_visible(false);
            }
        }
        // A chosen picture no longer in the text is no longer chosen.
        let chosen = self.chosen.borrow().clone();
        if chosen.as_ref().is_some_and(|c| !placed.iter().any(|(_, p)| p == c)) {
            self.chosen.replace(None);
        }
        let chosen = self.chosen.borrow().clone();
        let mut chosen_box = None;
        for (_, p) in placed {
            let Some(pic) = p.picture() else { continue };
            let Some(at) = pic.at else { continue };
            let (x, y) = self.float_px(at);
            let (w, h) = self.picture_px(&pic);
            let shown = floats.iter().position(|f| f.paintable.borrow().as_ref() == Some(&p));
            let i = match shown.or_else(|| floats.iter().position(|f| f.paintable.borrow().is_none())) {
                Some(i) => i,
                None => {
                    let f = self.float_widget();
                    self.view.add_overlay(&f.widget, x, y);
                    floats.push(f);
                    floats.len() - 1
                }
            };
            let f = &floats[i];
            if shown.is_none() {
                f.paintable.replace(Some(p.clone()));
                f.widget.set_paintable(p.texture().as_ref());
                f.widget.set_visible(true);
            }
            self.view.move_overlay(&f.widget, x, y);
            f.widget.set_size_request(w, h);
            if chosen.as_ref() == Some(&p) {
                f.widget.add_css_class("selected");
                chosen_box = Some((x, y, w, h));
            } else {
                f.widget.remove_css_class("selected");
            }
        }
        drop(floats);
        self.place_handle(chosen_box);
    }

    /// Shows the corner that resizes the chosen placed picture, at the
    /// bottom right of `chosen` (buffer pixels), or hides it.
    fn place_handle(&self, chosen: Option<(i32, i32, i32, i32)>) {
        let Some((x, y, w, h)) = chosen else {
            if let Some(handle) = self.handle.borrow().as_ref() {
                handle.set_visible(false);
            }
            return;
        };
        let mut slot = self.handle.borrow_mut();
        let handle = slot.get_or_insert_with(|| {
            let handle = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            handle.add_css_class("wordpad-float-handle");
            handle.set_size_request(10, 10);
            // The page itself takes the press: see connect_picture_drag.
            handle.set_can_target(false);
            self.view.add_overlay(&handle, x + w - 6, y + h - 6);
            handle
        });
        self.view.move_overlay(&*handle, x + w - 6, y + h - 6);
        handle.set_visible(true);
    }

    /// Scales the picture at `offset` by `s`, keeping its shape, as one step
    /// to undo; it stays chosen, or selected in the text.
    pub fn resize_picture(&self, offset: i32, s: f64) {
        let Some(p) = self.buffer.iter_at_offset(offset).paintable().and_then(|p| p.downcast::<Picture>().ok()) else {
            return;
        };
        let Some(mut pic) = p.picture() else { return };
        (pic.width, pic.height) = pic.scaled(s);
        let placed = pic.at.is_some() && self.free.get();
        self.replace_picture(offset, Some(pic));
        if placed {
            self.choose_at(offset);
        } else {
            self.select_picture(offset);
        }
    }

    /// A widget for placed pictures: click selects its picture, dragging
    /// moves it.
    fn float_widget(&self) -> Float {
        let widget = gtk::Picture::new();
        let slot: Rc<RefCell<Option<Picture>>> = Rc::default();
        widget.set_can_shrink(true);
        widget.set_content_fit(gtk::ContentFit::Fill);
        widget.add_css_class("wordpad-float");
        widget.set_cursor_from_name(Some("move"));
        widget.set_tooltip_text(Some("Drag to move the picture"));
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);
        let start = Rc::new(Cell::new((0, 0)));
        let (w, current, from) = (self.weak(), slot.clone(), start.clone());
        drag.connect_drag_begin(move |g, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
            let Some(e) = Editor::up(&w) else { return };
            let Some(p) = current.borrow().clone() else { return };
            e.choose(Some(p.clone()));
            if let Some(at) = p.picture().and_then(|p| p.at) {
                from.set(e.float_px(at));
            }
        });
        let (w, from, moved) = (self.weak(), start.clone(), widget.clone());
        drag.connect_drag_update(move |_, dx, dy| {
            let Some(e) = Editor::up(&w) else { return };
            let (x, y) = from.get();
            e.view.move_overlay(&moved, x + dx.round() as i32, y + dy.round() as i32);
        });
        let (w, current, from) = (self.weak(), slot.clone(), start);
        drag.connect_drag_end(move |_, dx, dy| {
            let Some(e) = Editor::up(&w) else { return };
            if dx * dx + dy * dy < 9. {
                e.schedule_floats();
                return;
            }
            let Some(p) = current.borrow().clone() else { return };
            let (x, y) = from.get();
            let at = e.float_at(x + dx.round() as i32, y + dy.round() as i32);
            e.move_float(&p, at);
        });
        widget.add_controller(drag);
        Float { paintable: slot, widget }
    }

    /// Whether a placed picture is chosen.
    #[cfg(test)]
    pub fn has_chosen(&self) -> bool {
        self.chosen.borrow().is_some()
    }
    /// Where the shown placed pictures are, in buffer pixels, with size.
    #[cfg(test)]
    pub fn float_boxes(&self) -> Vec<(i32, i32, i32, i32)> {
        self.floats
            .borrow()
            .iter()
            .filter(|f| f.widget.is_visible() && f.paintable.borrow().is_some())
            .filter_map(|f| {
                let b = f.widget.compute_bounds(&self.view)?;
                let (x, y) = self.view.window_to_buffer_coords(
                    gtk::TextWindowType::Widget,
                    b.x().round() as i32,
                    b.y().round() as i32,
                );
                Some((x, y, b.width().round() as i32, b.height().round() as i32))
            })
            .collect()
    }

    /// Selects the picture at `offset`, so Delete, Cut and the picture
    /// commands act on it.
    fn select_picture(&self, offset: i32) {
        let a = self.buffer.iter_at_offset(offset);
        let b = self.buffer.iter_at_offset(offset + 1);
        self.buffer.select_range(&b, &a);
        self.view.grab_focus();
        self.schedule_floats();
    }

    /// Moves a placed picture to `at`, in twips, as one step to undo.
    fn move_float(&self, p: &Picture, at: (i32, i32)) {
        let (Some(offset), Some(mut pic)) = (self.offset_of(p), p.picture()) else { return };
        pic.at = Some(at);
        self.replace_picture(offset, Some(pic));
        self.choose_at(offset);
    }

    /// Places the picture at `offset` freely at `at`, or puts a placed one
    /// back in the text with None.
    pub fn place_picture(&self, offset: i32, at: Option<(i32, i32)>) {
        let Some(p) = self
            .buffer
            .iter_at_offset(offset)
            .paintable()
            .and_then(|p| p.downcast::<Picture>().ok())
        else {
            return;
        };
        let Some(mut pic) = p.picture() else { return };
        pic.at = at;
        if at.is_some() {
            pic.right = false;
        }
        self.replace_picture(offset, Some(pic));
        if at.is_some() {
            self.choose_at(offset);
        } else {
            self.select_picture(offset);
        }
    }

    /// Chooses a placed picture, or none: it is outlined, and Delete
    /// removes it. The text keeps its own selection and caret.
    fn choose(&self, p: Option<Picture>) {
        if *self.chosen.borrow() != p {
            self.chosen.replace(p);
            self.schedule_floats();
        }
        self.view.grab_focus();
    }
    /// Chooses the placed picture at `offset`.
    fn choose_at(&self, offset: i32) {
        let p = self
            .buffer
            .iter_at_offset(offset)
            .paintable()
            .and_then(|p| p.downcast::<Picture>().ok())
            .filter(|p| p.placed());
        // The caret goes after the picture's place in the text.
        let after = self.buffer.iter_at_offset(offset + 1);
        self.buffer.place_cursor(&after);
        self.choose(p);
    }
    /// Keys for the chosen placed picture: Delete or Backspace removes it,
    /// Escape lets it go. Any other key lets it go and works as usual.
    pub fn float_key(&self, key: gdk::Key, ctrl: bool) -> bool {
        let Some(p) = self.chosen.borrow().clone() else { return false };
        match key {
            // Copy and cut work on the chosen picture.
            gdk::Key::c | gdk::Key::C | gdk::Key::x | gdk::Key::X | gdk::Key::Insert if ctrl => false,
            gdk::Key::Delete | gdk::Key::KP_Delete | gdk::Key::BackSpace => {
                if let Some(offset) = self.offset_of(&p) {
                    self.replace_picture(offset, None);
                }
                self.choose(None);
                true
            }
            gdk::Key::Escape => {
                self.choose(None);
                true
            }
            gdk::Key::Shift_L | gdk::Key::Shift_R | gdk::Key::Control_L | gdk::Key::Control_R | gdk::Key::Alt_L | gdk::Key::Alt_R | gdk::Key::Super_L | gdk::Key::Super_R => false,
            _ => {
                self.choose(None);
                false
            }
        }
    }

    /// The picture in the text whose bottom right corner is under a point of
    /// the view: its offset, the picture and its top left in buffer pixels.
    pub(super) fn corner_under(&self, x: f64, y: f64) -> Option<(i32, Picture, (i32, i32))> {
        const GRIP: i32 = 8;
        let (bx, by) = self.view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let on = |right: i32, bottom: i32, w: i32, h: i32| {
            (right - GRIP.min(w / 3)..=right + GRIP).contains(&bx) && (bottom - GRIP.min(h / 3)..=bottom + GRIP).contains(&by)
        };
        // The chosen placed picture is above the text.
        if let Some(p) = self.chosen.borrow().clone() {
            if let Some((pic, at)) = p.picture().and_then(|q| q.at.map(|at| (q, at))) {
                let ((left, top), (w, h)) = (self.float_px(at), self.picture_px(&pic));
                if on(left + w, top + h, w, h) {
                    return Some((self.offset_of(&p)?, p, (left, top)));
                }
            }
        }
        let grip = GRIP as f64;
        let (offset, p, rect) = self.picture_under(x, y).or_else(|| self.picture_under(x - grip, y - grip))?;
        let (w, h) = self.picture_px(&p.picture()?);
        let bottom = rect.y() + rect.height();
        on(rect.x() + w, bottom, w, h).then_some((offset, p, (rect.x(), bottom - h)))
    }

    /// The picture in the text under a point of the view, if any.
    pub(super) fn picture_under(&self, x: f64, y: f64) -> Option<(i32, Picture, gdk::Rectangle)> {
        let (bx, by) =
            self.view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let it = self.view.iter_at_location(bx, by)?;
        let mut before = it;
        before.backward_char();
        for c in [it, before] {
            let Some(p) = c.paintable().and_then(|p| p.downcast::<Picture>().ok()) else { continue };
            if p.placed() {
                continue;
            }
            let rect = self.view.iter_location(&c);
            let pic = p.picture()?;
            let (w, _) = self.picture_px(&pic);
            // A picture on the right is drawn at the end of its line.
            let left = if pic.right { rect.x() + rect.width() - w } else { rect.x() };
            if bx >= left && bx < rect.x() + rect.width() && by >= rect.y() && by < rect.y() + rect.height() {
                let drawn = gdk::Rectangle::new(left, rect.y(), w, rect.height());
                return Some((c.offset(), p, drawn));
            }
        }
        None
    }

    /// On notebook pages, pressing a picture in the text selects it, and
    /// dragging it places it freely where it is dropped.
    pub(super) fn connect_picture_drag(&self) {
        if self.cell {
            return;
        }
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = self.weak();
        drag.connect_drag_begin(move |g, x, y| {
            let Some(e) = Editor::up(&w) else { return };
            // While drawing, the drawing takes every press.
            let picked = e.view.pick(x, y, gtk::PickFlags::DEFAULT);
            if picked.as_ref().is_some_and(|p| p.has_css_class("wordpad-ink")) {
                return;
            }
            // The corner of a picture resizes it, in documents too.
            if let Some((offset, p, origin)) = e.corner_under(x, y) {
                let (Some(picture), Some(texture)) = (p.picture(), p.texture()) else { return };
                g.set_state(gtk::EventSequenceState::Claimed);
                if picture.at.is_none() || !e.free.get() {
                    e.choose(None);
                    e.select_picture(offset);
                }
                e.drag.replace(Some(Drag { offset, picture, texture, origin, moving: false, resize: true }));
                return;
            }
            // Placed pictures handle their own presses; a press anywhere
            // else lets a chosen one go.
            if picked.is_some_and(|p| p.has_css_class("wordpad-float")) {
                return;
            }
            if !e.free.get() {
                return;
            }
            e.choose(None);
            let Some((offset, p, rect)) = e.picture_under(x, y) else { return };
            let (Some(picture), Some(texture)) = (p.picture(), p.texture()) else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            e.select_picture(offset);
            e.drag.replace(Some(Drag { offset, picture, texture, origin: (rect.x(), rect.y()), moving: false, resize: false }));
        });
        let w = self.weak();
        drag.connect_drag_update(move |_, dx, dy| {
            let Some(e) = Editor::up(&w) else { return };
            let mut drag = e.drag.borrow_mut();
            let Some(d) = drag.as_mut() else { return };
            let (x, y) = if d.resize { d.origin } else { (d.origin.0 + dx.round() as i32, d.origin.1 + dy.round() as i32) };
            if !d.moving && dx * dx + dy * dy < if d.resize { 4. } else { 16. } {
                return;
            }
            // A placed picture itself takes the new size as its corner moves.
            if d.resize && d.picture.at.is_some() && e.free.get() {
                d.moving = true;
                let (w, h) = e.picture_px(&d.picture);
                let s = layout::resize_scale((w, h), (dx.round() as i32, dy.round() as i32));
                let (w, h) = ((w as f64 * s).round() as i32, (h as f64 * s).round() as i32);
                let chosen = e.chosen.borrow().clone();
                if let Some(f) = e.floats.borrow().iter().find(|f| *f.paintable.borrow() == chosen) {
                    f.widget.set_size_request(w, h);
                }
                if let Some(handle) = e.handle.borrow().as_ref() {
                    e.view.move_overlay(handle, x + w - 6, y + h - 6);
                }
                return;
            }
            // A faint copy of the picture follows the pointer.
            let mut ghost = e.ghost.borrow_mut();
            let ghost = ghost.get_or_insert_with(|| {
                let g = gtk::Picture::new();
                g.set_can_shrink(true);
                g.set_content_fit(gtk::ContentFit::Fill);
                g.set_opacity(0.6);
                g.set_can_target(false);
                e.view.add_overlay(&g, x, y);
                g
            });
            let (w, h) = e.picture_px(&d.picture);
            if !d.moving {
                d.moving = true;
                ghost.set_paintable(Some(&d.texture));
                ghost.set_size_request(w, h);
                ghost.set_visible(true);
            }
            // Resizing shows the picture at its new size.
            if d.resize {
                let s = layout::resize_scale((w, h), (dx.round() as i32, dy.round() as i32));
                ghost.set_size_request((w as f64 * s).round() as i32, (h as f64 * s).round() as i32);
            }
            e.view.move_overlay(ghost, x, y);
        });
        let w = self.weak();
        drag.connect_drag_end(move |_, dx, dy| {
            let Some(e) = Editor::up(&w) else { return };
            let Some(d) = e.drag.take() else { return };
            if !d.moving {
                return;
            }
            if let Some(g) = e.ghost.borrow().as_ref() {
                g.set_visible(false);
            }
            if d.resize {
                let size = e.picture_px(&d.picture);
                e.resize_picture(d.offset, layout::resize_scale(size, (dx.round() as i32, dy.round() as i32)));
                return;
            }
            let at = e.float_at(d.origin.0 + dx.round() as i32, d.origin.1 + dy.round() as i32);
            e.place_picture(d.offset, Some(at));
        });
        self.view.add_controller(drag);
        // Over a picture's corner the pointer shows it can be resized.
        let motion = gtk::EventControllerMotion::new();
        let (w, shown) = (self.weak(), Rc::new(Cell::new(false)));
        motion.connect_motion(move |_, x, y| {
            let Some(e) = Editor::up(&w) else { return };
            let over = e.drag.borrow().as_ref().is_some_and(|d| d.resize) || e.corner_under(x, y).is_some();
            if shown.replace(over) != over {
                e.view.set_cursor_from_name(Some(if over { "nwse-resize" } else { "text" }));
            }
        });
        self.view.add_controller(motion);
    }
}
