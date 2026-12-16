//! Page preview and printing with the shared page layout.
use crate::{
    files::Result,
    linux::canvas::Canvas,
    odt::Text,
    pages::{self, Sheet},
};
use gtk::{cairo, gdk, glib, prelude::*};
use std::{cell::RefCell, rc::Rc};

struct State {
    canvas: Canvas,
    pages: Vec<Sheet>,
    index: usize,
    rendered: Option<usize>,
}

pub fn paginate(doc: &Text) -> Result<(Canvas, Vec<Sheet>)> {
    let mut canvas = Canvas::new()?;
    let pages = pages::paginate(&mut canvas, doc)?;
    if pages.is_empty() {
        return Err("The document has no pages to show.".into());
    }
    Ok((canvas, pages))
}

/// Show the paginated document. Arrow keys, the mouse wheel or clicks on the
/// left and right halves change pages; Esc closes the preview.
pub fn show(parent: &gtk::Window, doc: &Text, print: impl Fn() + 'static) -> Result<()> {
    let (canvas, pages) = paginate(doc)?;
    let state = Rc::new(RefCell::new(State {
        canvas,
        pages,
        index: 0,
        rendered: None,
    }));
    let window = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("Page preview")
        .default_width(parent.width().max(640))
        .default_height(parent.height().max(560))
        .build();
    let header = gtk::HeaderBar::new();
    let prev = super::icons::button("go-previous-symbolic", 16);
    prev.set_tooltip_text(Some("Previous page"));
    let next = super::icons::button("go-next-symbolic", 16);
    next.set_tooltip_text(Some("Next page"));
    let label = gtk::Label::new(None);
    let print_button = gtk::Button::with_label("Print…");
    header.pack_start(&prev);
    header.pack_start(&label);
    header.pack_start(&next);
    header.pack_end(&print_button);
    window.set_titlebar(Some(&header));
    let area = gtk::DrawingArea::new();
    area.add_css_class("wordpad-preview");
    area.set_hexpand(true);
    area.set_vexpand(true);
    window.set_child(Some(&area));

    let refresh = {
        let state = state.clone();
        let label = label.clone();
        let area = area.clone();
        let prev = prev.clone();
        let next = next.clone();
        Rc::new(move || {
            let s = state.borrow();
            label.set_text(&format!("Page {} of {}", s.index + 1, s.pages.len()));
            prev.set_sensitive(s.index > 0);
            next.set_sensitive(s.index + 1 < s.pages.len());
            area.queue_draw();
        })
    };
    let go = {
        let state = state.clone();
        let refresh = refresh.clone();
        Rc::new(move |delta: i64| {
            {
                let mut s = state.borrow_mut();
                let n = s.pages.len() as i64;
                s.index = (s.index as i64 + delta).clamp(0, n - 1) as usize;
            }
            refresh();
        })
    };
    {
        let state = state.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut s = state.borrow_mut();
            let index = s.index;
            if s.rendered != Some(index) {
                let State { canvas, pages, .. } = &mut *s;
                if canvas.render(&pages[index]).is_err() {
                    return;
                }
                s.rendered = Some(index);
            }
            let (pw, ph) = s.canvas.size();
            let margin = 24.;
            let scale = ((w as f64 - 2. * margin) / pw as f64)
                .min((h as f64 - 2. * margin) / ph as f64)
                .max(0.01);
            let (dw, dh) = (pw as f64 * scale, ph as f64 * scale);
            let (x, y) = ((w as f64 - dw) / 2., (h as f64 - dh) / 2.);
            cr.set_source_rgba(0., 0., 0., 0.35);
            cr.rectangle(x + 4., y + 4., dw, dh);
            let _ = cr.fill();
            let _ = cr.save();
            cr.translate(x, y);
            cr.scale(scale, scale);
            let _ = cr.set_source_surface(s.canvas.surface(), 0., 0.);
            cr.source().set_filter(cairo::Filter::Good);
            cr.rectangle(0., 0., pw as f64, ph as f64);
            let _ = cr.fill();
            let _ = cr.restore();
        });
    }
    {
        let go = go.clone();
        prev.connect_clicked(move |_| go(-1));
    }
    {
        let go = go.clone();
        next.connect_clicked(move |_| go(1));
    }
    {
        let window = window.clone();
        print_button.connect_clicked(move |_| {
            window.close();
            print();
        });
    }
    let keys = gtk::EventControllerKey::new();
    {
        let go = go.clone();
        let window = window.clone();
        let state = state.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            let n = state.borrow().pages.len() as i64;
            match key {
                gdk::Key::Escape => window.close(),
                gdk::Key::Left | gdk::Key::Up | gdk::Key::Page_Up | gdk::Key::BackSpace => go(-1),
                gdk::Key::Right | gdk::Key::Down | gdk::Key::Page_Down | gdk::Key::space => go(1),
                gdk::Key::Home => go(-n),
                gdk::Key::End => go(n),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
    }
    window.add_controller(keys);
    let scroll = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
    );
    {
        let go = go.clone();
        scroll.connect_scroll(move |_, _, dy| {
            go(if dy > 0. { 1 } else { -1 });
            glib::Propagation::Stop
        });
    }
    area.add_controller(scroll);
    let click = gtk::GestureClick::new();
    {
        let go = go.clone();
        let area = area.clone();
        click.connect_pressed(move |_, _, x, _| {
            go(if x < area.width() as f64 / 2. { -1 } else { 1 });
        });
    }
    area.add_controller(click);
    refresh();
    window.present();
    Ok(())
}

/// A print operation that draws composed pages, scaled to fit the printable
/// area of each sheet.
pub fn operation(doc: &Text, name: &str) -> Result<gtk::PrintOperation> {
    let (canvas, pages) = paginate(doc)?;
    let op = gtk::PrintOperation::new();
    op.set_job_name(name);
    op.set_n_pages(pages.len() as i32);
    op.set_embed_page_setup(true);
    let state = Rc::new(RefCell::new((canvas, pages)));
    op.connect_draw_page(move |_, ctx, n| {
        let mut s = state.borrow_mut();
        let (canvas, pages) = &mut *s;
        let Some(page) = pages.get(n as usize) else {
            return;
        };
        if canvas.render(page).is_err() {
            return;
        }
        let (pw, ph) = canvas.size();
        let cr = ctx.cairo_context();
        let (w, h) = (ctx.width(), ctx.height());
        let scale = (w / pw as f64).min(h / ph as f64);
        cr.translate((w - pw as f64 * scale) / 2., (h - ph as f64 * scale) / 2.);
        cr.scale(scale, scale);
        let _ = cr.set_source_surface(canvas.surface(), 0., 0.);
        cr.source().set_filter(cairo::Filter::Best);
        let _ = cr.paint();
    });
    Ok(op)
}

/// Show the print dialog and print. Settings chosen there are kept for the
/// next print in this window.
pub fn print(
    parent: &gtk::Window,
    doc: &Text,
    name: &str,
    settings: &RefCell<(Option<gtk::PrintSettings>, Option<gtk::PageSetup>)>,
    done: impl Fn(Result<()>) + 'static,
) -> Result<()> {
    let op = operation(doc, name)?;
    {
        let s = settings.borrow();
        if let Some(v) = &s.0 {
            op.set_print_settings(Some(v));
        }
        if let Some(v) = &s.1 {
            op.set_default_page_setup(Some(v));
        }
    }
    match op.run(gtk::PrintOperationAction::PrintDialog, Some(parent)) {
        Ok(gtk::PrintOperationResult::Apply) => {
            let mut s = settings.borrow_mut();
            s.0 = op.print_settings();
            s.1 = Some(op.default_page_setup());
            done(Ok(()))
        }
        Ok(_) => done(Ok(())),
        Err(e) => done(Err(e.to_string())),
    }
    Ok(())
}
