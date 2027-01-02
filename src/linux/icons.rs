//! Toolbar and menu icons drawn as vector lines.
//!
//! The Windows build draws its icons from the Segoe Fluent Icons font. Icon
//! themes on Linux differ: many have no 16 px symbolic version of an icon,
//! so GTK scales a larger bitmap down and the icon looks blurry. These icons
//! are drawn with Cairo at the screen's own scale, with lines snapped to whole
//! pixels, so they are sharp on every theme and display. They take their
//! colour from CSS, like symbolic icons.

use gtk::cairo;
use gtk::prelude::*;

/// An icon `size` pixels square. Names follow the freedesktop icon names; a
/// name without a drawing here falls back to the icon theme.
pub fn new(name: &str, size: i32) -> gtk::Widget {
    if !known(name) {
        let i = gtk::Image::from_icon_name(name);
        i.set_pixel_size(size);
        return i.upcast();
    }
    let d = gtk::DrawingArea::new();
    d.set_content_width(size);
    d.set_content_height(size);
    d.set_valign(gtk::Align::Center);
    d.add_css_class("wp-icon");
    d.set_widget_name(name);
    d.set_draw_func(move |w, cr, width, height| {
        #[allow(deprecated)]
        let c = w.style_context().color();
        cr.set_source_rgba(
            c.red() as f64,
            c.green() as f64,
            c.blue() as f64,
            c.alpha() as f64,
        );
        let ox = ((width - size) / 2) as f64;
        let oy = ((height - size) / 2) as f64;
        paint(cr, w.widget_name().as_str(), size as f64, w.scale_factor() as f64, ox, oy);
    });
    d.upcast()
}

/// Changes the icon shown by a widget made by [`new`].
pub fn set(w: &gtk::Widget, name: &str) {
    if let Some(i) = w.downcast_ref::<gtk::Image>() {
        i.set_icon_name(Some(name));
    } else {
        w.set_widget_name(name);
        w.queue_draw();
    }
}

/// A flat button showing an icon.
pub fn button(name: &str, size: i32) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(&new(name, size)));
    b
}

pub fn known(name: &str) -> bool {
    let Ok(s) = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1) else {
        return false;
    };
    let Ok(cr) = cairo::Context::new(&s) else {
        return false;
    };
    paint(&cr, name, 16., 1., 0., 0.)
}

struct Pen<'a> {
    cr: &'a cairo::Context,
    s: f64,
    dev: f64,
    off: f64,
    ox: f64,
    oy: f64,
    flip: bool,
}

impl Pen<'_> {
    fn snap(&self, v: f64) -> f64 {
        ((v * self.dev - self.off).round() + self.off) / self.dev
    }
    fn edge(&self, v: f64) -> f64 {
        (v * self.dev).round() / self.dev
    }
    fn x(&self, v: f64) -> f64 {
        let v = if self.flip { 16. - v } else { v };
        self.snap(self.ox + v * self.s)
    }
    fn y(&self, v: f64) -> f64 {
        self.snap(self.oy + v * self.s)
    }
    fn path(&self, pts: &[(f64, f64)]) {
        for (i, &(x, y)) in pts.iter().enumerate() {
            if i == 0 {
                self.cr.move_to(self.x(x), self.y(y));
            } else {
                self.cr.line_to(self.x(x), self.y(y));
            }
        }
    }
    fn line(&self, pts: &[(f64, f64)]) {
        self.path(pts);
        let _ = self.cr.stroke();
    }
    fn poly(&self, pts: &[(f64, f64)]) {
        self.path(pts);
        self.cr.close_path();
        let _ = self.cr.stroke();
    }
    fn rounded(&self, x: f64, y: f64, w: f64, h: f64, r: f64) {
        let (x0, x1) = (self.x(x).min(self.x(x + w)), self.x(x).max(self.x(x + w)));
        let (y0, y1) = (self.y(y), self.y(y + h));
        let r = (r * self.s).min((x1 - x0) / 2.).min((y1 - y0) / 2.);
        let cr = self.cr;
        cr.new_sub_path();
        if r <= 0. {
            cr.rectangle(x0, y0, x1 - x0, y1 - y0);
            return;
        }
        use std::f64::consts::PI;
        cr.arc(x1 - r, y0 + r, r, -PI / 2., 0.);
        cr.arc(x1 - r, y1 - r, r, 0., PI / 2.);
        cr.arc(x0 + r, y1 - r, r, PI / 2., PI);
        cr.arc(x0 + r, y0 + r, r, PI, 1.5 * PI);
        cr.close_path();
    }
    fn rect(&self, x: f64, y: f64, w: f64, h: f64, r: f64) {
        self.rounded(x, y, w, h, r);
        let _ = self.cr.stroke();
    }
    fn circle_path(&self, cx: f64, cy: f64, r: f64) {
        self.cr.new_sub_path();
        self.cr
            .arc(self.x(cx), self.y(cy), r * self.s, 0., std::f64::consts::TAU);
    }
    fn circle(&self, cx: f64, cy: f64, r: f64) {
        self.circle_path(cx, cy, r);
        let _ = self.cr.stroke();
    }
    fn dot(&self, cx: f64, cy: f64, r: f64) {
        self.circle_path(cx, cy, r);
        let _ = self.cr.fill();
    }
    fn fill(&self, x: f64, y: f64, w: f64, h: f64) {
        let (x0, x1) = (self.ox + x * self.s, self.ox + (x + w) * self.s);
        let (y0, y1) = (self.oy + y * self.s, self.oy + (y + h) * self.s);
        let (x0, x1) = (self.edge(x0.min(x1)), self.edge(x0.max(x1)));
        let (y0, y1) = (self.edge(y0), self.edge(y1));
        self.cr.rectangle(x0, y0, x1 - x0, y1 - y0);
        let _ = self.cr.fill();
    }
    /// Clears an area so lines drawn next are not crossed by earlier ones.
    fn erase(&self, f: impl Fn(&Self)) {
        self.cr.save().ok();
        self.cr.set_operator(cairo::Operator::Clear);
        self.cr.new_path();
        f(self);
        let _ = self.cr.fill();
        self.cr.restore().ok();
    }
    fn dashed(&self, f: impl Fn(&Self)) {
        self.cr.save().ok();
        self.cr.set_dash(&[1.5 * self.s, 1.5 * self.s], 0.);
        f(self);
        self.cr.restore().ok();
    }
    fn magnifier(&self, cx: f64, cy: f64, r: f64) {
        self.circle(cx, cy, r);
        let d = r * std::f64::consts::FRAC_1_SQRT_2;
        self.line(&[(cx + d, cy + d), (14.5, 14.5)]);
    }
    fn page(&self) {
        self.poly(&[(3.5, 1.5), (9.5, 1.5), (12.5, 4.5), (12.5, 14.5), (3.5, 14.5)]);
        self.line(&[(9.5, 1.5), (9.5, 4.5), (12.5, 4.5)]);
    }
    fn undo(&self) {
        let cr = self.cr;
        self.line(&[(5.5, 2.5), (2.5, 5.5), (5.5, 8.5)]);
        let (top, bottom) = (self.y(5.5), self.y(13.5));
        let r = (bottom - top) / 2.;
        let cx = self.x(10.);
        cr.move_to(self.x(2.5), top);
        cr.line_to(cx, top);
        if self.flip {
            cr.arc_negative(cx, top + r, r, -std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2 - std::f64::consts::TAU);
        } else {
            cr.arc(cx, top + r, r, -std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2);
        }
        cr.line_to(self.x(6.5), bottom);
        let _ = cr.stroke();
    }
    fn lines(&self, spans: &[(f64, f64)]) {
        for (i, &(a, b)) in spans.iter().enumerate() {
            let y = 3.5 + 3. * i as f64;
            self.line(&[(a, y), (b, y)]);
        }
    }
}

/// Draws icon `name` at `size` logical pixels for a screen scale of `dev`.
/// Returns false if there is no drawing for the name.
fn paint(cr: &cairo::Context, name: &str, size: f64, dev: f64, ox: f64, oy: f64) -> bool {
    let s = size / 16.;
    let width = (s * dev).round().max(1.);
    let mut p = Pen {
        cr,
        s,
        dev,
        off: if width as i64 % 2 == 1 { 0.5 } else { 0. },
        ox,
        oy,
        flip: false,
    };
    cr.set_line_width(width / dev);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    let name = name.strip_suffix("-symbolic").unwrap_or(name);
    match name {
        "document-new" => p.page(),
        "x-office-document" | "text-x-generic" | "view-paged" => {
            p.page();
            for y in [7.5, 9.5, 11.5] {
                p.line(&[(5.5, y), (10.5, y)]);
            }
        }
        "document-open" => {
            p.poly(&[(1.5, 3.5), (5.5, 3.5), (7.5, 5.5), (14.5, 5.5), (14.5, 13.5), (1.5, 13.5)]);
            p.line(&[(1.5, 7.5), (14.5, 7.5)]);
        }
        "document-save" => {
            p.rect(2.5, 2.5, 11., 11., 1.);
            p.line(&[(5.5, 2.5), (5.5, 5.5), (10.5, 5.5), (10.5, 2.5)]);
            p.rect(4.5, 8.5, 7., 5., 0.);
        }
        "document-save-as" => {
            p.rect(1.5, 1.5, 10., 10., 1.);
            p.line(&[(4.5, 1.5), (4.5, 4.5), (8.5, 4.5), (8.5, 1.5)]);
            p.erase(|p| {
                p.path(&[(7.5, 15.5), (7.5, 12.), (13., 6.5), (16., 9.5), (10.5, 15.5)]);
            });
            p.poly(&[(8.5, 14.5), (8.5, 12.5), (13., 8.), (15., 10.), (10.5, 14.5)]);
        }
        "document-print" => {
            p.line(&[(4.5, 5.5), (4.5, 1.5), (11.5, 1.5), (11.5, 5.5)]);
            p.rect(1.5, 5.5, 13., 6., 1.);
            p.erase(|p| p.rounded(3.5, 8.5, 9., 7., 0.));
            p.rect(4.5, 9.5, 7., 5., 0.);
        }
        "document-print-preview" => {
            p.rect(2.5, 1.5, 9., 12., 0.);
            p.erase(|p| p.circle_path(10.5, 10.5, 4.3));
            p.circle(10.5, 10.5, 2.8);
            p.line(&[(12.5, 12.5), (14.5, 14.5)]);
        }
        "document-page-setup" => {
            p.rect(2.5, 1.5, 11., 13., 0.);
            p.dashed(|p| p.rect(5.5, 4.5, 5., 7., 0.));
        }
        "document-open-recent" => {
            p.circle(8., 8., 6.5);
            p.line(&[(7.5, 4.5), (7.5, 8.5), (10.5, 10.5)]);
        }
        "document-revert" | "edit-undo" => p.undo(),
        "edit-redo" => {
            p.flip = true;
            p.undo();
        }
        "document-edit" => {
            p.poly(&[(2.5, 13.5), (2.5, 11.), (10.5, 3.), (13., 5.5), (5., 13.5)]);
            p.line(&[(9., 4.5), (11.5, 7.)]);
        }
        "marker" => {
            p.poly(&[(5., 9.), (10.5, 3.5), (13.5, 6.5), (8., 12.)]);
            p.poly(&[(5., 9.), (8., 12.), (6., 14.), (2.5, 14.), (3., 11.)]);
        }
        "help-about" | "dialog-information" => {
            p.circle(8., 8., 6.5);
            p.dot(7.5, 5., 0.9);
            p.line(&[(7.5, 7.5), (7.5, 11.5)]);
        }
        "changes-prevent" => {
            p.rect(3.5, 7.5, 9., 7., 1.);
            p.line(&[(5.5, 7.5), (5.5, 4.), (6.5, 2.), (9.5, 2.), (10.5, 4.), (10.5, 7.5)]);
            p.dot(8., 11., 1.);
        }
        "emblem-synchronizing" => {
            // Two arrows that follow each other round.
            p.line(&[(2.5, 7.), (3.5, 4.5), (6., 2.8), (8.5, 2.5), (11., 3.3), (13., 5.5)]);
            p.line(&[(13.5, 2.), (13.5, 5.5), (10., 5.5)]);
            p.line(&[(13.5, 9.), (12.5, 11.5), (10., 13.2), (7.5, 13.5), (5., 12.7), (3., 10.5)]);
            p.line(&[(2.5, 14.), (2.5, 10.5), (6., 10.5)]);
        }
        "window-close" => {
            p.line(&[(3.5, 3.5), (12.5, 12.5)]);
            p.line(&[(12.5, 3.5), (3.5, 12.5)]);
        }
        "edit-cut" => {
            p.circle(4.5, 11.5, 2.3);
            p.circle(11.5, 11.5, 2.3);
            p.line(&[(5.8, 9.6), (11.5, 1.5)]);
            p.line(&[(10.2, 9.6), (4.5, 1.5)]);
        }
        "edit-copy" => {
            p.line(&[(5.5, 4.5), (5.5, 1.5), (13.5, 1.5), (13.5, 10.5), (10.5, 10.5)]);
            p.rect(2.5, 4.5, 8., 10., 1.);
        }
        "edit-paste" => {
            p.rect(2.5, 2.5, 11., 12., 1.);
            p.erase(|p| p.rounded(4.5, 0.5, 7., 4., 0.));
            p.rect(5.5, 1.5, 5., 2., 0.8);
        }
        "edit-find" => p.magnifier(6.5, 6.5, 4.5),
        "edit-find-replace" => {
            p.line(&[(2.5, 5.5), (13.5, 5.5)]);
            p.line(&[(10.5, 2.5), (13.5, 5.5), (10.5, 8.5)]);
            p.line(&[(13.5, 10.5), (2.5, 10.5)]);
            p.line(&[(5.5, 7.5), (2.5, 10.5), (5.5, 13.5)]);
        }
        "edit-select-all" => {
            p.dashed(|p| p.rect(1.5, 1.5, 13., 13., 0.));
            p.fill(4.5, 4.5, 7., 7.);
        }
        "edit-delete" => {
            p.line(&[(2., 3.5), (14., 3.5)]);
            p.line(&[(6., 3.5), (6., 1.5), (10., 1.5), (10., 3.5)]);
            p.line(&[(3.5, 3.5), (4.5, 14.5), (11.5, 14.5), (12.5, 3.5)]);
            p.line(&[(6.5, 6.5), (6.5, 11.5)]);
            p.line(&[(9.5, 6.5), (9.5, 11.5)]);
        }
        "edit-clear" | "edit-clear-all" => {
            p.poly(&[(1.5, 10.), (8.5, 3.), (14., 8.5), (8., 14.5), (6., 14.5)]);
            p.line(&[(5., 6.5), (10.5, 12.)]);
            p.line(&[(8., 14.5), (14.5, 14.5)]);
        }
        "text-add" => {
            p.line(&[(2.5, 4.5), (2.5, 2.5), (11.5, 2.5), (11.5, 4.5)]);
            p.line(&[(7., 2.5), (7., 13.5)]);
            p.line(&[(5., 13.5), (9., 13.5)]);
            p.line(&[(12.5, 9.5), (12.5, 14.5)]);
            p.line(&[(10., 12.), (15., 12.)]);
        }
        "text-edit" => {
            p.line(&[(6.5, 4.5), (1.5, 4.5), (1.5, 11.5), (6.5, 11.5)]);
            p.line(&[(11.5, 4.5), (14.5, 4.5), (14.5, 11.5), (11.5, 11.5)]);
            p.line(&[(9., 2.5), (9., 13.5)]);
            p.line(&[(7.5, 1.5), (9., 2.5), (10.5, 1.5)]);
            p.line(&[(7.5, 14.5), (9., 13.5), (10.5, 14.5)]);
        }
        "page-left" | "page-right" => {
            // The page, and the way that its top goes.
            p.flip = name == "page-right";
            p.rect(6.5, 6.5, 7., 8., 0.);
            p.line(&[(10.5, 2.5), (5.5, 2.5), (3.5, 4.5), (3.5, 9.)]);
            p.line(&[(1.5, 7.), (3.5, 9.), (5.5, 7.)]);
        }
        "page-up" | "page-down" => {
            let y = |v: f64| if name == "page-up" { v } else { 16. - v };
            p.line(&[(2.5, y(1.5)), (13.5, y(1.5))]);
            p.line(&[(8., y(14.5)), (8., y(4.5))]);
            p.line(&[(4., y(8.5)), (8., y(4.5)), (12., y(8.5))]);
        }
        "go-down" => {
            p.line(&[(8., 2.5), (8., 13.5)]);
            p.line(&[(3.5, 9.), (8., 13.5), (12.5, 9.)]);
        }
        "fit-width" => {
            p.line(&[(1.5, 2.5), (1.5, 13.5)]);
            p.line(&[(14.5, 2.5), (14.5, 13.5)]);
            p.line(&[(4., 8.), (12., 8.)]);
            p.line(&[(6., 6.), (4., 8.), (6., 10.)]);
            p.line(&[(10., 6.), (12., 8.), (10., 10.)]);
        }
        "list-add" => {
            p.line(&[(7.5, 2.5), (7.5, 13.5)]);
            p.line(&[(2., 7.5), (13., 7.5)]);
        }
        "zoom-in" | "zoom-out" | "zoom-original" => {
            p.magnifier(6.5, 6.5, 5.);
            match name {
                "zoom-in" => {
                    p.line(&[(4., 6.5), (9., 6.5)]);
                    p.line(&[(6.5, 4.), (6.5, 9.)]);
                }
                "zoom-out" => p.line(&[(4., 6.5), (9., 6.5)]),
                _ => {
                    p.line(&[(4.5, 5.5), (8.5, 5.5)]);
                    p.line(&[(4.5, 7.5), (8.5, 7.5)]);
                }
            }
        }
        "zoom-fit-best" => {
            p.line(&[(1.5, 5.5), (1.5, 1.5), (5.5, 1.5)]);
            p.line(&[(10.5, 1.5), (14.5, 1.5), (14.5, 5.5)]);
            p.line(&[(14.5, 10.5), (14.5, 14.5), (10.5, 14.5)]);
            p.line(&[(5.5, 14.5), (1.5, 14.5), (1.5, 10.5)]);
        }
        "view-continuous" => {
            p.rect(3.5, 1.5, 9., 5., 0.);
            p.rect(3.5, 9.5, 9., 5., 0.);
        }
        "view-tabs" => {
            p.rect(1.5, 5.5, 13., 9., 0.);
            p.line(&[(1.5, 5.5), (1.5, 2.5), (6.5, 2.5), (6.5, 5.5)]);
            p.line(&[(7.5, 5.5), (7.5, 3.5), (11.5, 3.5), (11.5, 5.5)]);
        }
        "view-dual" => {
            p.rect(1.5, 2.5, 6., 11., 0.);
            p.rect(8.5, 2.5, 6., 11., 0.);
        }
        "weather-clear-night" => {
            let (w, h) = (16. * s + ox * 2., 16. * s + oy * 2.);
            cr.save().ok();
            cr.rectangle(-1., -1., w + 2., h + 2.);
            p.circle_path(11., 5., 5.);
            cr.set_fill_rule(cairo::FillRule::EvenOdd);
            cr.clip();
            p.circle(7.5, 8.5, 6.);
            cr.restore().ok();
            cr.save().ok();
            p.circle_path(7.5, 8.5, 6.);
            cr.clip();
            p.circle(11., 5., 5.);
            cr.restore().ok();
        }
        "view-reveal" => {
            let c = |x: f64, y: f64| (p.x(x), p.y(y));
            let (a, b, m) = (c(1.5, 8.), c(14.5, 8.), [c(4., 3.5), c(12., 3.5), c(12., 12.5), c(4., 12.5)]);
            cr.move_to(a.0, a.1);
            cr.curve_to(m[0].0, m[0].1, m[1].0, m[1].1, b.0, b.1);
            cr.curve_to(m[2].0, m[2].1, m[3].0, m[3].1, a.0, a.1);
            cr.close_path();
            let _ = cr.stroke();
            p.circle(8., 8., 2.2);
        }
        "view-list-bullet" => {
            for y in [3.5, 7.5, 11.5] {
                p.dot(2.5, y, 1.1);
                p.line(&[(5.5, y), (14.5, y)]);
            }
        }
        "format-justify-left" => p.lines(&[(1.5, 14.5), (1.5, 10.5), (1.5, 14.5), (1.5, 10.5)]),
        "format-justify-center" => p.lines(&[(1.5, 14.5), (4.5, 11.5), (1.5, 14.5), (4.5, 11.5)]),
        "format-justify-right" => p.lines(&[(1.5, 14.5), (5.5, 14.5), (1.5, 14.5), (5.5, 14.5)]),
        "format-justify-fill" => p.lines(&[(1.5, 14.5), (1.5, 14.5), (1.5, 14.5), (1.5, 9.5)]),
        "format-line-spacing" => {
            for y in [3.5, 7.5, 11.5] {
                p.line(&[(7.5, y), (14.5, y)]);
            }
            p.line(&[(3.5, 2.), (3.5, 14.)]);
            p.line(&[(1.5, 4.), (3.5, 2.), (5.5, 4.)]);
            p.line(&[(1.5, 12.), (3.5, 14.), (5.5, 12.)]);
        }
        "format-text-rich" | "font-select" => {
            p.line(&[(2.5, 14.), (8., 2.), (13.5, 14.)]);
            p.line(&[(4.5, 9.5), (11.5, 9.5)]);
        }
        "color-select" => {
            p.line(&[(4., 11.), (8., 2.), (12., 11.)]);
            p.line(&[(5.5, 7.5), (10.5, 7.5)]);
            p.fill(2., 13., 12., 2.);
        }
        "insert-image" => {
            p.rect(1.5, 2.5, 13., 11., 1.);
            p.line(&[(1.5, 11.5), (5.5, 7.5), (8.5, 10.5), (10.5, 8.5), (14.5, 12.5)]);
            p.circle(10.5, 5.5, 1.3);
        }
        "insert-link" => {
            p.rect(1.5, 5.5, 8., 5., 2.5);
            p.rect(6.5, 5.5, 8., 5., 2.5);
        }
        "x-office-calendar" => {
            p.rect(1.5, 2.5, 13., 12., 1.);
            p.line(&[(1.5, 5.5), (14.5, 5.5)]);
            p.line(&[(4.5, 1.), (4.5, 3.5)]);
            p.line(&[(11.5, 1.), (11.5, 3.5)]);
            for (x, y) in [(4.5, 8.5), (7.5, 8.5), (10.5, 8.5), (4.5, 11.5), (7.5, 11.5)] {
                p.dot(x, y, 0.8);
            }
        }
        "package-x-generic" => {
            p.poly(&[(8., 1.5), (14., 4.5), (14., 11.5), (8., 14.5), (2., 11.5), (2., 4.5)]);
            p.line(&[(2., 4.5), (8., 7.5), (14., 4.5)]);
            p.line(&[(8., 7.5), (8., 14.5)]);
        }
        "object-flip-horizontal" => {
            p.poly(&[(6.5, 3.), (6.5, 13.), (1.5, 13.)]);
            p.poly(&[(9.5, 3.), (9.5, 13.), (14.5, 13.)]);
        }
        "go-previous" => p.line(&[(10., 3.), (5., 8.), (10., 13.)]),
        "go-next" => p.line(&[(6., 3.), (11., 8.), (6., 13.)]),
        "pan-down" => p.line(&[(4., 6.), (8., 10.), (12., 6.)]),
        "pan-up" => p.line(&[(4., 10.), (8., 6.), (12., 10.)]),
        "pan-end" => p.line(&[(6., 4.), (10., 8.), (6., 12.)]),
        "view-sidebar" => {
            p.rect(1.5, 2.5, 13., 11., 0.);
            p.line(&[(5.5, 2.5), (5.5, 13.5)]);
        }
        _ => return false,
    }
    true
}
