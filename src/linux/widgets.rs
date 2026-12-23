//! GTK subclasses used by the editor: a text view that draws list markers
//! and paragraph rules, and a paintable that shows an embedded picture at its
//! document size.
use crate::layout;
use gtk::{gdk, glib, prelude::*, subclass::prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type Hook = Box<dyn Fn(&gtk::Snapshot)>;
type Resize = Box<dyn Fn(i32)>;

mod view {
    use super::*;
    #[derive(Default)]
    pub struct View {
        pub hook: RefCell<Option<Hook>>,
        pub resized: RefCell<Option<Resize>>,
        pub grew: RefCell<Option<Box<dyn Fn()>>>,
        pub width: Cell<i32>,
        pub height: Cell<i32>,
        pub fit: Cell<bool>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for View {
        const NAME: &'static str = "WordpadTextView";
        type Type = super::View;
        type ParentType = gtk::TextView;
    }
    impl ObjectImpl for View {}
    impl WidgetImpl for View {
        // GTK adds the natural height of anchored widgets, measured from a
        // position that can be stale, to the height of a text view. A table
        // cell reports the height of its text instead, which includes them.
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let parent = self.parent_measure(orientation, for_size);
            if orientation != gtk::Orientation::Vertical || !self.fit.get() {
                return parent;
            }
            let view = self.obj();
            let view: &gtk::TextView = view.upcast_ref();
            let end = view.buffer().end_iter();
            let (y, h) = view.line_yrange(&end);
            let height = y + h + view.top_margin() + view.bottom_margin();
            if h <= 0 {
                return parent;
            }
            (height.min(parent.0), height.min(parent.1), -1, -1)
        }
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            if self.width.replace(width) != width {
                if let Some(f) = self.resized.borrow().as_ref() {
                    f(width)
                }
            }
            if self.height.replace(height) != height {
                if let Some(f) = self.grew.borrow().as_ref() {
                    f()
                }
            }
        }
    }
    impl TextViewImpl for View {
        fn snapshot_layer(&self, layer: gtk::TextViewLayer, snapshot: gtk::Snapshot) {
            self.parent_snapshot_layer(layer, snapshot.clone());
            if layer == gtk::TextViewLayer::AboveText {
                if let Some(f) = self.hook.borrow().as_ref() {
                    f(&snapshot)
                }
            }
        }
    }
}
glib::wrapper! {
    pub struct View(ObjectSubclass<view::View>)
        @extends gtk::TextView, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}
impl View {
    pub fn new(buffer: &gtk::TextBuffer) -> Self {
        glib::Object::builder().property("buffer", buffer).build()
    }
    pub fn set_hook(&self, f: impl Fn(&gtk::Snapshot) + 'static) {
        self.imp().hook.replace(Some(Box::new(f)));
    }
    pub fn set_resized(&self, f: impl Fn(i32) + 'static) {
        self.imp().resized.replace(Some(Box::new(f)));
    }
    /// Report the height of the text rather than of the widest child.
    pub fn set_fit(&self, on: bool) {
        self.imp().fit.set(on);
    }
    /// Run `f` after the view's allocated height changes.
    pub fn set_height_changed(&self, f: impl Fn() + 'static) {
        self.imp().grew.replace(Some(Box::new(f)));
    }
}

mod picture {
    use super::*;
    #[derive(Default)]
    pub struct Picture {
        pub texture: RefCell<Option<gdk::Texture>>,
        pub picture: RefCell<Option<layout::Picture>>,
        pub zoom: RefCell<Option<Rc<Cell<f64>>>>,
        /// The editor's text width, in pixels.
        pub line: RefCell<Option<Rc<Cell<i32>>>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Picture {
        const NAME: &'static str = "WordpadPicture";
        type Type = super::Picture;
        type Interfaces = (gdk::Paintable,);
    }
    impl ObjectImpl for Picture {}
    impl Picture {
        fn size(&self) -> (f64, f64) {
            let zoom = self.zoom.borrow().as_ref().map_or(1., |z| z.get());
            let (w, h) = self
                .picture
                .borrow()
                .as_ref()
                .map_or((300, 300), |p| p.display_size());
            (w as f64 / 15. * zoom, h as f64 / 15. * zoom)
        }
        /// The width the picture takes in the line: all of it for a picture
        /// on the right, which then draws at the right end.
        fn span(&self) -> f64 {
            let w = self.size().0;
            let right = self.picture.borrow().as_ref().is_some_and(|p| p.right);
            let line = self.line.borrow().as_ref().map_or(0, |l| l.get()) as f64;
            if right && line - 4. > w {
                line - 4.
            } else {
                w
            }
        }
    }
    impl Picture {
        /// A picture placed freely is shown over the page, not in the text:
        /// in the text it is a placeholder that takes no room.
        pub(super) fn placed(&self) -> bool {
            self.picture.borrow().as_ref().is_some_and(|p| p.at.is_some())
        }
    }
    impl PaintableImpl for Picture {
        fn intrinsic_width(&self) -> i32 {
            if self.placed() {
                return 1;
            }
            self.span().round().max(1.) as i32
        }
        fn intrinsic_height(&self) -> i32 {
            if self.placed() {
                return 1;
            }
            self.size().1.round().max(1.) as i32
        }
        fn intrinsic_aspect_ratio(&self) -> f64 {
            if self.placed() {
                return 1.;
            }
            self.span() / self.size().1.max(1.)
        }
        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            if self.placed() {
                return;
            }
            if let Some(t) = self.texture.borrow().as_ref() {
                // A picture on the right fills the end of its span.
                let (w, h) = self.size();
                let span = self.span();
                if span > w + 0.5 {
                    let scale = width / span.max(1.);
                    let (pw, ph) = (w * scale, (h * scale).min(height));
                    snapshot.save();
                    snapshot.translate(&gtk::graphene::Point::new((width - pw) as f32, 0.));
                    t.snapshot(snapshot, pw, ph);
                    snapshot.restore();
                } else {
                    t.snapshot(snapshot, width, height);
                }
            }
        }
    }
}
glib::wrapper! {
    pub struct Picture(ObjectSubclass<picture::Picture>) @implements gdk::Paintable;
}
impl Picture {
    /// A picture whose size follows the editor zoom. Returns None when the
    /// data cannot be decoded.
    pub fn new(p: &layout::Picture, zoom: Rc<Cell<f64>>, line: Rc<Cell<i32>>) -> Option<Self> {
        let pixbuf = super::canvas::decode(&p.data).ok()?;
        #[allow(deprecated)]
        let texture = gdk::Texture::for_pixbuf(&pixbuf);
        let obj: Self = glib::Object::new();
        obj.imp().texture.replace(Some(texture));
        obj.imp().picture.replace(Some(p.clone()));
        obj.imp().zoom.replace(Some(zoom));
        obj.imp().line.replace(Some(line));
        Some(obj)
    }
    pub fn picture(&self) -> Option<layout::Picture> {
        self.imp().picture.borrow().clone()
    }
    pub fn texture(&self) -> Option<gdk::Texture> {
        self.imp().texture.borrow().clone()
    }
    /// The picture as shown on the page: dark mode shows dark ink lighter.
    pub fn shown(&self, dark: bool) -> Option<gdk::Texture> {
        let data = self.imp().picture.borrow().as_ref()?.data.clone();
        let shown = crate::ink::for_dark(&data);
        if !dark || std::sync::Arc::ptr_eq(&shown, &data) {
            return self.texture();
        }
        #[allow(deprecated)]
        super::canvas::decode(&shown).ok().map(|p| gdk::Texture::for_pixbuf(&p))
    }
    /// Whether the picture is placed freely on the page.
    pub fn placed(&self) -> bool {
        self.imp().placed()
    }
    pub fn set_picture(&self, p: layout::Picture) {
        self.imp().picture.replace(Some(p));
        self.invalidate_size();
    }
}
