//! Free-positioned notebook text. Reuse the rich text editor used by table
//! cells so the ribbon, undo history and font styles follow the caret.
use super::*;

pub(super) struct Area {
    pub(super) editor: Editor,
    at: Cell<(i32, i32)>,
}

impl Editor {
    /// Remember the active notebook insertion point before the chooser
    /// takes focus. Placed images belong to the page, not a child text view.
    pub fn notebook_picture_origin(&self) -> Option<(i32, i32)> {
        if !self.free.get() { return None; }
        let active = self.active();
        for a in self.areas.borrow().iter() {
            if Rc::ptr_eq(&a.editor.0, &active.0) {
                let (x, y) = a.at.get();
                let below = if active.buffer.char_count() == 0 {
                    0
                } else {
                    ((active.view.height() + 4) as f64 * 15. / self.zoom()).round() as i32
                };
                return Some((x, y.saturating_add(below)));
            }
        }
        let it = self.buffer.iter_at_mark(&self.buffer.get_insert());
        let r = self.view.iter_location(&it);
        Some(self.float_at(r.x(), r.y()))
    }

    pub fn notebook_page(mut doc: Vec<Block>) -> Result<Self> {
        let areas = crate::onenote::take_areas(&mut doc);
        let page = Self::new(Content::Document(doc))?;
        page.set_free_pictures(true);
        page.notes.set(true);
        for (at, blocks) in areas {
            let paras = blocks
                .into_iter()
                .filter_map(|b| match b {
                    Block::Para(p) => Some(p),
                    _ => None,
                })
                .collect::<Vec<_>>();
            page.add_area(at, &paras);
        }
        Ok(page)
    }

    pub(super) fn capture_areas(&self, doc: &mut Vec<Block>) {
        for a in self.areas.borrow().iter() {
            if a.editor.buffer.char_count() > 0 {
                crate::onenote::append_area(doc, a.at.get(), a.editor.document());
            }
        }
    }

    fn add_area(&self, at: (i32, i32), paragraphs: &[Paragraph]) -> Editor {
        let child = Editor::cell(self, paragraphs);
        child.view.add_css_class("wordpad-area");
        child.set_dirty(false);
        let parent = self.weak();
        let weak_child = child.weak();
        child.on_change(move || {
            if let (Some(page), Some(area)) = (Editor::up(&parent), Editor::up(&weak_child)) {
                if area.dirty() {
                    page.buffer.set_modified(true);
                }
                page.schedule_floats();
                page.notify();
            }
        });
        let parent = self.weak();
        child.on_cursor(move || {
            if let Some(page) = Editor::up(&parent) {
                page.cursor_moved();
            }
        });
        let focus = gtk::EventControllerFocus::new();
        let area = child.weak();
        focus.connect_leave(move |_| {
            if let Some(e) = Editor::up(&area) {
                if e.buffer.char_count() == 0 {
                    e.view.set_visible(false);
                }
            }
        });
        child.view.add_controller(focus);
        let (x, y) = self.float_px(at);
        self.view.add_overlay(&child.view, x, y);
        self.areas.borrow_mut().push(Area {
            editor: child.clone(),
            at: Cell::new(at),
        });
        self.schedule_floats();
        child
    }

    pub(super) fn sync_areas(&self) {
        for a in self.areas.borrow().iter() {
            let (x, y) = self.float_px(a.at.get());
            let v = &a.editor.view;
            let x = x.min((self.view.width() - 42).max(self.base));
            let limit = (self.view.width() - x - 4)
                .max(36)
                .min(px(5760, self.zoom()));
            let layout = v.create_pango_layout(Some(&a.editor.visible_text()));
            let width = ((layout.pixel_size().0 as f64 * self.zoom()).ceil() as i32 + 30)
                .clamp(36, limit.max(36));
            v.set_size_request(width, -1);
            self.view.move_overlay(v, x, y);
        }
    }

    pub(super) fn connect_areas(&self) {
        if self.cell {
            return;
        }
        let click = gtk::GestureClick::new();
        click.set_button(1);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.weak();
        click.connect_pressed(move |g, count, x, y| {
            let Some(e) = Editor::up(&weak) else { return };
            if !e.free.get()
                || count != 1
                || g.current_event_state()
                    .intersects(crate::linux::PRIMARY | gdk::ModifierType::SHIFT_MASK)
            {
                return;
            }
            let mut picked = e.view.pick(x, y, gtk::PickFlags::DEFAULT);
            while let Some(widget) = picked {
                if widget == *e.view.upcast_ref::<gtk::Widget>() {
                    break;
                }
                if widget.has_css_class("wordpad-cell")
                    || widget.has_css_class("wordpad-float")
                    || widget.has_css_class("wordpad-ink")
                    || widget.has_css_class("wordpad-table-cell")
                {
                    return;
                }
                picked = widget.parent();
            }
            if e.picture_under(x, y).is_some() {
                return;
            }
            let (bx, by) =
                e.view
                    .window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
            if let Some(it) = e.view.iter_at_location(bx, by) {
                let r = e.view.iter_location(&it);
                let blank = by > r.y() + r.height() + 3
                    || (it.ends_line() && bx > r.x() + r.width() + 12)
                    || (it.starts_line() && bx + 12 < r.x());
                if !blank {
                    return;
                }
            }
            g.set_state(gtk::EventSequenceState::Claimed);
            let at = e.float_at(bx, by);
            let empty = e
                .areas
                .borrow()
                .iter()
                .find(|a| a.editor.buffer.char_count() == 0 && !a.editor.dirty())
                .map(|a| {
                    a.at.set(at);
                    a.editor.clone()
                });
            let field = empty.unwrap_or_else(|| {
                // A new text box starts in the remembered font.
                let mut p = Paragraph::default();
                p.runs.push((default_font(), String::new()));
                e.add_area(at, &[p])
            });
            e.sync_areas();
            field.view.set_visible(true);
            field.view.grab_focus();
        });
        self.view.add_controller(click);
    }
}
