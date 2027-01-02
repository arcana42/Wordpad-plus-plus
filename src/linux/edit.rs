//! Rich text editing on a GtkTextBuffer.
//!
//! Every character carries exactly one font tag (`f…`), and every paragraph,
//! including its line end, carries one layout tag (`p…`). Paragraphs with
//! layout objects from the source document also carry a slot tag (`s…`), so
//! pictures, positioning hints and page settings follow their paragraph
//! through edits. Pictures are paintables and tables are child widgets that
//! contain one editor per cell. GTK's own undo does not track tags, so the
//! editor keeps its own history of insertions, deletions and tag changes.
#[path = "edit/floats.rs"]
mod floats;
#[path = "edit/areas.rs"]
mod areas;

use crate::linux::widgets::{self, Picture, View};
use crate::{
    files::{Content, Result},
    layout::{self, Extra},
    odt::{Block, Font, Layout, Leading, Paragraph, TabAlign, Table},
};
use gtk::{gdk, glib, pango, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
    time::Instant,
};

pub const BOLD: u32 = 1;
pub const ITALIC: u32 = 2;
pub const UNDERLINE: u32 = 4;
pub const STRIKE: u32 = 8;
pub const SUBSCRIPT: u32 = 0x10000;
pub const SUPERSCRIPT: u32 = 0x20000;
const OBJECT: char = '\u{fffc}';
const BREAK: char = '\u{2028}';
pub const LINK_COLOR: u32 = 0x1254b8;
/// Side margin of the page text, in pixels.
const MARGIN: i32 = 22;

type ContextMenu = Rc<dyn Fn(&Editor, f64, f64)>;
thread_local! {
    static CONTEXT: RefCell<Option<ContextMenu>> = const { RefCell::new(None) };
}
/// Show `f` when the document or a table cell is right-clicked.
pub fn set_context_menu(f: impl Fn(&Editor, f64, f64) + 'static) {
    CONTEXT.with(|c| c.replace(Some(Rc::new(f))));
}

fn px(twips: i32, zoom: f64) -> i32 {
    (twips as f64 / 15. * zoom).round() as i32
}
fn rgba(rgb: u32) -> gdk::RGBA {
    gdk::RGBA::new(
        (rgb >> 16 & 255) as f32 / 255.,
        (rgb >> 8 & 255) as f32 / 255.,
        (rgb & 255) as f32 / 255.,
        1.,
    )
}
/// A lighter version of a dark color, for the dark page.
fn lighten(rgb: u32) -> u32 {
    let ch = |v: u32| v >> 16 & 255;
    let (r, g, b) = (ch(rgb), ch(rgb << 8), ch(rgb << 16));
    let luma = (299 * r + 587 * g + 114 * b) / 1000;
    if luma >= 140 {
        return rgb;
    }
    let up = |v: u32| v + (255 - v) * 11 / 20;
    up(r) << 16 | up(g) << 8 | up(b)
}
/// Soft line breaks are U+2028 in the buffer and U+000B in documents.
fn to_buffer(s: &str) -> String {
    s.chars()
        .filter(|&c| c != OBJECT && c != '\r')
        .map(|c| match c {
            '\n' | '\u{b}' => BREAK,
            c => c,
        })
        .collect()
}
fn from_buffer(s: &str) -> String {
    s.chars()
        .map(|c| if c == BREAK { '\u{b}' } else { c })
        .collect()
}

/// Exclusive tag classes, identified by the first letter of the tag name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Font,
    Para,
    Slot,
}
fn class(tag: &gtk::TextTag) -> Option<(Class, usize)> {
    let name = tag.name()?;
    let (head, tail) = name.split_at(1);
    let id = tail.parse().ok()?;
    Some((
        match head {
            "f" => Class::Font,
            "p" => Class::Para,
            "s" => Class::Slot,
            _ => return None,
        },
        id,
    ))
}

#[derive(Clone)]
struct Slot {
    extra: Extra,
    len: usize,
}

/// A way through the text from its start to its end, with the tags where it is.
/// GTK looks for the next change of tags as far as there is one, which can be
/// the whole rest of the document, so that isn't done for each line.
#[derive(Default)]
struct Walk {
    from: i32,
    /// Where the tags are others, if that was looked up.
    until: Option<i32>,
    tags: Vec<gtk::TextTag>,
}
impl Walk {
    /// The tags at `it`, and where they end.
    fn at(&mut self, e: &Editor, it: &gtk::TextIter) -> (&[gtk::TextTag], i32) {
        let at = it.offset();
        let until = match self.until {
            Some(until) if (self.from..until).contains(&at) => until,
            _ => {
                let mut next = *it;
                let until = if next.forward_to_tag_toggle(None::<&gtk::TextTag>) { next.offset() } else { i32::MAX };
                *self = Walk { from: at, until: Some(until), tags: e.exclusive(it) };
                until
            }
        };
        (&self.tags, until)
    }
    fn tag(&mut self, e: &Editor, it: &gtk::TextIter, c: Class) -> Option<gtk::TextTag> {
        self.at(e, it).0.iter().find(|t| class(t).is_some_and(|v| v.0 == c)).cloned()
    }
}
/// Goes to where the tags are others, or not further than `end`.
fn next_toggle(it: &mut gtk::TextIter, end: i32) -> bool {
    if end - it.offset() > 200 {
        return it.forward_to_tag_toggle(None::<&gtk::TextTag>);
    }
    while it.offset() < end {
        if !it.forward_char() {
            return false;
        }
        if it.toggles_tag(None::<&gtk::TextTag>) {
            return true;
        }
    }
    true
}

/// Tags of the exclusive classes on a stretch of characters.
type Runs = Vec<(i32, Vec<gtk::TextTag>)>;

#[derive(Clone)]
enum Piece {
    Text(String, Vec<gtk::TextTag>),
    Picture(layout::Picture, Vec<gtk::TextTag>),
    Table(Table, bool, Vec<gtk::TextTag>),
}

enum Op {
    Insert { at: i32, len: i32 },
    Delete { at: i32, pieces: Vec<Piece> },
    Retag { at: i32, runs: Runs },
    Table { at: i32, table: Table },
}
#[derive(Default)]
struct Step {
    ops: Vec<Op>,
    typing: Option<i32>,
    time: Option<Instant>,
}
#[derive(Default)]
struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    open: Option<Step>,
}

/// Document-level layout kept outside the paragraphs while editing.
#[derive(Default, Clone)]
pub struct Meta {
    pub paper: Option<layout::Paper>,
    pub margins: Option<std::sync::Arc<crate::margins::Parts>>,
    pub columns: Option<layout::Columns>,
}

pub struct TableBox {
    pub root: widgets::Table,
    anchor: gtk::TextChildAnchor,
    rows: RefCell<Vec<Vec<Editor>>>,
    widths: RefCell<Vec<usize>>,
    paragraph: bool,
}

pub struct Inner {
    pub view: View,
    pub buffer: gtk::TextBuffer,
    cell: bool,
    fonts: RefCell<(Vec<(Font, gtk::TextTag)>, HashMap<Font, usize>)>,
    layouts: RefCell<(Vec<(Layout, gtk::TextTag)>, HashMap<Layout, usize>)>,
    slots: RefCell<Vec<(Slot, gtk::TextTag)>>,
    tail: RefCell<(Font, Layout)>,
    pending: RefCell<Option<Font>>,
    history: RefCell<History>,
    record: Cell<u32>,
    autotag: Cell<u32>,
    in_tag: Cell<bool>,
    inserting: Cell<bool>,
    depth: Cell<u32>,
    touched: Cell<Option<(i32, i32)>>,
    zoom: Rc<Cell<f64>>,
    dark: Rc<Cell<bool>>,
    /// The width of the text, in pixels; pictures on the right use it.
    width: Rc<Cell<i32>>,
    /// The page of a notebook, where tags can be clicked.
    notes: Rc<Cell<bool>>,
    numbering: RefCell<Option<Rc<HashMap<i32, String>>>>,
    tables: RefCell<Vec<Rc<TableBox>>>,
    changed: RefCell<Vec<Box<dyn Fn()>>>,
    moved: RefCell<Vec<Box<dyn Fn()>>>,
    moving: Cell<bool>,
    focus: Rc<RefCell<Weak<Inner>>>,
    tab: RefCell<Option<Box<dyn Fn(bool) -> bool>>>,
    pub meta: RefCell<Meta>,
    /// Format of text just deleted, for text typed over a selection.
    replaced: RefCell<Option<(i32, Font, Option<gtk::TextTag>, Option<gtk::TextTag>)>>,
    /// Page margins of the view, in pixels. Paragraph indents add to them.
    base: i32,
    /// Pictures can be placed anywhere on the page (OneNote pages).
    free: Cell<bool>,
    /// Pictures placed freely, shown over the page.
    floats: RefCell<Vec<floats::Float>>,
    areas: RefCell<Vec<areas::Area>>,
    float_pending: Cell<bool>,
    /// A picture being dragged out of the text, and the faint copy shown.
    drag: RefCell<Option<floats::Drag>>,
    ghost: RefCell<Option<gtk::Picture>>,
    /// The corner that resizes the chosen placed picture.
    handle: RefCell<Option<gtk::Box>>,
    /// The placed picture selected, apart from the text selection.
    chosen: RefCell<Option<Picture>>,
}

#[derive(Clone)]
pub struct Editor(Rc<Inner>);
impl std::ops::Deref for Editor {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
impl PartialEq for Editor {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// A captured part of a document: a paragraph or a table.
pub enum Item {
    Para(Paragraph),
    Table(Table),
}

/// The font chosen last, which new documents and plain text start in.
pub fn default_font() -> Font {
    let p = crate::prefs::get();
    Font {
        face: p.face,
        size: p.size,
        ..Font::default()
    }
}
impl Editor {
    /// Create an editor for a whole document.
    pub fn new(content: Content) -> Result<Self> {
        let e = Self::build(false, Rc::new(Cell::new(1.)), Rc::default(), Rc::default(), Rc::default());
        e.focus.replace(Rc::downgrade(&e.0));
        let doc = match content {
            Content::Document(doc) => doc,
            // Plain text and new documents use the remembered font. Empty
            // lines get an empty run so their paragraph marks use it too.
            Content::Plain(text) => {
                let font = default_font();
                text.split('\n')
                    .map(|line| {
                        let mut p = Paragraph::default();
                        p.runs
                            .push((font.clone(), line.trim_end_matches('\r').into()));
                        Block::Para(p)
                    })
                    .collect()
            }
            Content::Rich(bytes) => crate::linux::rtf::decode(&bytes)?,
        };
        e.install(doc)?;
        Ok(e)
    }
    fn cell(owner: &Editor, paragraphs: &[Paragraph]) -> Self {
        let e = Self::build(
            true,
            owner.zoom.clone(),
            owner.dark.clone(),
            owner.focus.clone(),
            owner.notes.clone(),
        );
        let items: Vec<Item> = paragraphs.iter().cloned().map(Item::Para).collect();
        let mut it = e.buffer.start_iter();
        e.quietly(|| e.insert_items(&mut it, &items, false));
        e
    }
    fn build(
        cell: bool,
        zoom: Rc<Cell<f64>>,
        dark: Rc<Cell<bool>>,
        focus: Rc<RefCell<Weak<Inner>>>,
        notes: Rc<Cell<bool>>,
    ) -> Self {
        let buffer = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
        buffer.set_enable_undo(false);
        let view = View::new(&buffer);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        if cell {
            view.set_left_margin(5);
            view.set_right_margin(5);
            view.set_top_margin(3);
            view.set_bottom_margin(3);
            view.add_css_class("wordpad-cell");
            view.set_fit(true);
        } else {
            // Rich Edit sits 18 pixels inside the page with a small inset.
            view.set_left_margin(MARGIN);
            view.set_right_margin(MARGIN);
            view.set_top_margin(14);
            view.set_bottom_margin(24);
            view.add_css_class("wordpad-page");
        }
        let e = Editor(Rc::new(Inner {
            view,
            buffer,
            cell,
            fonts: RefCell::default(),
            layouts: RefCell::default(),
            slots: RefCell::default(),
            tail: RefCell::new((Font::default(), Layout::default())),
            pending: RefCell::default(),
            history: RefCell::default(),
            record: Cell::new(0),
            autotag: Cell::new(0),
            in_tag: Cell::new(false),
            inserting: Cell::new(false),
            depth: Cell::new(0),
            touched: Cell::new(None),
            zoom,
            dark,
            width: Rc::new(Cell::new(600)),
            notes,
            numbering: RefCell::default(),
            tables: RefCell::default(),
            changed: RefCell::default(),
            moved: RefCell::default(),
            moving: Cell::new(false),
            focus,
            tab: RefCell::default(),
            meta: RefCell::default(),
            replaced: RefCell::default(),
            base: if cell { 5 } else { MARGIN },
            free: Cell::new(false),
            floats: RefCell::default(),
            areas: RefCell::default(),
            float_pending: Cell::new(false),
            drag: RefCell::default(),
            ghost: RefCell::default(),
            handle: RefCell::default(),
            chosen: RefCell::default(),
        }));
        e.connect();
        e
    }
    fn weak(&self) -> Weak<Inner> {
        Rc::downgrade(&self.0)
    }
    fn up(w: &Weak<Inner>) -> Option<Editor> {
        w.upgrade().map(Editor)
    }

    // ----- tags -------------------------------------------------------------

    fn font_tag(&self, f: &Font) -> gtk::TextTag {
        let mut fonts = self.fonts.borrow_mut();
        if let Some(&i) = fonts.1.get(f) {
            return fonts.0[i].1.clone();
        }
        let i = fonts.0.len();
        let tag = gtk::TextTag::new(Some(&format!("f{i}")));
        self.style_font(&tag, f);
        self.buffer.tag_table().add(&tag);
        fonts.0.push((f.clone(), tag.clone()));
        fonts.1.insert(f.clone(), i);
        tag
    }
    fn style_font(&self, tag: &gtk::TextTag, f: &Font) {
        let zoom = self.zoom.get();
        tag.set_family(Some(&crate::linux::canvas::family(&f.face)));
        let size = f.size.clamp(20, 32760) as f64 / 20. * zoom;
        let script = f.effects & (SUBSCRIPT | SUPERSCRIPT) != 0;
        tag.set_size_points(if script { size * 0.65 } else { size });
        tag.set_rise(if f.effects & SUPERSCRIPT != 0 {
            (size * 0.35 * pango::SCALE as f64) as i32
        } else if f.effects & SUBSCRIPT != 0 {
            -(size * 0.15 * pango::SCALE as f64) as i32
        } else {
            0
        });
        tag.set_weight(if f.effects & BOLD != 0 { 700 } else { 400 });
        tag.set_style(if f.effects & ITALIC != 0 {
            pango::Style::Italic
        } else {
            pango::Style::Normal
        });
        tag.set_underline(if f.effects & UNDERLINE != 0 || f.link.is_some() {
            pango::Underline::Single
        } else {
            pango::Underline::None
        });
        tag.set_strikethrough(f.effects & STRIKE != 0);
        let dark = self.dark.get();
        match f.color.or(f.link.as_ref().map(|_| LINK_COLOR)) {
            // Dark mode shows dark ink lighter, for contrast on the dark page.
            Some(c) if dark => tag.set_foreground_rgba(Some(&rgba(lighten(c)))),
            Some(c) => tag.set_foreground_rgba(Some(&rgba(c))),
            // Automatic text on a highlight stays dark in dark mode.
            None if dark && f.back.is_some() => tag.set_foreground_rgba(Some(&rgba(0x172335))),
            None => tag.set_property("foreground-set", false),
        }
        match f.back {
            Some(c) => tag.set_background_rgba(Some(&rgba(c))),
            None => tag.set_property("background-set", false),
        }
    }
    fn layout_tag(&self, l: &Layout) -> gtk::TextTag {
        let mut layouts = self.layouts.borrow_mut();
        if let Some(&i) = layouts.1.get(l) {
            return layouts.0[i].1.clone();
        }
        let i = layouts.0.len();
        let tag = gtk::TextTag::new(Some(&format!("p{i}")));
        self.style_layout(&tag, l);
        self.buffer.tag_table().add(&tag);
        // Paragraph tags rank below font tags; they set no character style.
        tag.set_priority(0);
        layouts.0.push((l.clone(), tag.clone()));
        layouts.1.insert(l.clone(), i);
        tag
    }
    fn style_layout(&self, tag: &gtk::TextTag, l: &Layout) {
        let z = self.zoom.get();
        tag.set_justification(match l.align {
            2 => gtk::Justification::Right,
            3 => gtk::Justification::Center,
            4 => gtk::Justification::Fill,
            _ => gtk::Justification::Left,
        });
        // Lists draw their marker in the hanging indent.
        let first = if l.list != 0 && l.first < 0 {
            0
        } else {
            l.first
        };
        let left = if l.list != 0 && l.first >= 0 && l.left + l.first < 360 {
            360 - l.first
        } else {
            l.left
        };
        tag.set_left_margin(self.base + px(left.max(0), z));
        tag.set_right_margin(self.base + px(l.right.max(0), z));
        tag.set_indent(px(first, z));
        tag.set_pixels_above_lines(px(l.before.clamp(0, 31680), z));
        tag.set_pixels_below_lines(
            px(l.after.clamp(0, 31680), z) + if l.rule & 2 != 0 { 4 } else { 0 },
        );
        let height = match l.leading {
            Leading::Single => 1.,
            Leading::Multiple(n) => (n as f32 / 240.).clamp(0.5, 5.),
            Leading::Exact(t) => (t as f32 / 280.).clamp(0.5, 5.),
            Leading::Minimum(t) => (t as f32 / 280.).clamp(1., 5.),
        };
        tag.set_line_height(height);
        if l.tabs.is_empty() {
            tag.set_property("tabs-set", false);
        } else {
            let mut tabs = pango::TabArray::new(l.tabs.len() as i32, true);
            for (i, t) in l.tabs.iter().enumerate() {
                tabs.set_tab(
                    i as i32,
                    match t.align {
                        TabAlign::Left => pango::TabAlign::Left,
                        TabAlign::Right => pango::TabAlign::Right,
                        TabAlign::Center => pango::TabAlign::Center,
                        TabAlign::Decimal => pango::TabAlign::Decimal,
                    },
                    px(t.position, z),
                );
            }
            tag.set_tabs(Some(&tabs));
        }
        match l.cell_fill {
            Some(c) => tag.set_paragraph_background_rgba(Some(&rgba(c))),
            None => tag.set_property("paragraph-background-set", false),
        }
    }
    fn slot_tag(&self, extra: Extra, len: usize) -> gtk::TextTag {
        let mut slots = self.slots.borrow_mut();
        let tag = gtk::TextTag::new(Some(&format!("s{}", slots.len())));
        self.buffer.tag_table().add(&tag);
        tag.set_priority(0);
        slots.push((Slot { extra, len }, tag.clone()));
        tag
    }
    fn font_of(&self, tag: &gtk::TextTag) -> Option<Font> {
        match class(tag)? {
            (Class::Font, i) => self.fonts.borrow().0.get(i).map(|v| v.0.clone()),
            _ => None,
        }
    }
    fn layout_of(&self, tag: &gtk::TextTag) -> Option<Layout> {
        match class(tag)? {
            (Class::Para, i) => self.layouts.borrow().0.get(i).map(|v| v.0.clone()),
            _ => None,
        }
    }
    fn tag_at(&self, it: &gtk::TextIter, c: Class) -> Option<gtk::TextTag> {
        it.tags()
            .into_iter()
            .find(|t| class(t).is_some_and(|v| v.0 == c))
    }
    /// The font of a character. Text not yet given a font (typing, before
    /// its tag is applied) has the default font that it will be given.
    fn font_at(&self, it: &gtk::TextIter) -> Font {
        self.tag_at(it, Class::Font)
            .and_then(|t| self.font_of(&t))
            .unwrap_or_else(default_font)
    }
    fn layout_at_line(&self, line: i32) -> Layout {
        let Some(it) = self.buffer.iter_at_line(line) else {
            return Layout::default();
        };
        if it.is_end() && it.starts_line() && it.ends_line() {
            return self.tail.borrow().1.clone();
        }
        self.tag_at(&it, Class::Para)
            .and_then(|t| self.layout_of(&t))
            .unwrap_or_default()
    }
    fn exclusive(&self, it: &gtk::TextIter) -> Vec<gtk::TextTag> {
        it.tags()
            .into_iter()
            .filter(|t| class(t).is_some())
            .collect()
    }
    fn runs(&self, a: i32, b: i32) -> Runs {
        let mut out: Runs = vec![];
        let mut it = self.buffer.iter_at_offset(a);
        while it.offset() < b {
            let tags = self.exclusive(&it);
            let mut next = it;
            if !next_toggle(&mut next, b) || next.offset() > b {
                next = self.buffer.iter_at_offset(b);
            }
            let len = (next.offset() - it.offset()).max(1);
            match out.last_mut() {
                Some((n, t)) if *t == tags => *n += len,
                _ => out.push((len, tags)),
            }
            it = self.buffer.iter_at_offset(it.offset() + len);
        }
        out
    }
    fn apply_runs(&self, at: i32, runs: &Runs) {
        let total: i32 = runs.iter().map(|r| r.0).sum();
        let a = self.buffer.iter_at_offset(at);
        let b = self.buffer.iter_at_offset(at + total);
        self.strip(&a, &b, None);
        let mut pos = at;
        for (len, tags) in runs {
            let s = self.buffer.iter_at_offset(pos);
            let e = self.buffer.iter_at_offset(pos + len);
            for t in tags {
                self.buffer.apply_tag(t, &s, &e);
            }
            pos += len;
        }
    }
    /// Remove exclusive tags (of one class, or all) from a range.
    fn strip(&self, a: &gtk::TextIter, b: &gtk::TextIter, only: Option<Class>) {
        let mut it = *a;
        let mut seen = vec![];
        while it.offset() < b.offset() {
            for t in self.exclusive(&it) {
                if only.is_none_or(|c| class(&t).is_some_and(|v| v.0 == c)) && !seen.contains(&t) {
                    seen.push(t);
                }
            }
            if !next_toggle(&mut it, b.offset()) {
                break;
            }
        }
        for t in seen {
            self.buffer.remove_tag(&t, a, b);
        }
    }

    // ----- signals ----------------------------------------------------------

    fn connect(&self) {
        let cell = self.cell;
        let b = &self.buffer;
        let w = self.weak();
        b.connect_begin_user_action(move |_| {
            if let Some(e) = Editor::up(&w) {
                if e.depth.get() == 0 {
                    e.history.borrow_mut().open = Some(Step::default());
                    e.touched.set(None);
                }
                e.depth.set(e.depth.get() + 1);
            }
        });
        let w = self.weak();
        b.connect_end_user_action(move |_| {
            if let Some(e) = Editor::up(&w) {
                let d = e.depth.get().saturating_sub(1);
                if d == 0 {
                    e.normalize();
                    e.close_step();
                    e.replaced.take();
                }
                e.depth.set(d);
            }
        });
        let w = self.weak();
        b.connect_insert_text(move |_, _, _| {
            if let Some(e) = Editor::up(&w) {
                e.inserting.set(true);
            }
        });
        let w = self.weak();
        b.connect_closure(
            "insert-text",
            true,
            glib::closure_local!(move |_b: gtk::TextBuffer,
                                       end: gtk::TextIter,
                                       text: &str,
                                       _len: i32| {
                if let Some(e) = Editor::up(&w) {
                    e.inserting.set(false);
                    let n = text.chars().count() as i32;
                    e.inserted(end.offset() - n, n);
                }
            }),
        );
        for signal in ["insert-paintable", "insert-child-anchor"] {
            let w = self.weak();
            b.connect_closure(
                signal,
                true,
                glib::closure_local!(move |_b: gtk::TextBuffer,
                                           end: gtk::TextIter,
                                           _o: glib::Object| {
                    if let Some(e) = Editor::up(&w) {
                        e.inserted(end.offset() - 1, 1);
                    }
                }),
            );
        }
        let w = self.weak();
        b.connect_delete_range(move |_, a, z| {
            if let Some(e) = Editor::up(&w) {
                let (a, z) = (a.offset().min(z.offset()), a.offset().max(z.offset()));
                if e.recording() {
                    let pieces = e.pieces(a, z);
                    e.push(Op::Delete { at: a, pieces });
                }
                // Text typed over a selection takes the format of its first character.
                if a < z && e.autotag.get() == 0 {
                    let first = e.buffer.iter_at_offset(a);
                    let font = e.font_at(&first);
                    let para = e.tag_at(&first, Class::Para);
                    let slot = e.tag_at(&first, Class::Slot);
                    if first.starts_line() && z >= e.buffer.char_count() {
                        let layout = para
                            .as_ref()
                            .and_then(|t| e.layout_of(t))
                            .unwrap_or_default();
                        let mut f = font.clone();
                        f.link = None;
                        f.attachment = None;
                        *e.tail.borrow_mut() = (f, layout);
                    }
                    e.replaced.replace(Some((a, font, para, slot)));
                }
                e.touch(a, a);
                e.numbering.take();
            }
        });
        let w = self.weak();
        b.connect_apply_tag(move |_, tag, a, z| {
            if let Some(e) = Editor::up(&w) {
                e.tag_changed(tag, a.offset(), z.offset(), true);
            }
        });
        let w = self.weak();
        b.connect_remove_tag(move |_, tag, a, z| {
            if let Some(e) = Editor::up(&w) {
                e.tag_changed(tag, a.offset(), z.offset(), false);
            }
        });
        let w = self.weak();
        b.connect_mark_set(move |_, _, mark| {
            if let Some(e) = Editor::up(&w) {
                let name = mark.name();
                if name.as_deref() == Some("insert") && !e.inserting.get() && e.autotag.get() == 0 {
                    e.pending.take();
                }
                if matches!(name.as_deref(), Some("insert" | "selection_bound")) {
                    e.cursor_moved();
                    if !e.floats.borrow().is_empty() {
                        e.schedule_floats();
                    }
                }
            }
        });
        let w = self.weak();
        b.connect_changed(move |_| {
            if let Some(e) = Editor::up(&w) {
                e.notify();
                if e.free.get() || !e.floats.borrow().is_empty() {
                    e.schedule_floats();
                }
            }
        });
        self.connect_areas();
        self.connect_picture_drag();
        let w = self.weak();
        b.connect_modified_changed(move |_| {
            if let Some(e) = Editor::up(&w) {
                e.notify();
            }
        });
        let w = self.weak();
        self.view.set_hook(move |s| {
            if let Some(e) = Editor::up(&w) {
                e.draw(s);
            }
        });
        let w = self.weak();
        self.view.set_resized(move |width| {
            if let Some(e) = Editor::up(&w) {
                if !e.cell {
                    let m = e.view.left_margin() + e.view.right_margin();
                    e.set_width(width - m - 2);
                }
            }
        });
        // Right-click shows the Wordpad++ menu instead of GTK's.
        let menu = gtk::GestureClick::new();
        menu.set_button(3);
        menu.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = self.weak();
        menu.connect_pressed(move |g, _, x, y| {
            let Some(e) = Editor::up(&w) else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            let view: &gtk::TextView = e.view.upcast_ref();
            let (bx, by) =
                view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
            if let Some(it) = view.iter_at_location(bx, by) {
                let (a, b) = e.selection();
                if it.offset() < a || it.offset() > b || a == b {
                    e.buffer.place_cursor(&it);
                }
            }
            e.view.grab_focus();
            if let Some(f) = CONTEXT.with(|c| c.borrow().clone()) {
                f(&e, x, y);
            }
        });
        self.view.add_controller(menu);
        // Ctrl+click opens a link after confirmation; a click can also be on a
        // tag's box or a recording. Before the text gets it, which would
        // move the caret there and take the click.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = self.weak();
        click.connect_pressed(move |g, count, x, y| {
            let Some(e) = Editor::up(&w) else { return };
            let view: &gtk::TextView = e.view.upcast_ref();
            if !g.current_event_state().contains(crate::linux::PRIMARY) {
                if e.click_note(x, y, count) {
                    g.set_state(gtk::EventSequenceState::Claimed);
                }
                return;
            }
            let (bx, by) =
                view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
            if let Some(it) = view.iter_at_location(bx, by) {
                if let Some(url) = e.link_at(&it) {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    crate::linux::window::open_link(view, url);
                }
            }
        });
        self.view.add_controller(click);
        if cell {
            // Clicks in a cell belong to the cell, not to the text around the
            // table. Claiming stops the outer view from moving its own caret.
            let claim = gtk::GestureClick::new();
            claim.connect_pressed(|g, _, _, _| {
                g.set_state(gtk::EventSequenceState::Claimed);
            });
            self.view.add_controller(claim);
        }
        let focus = gtk::EventControllerFocus::new();
        let w = self.weak();
        focus.connect_enter(move |_| {
            if let Some(e) = Editor::up(&w) {
                e.focus.replace(Rc::downgrade(&e.0));
                e.notify();
            }
        });
        self.view.add_controller(focus);
        let keys = gtk::EventControllerKey::new();
        let w = self.weak();
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(e) = Editor::up(&w) else {
                return glib::Propagation::Proceed;
            };
            let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
            let ctrl = state.contains(crate::linux::PRIMARY);
            if e.float_key(key, ctrl) {
                return glib::Propagation::Stop;
            }
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter if shift && !ctrl => {
                    e.insert_text(&BREAK.to_string());
                    glib::Propagation::Stop
                }
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab if e.cell && !ctrl => {
                    if let Some(f) = e.tab.borrow().as_ref() {
                        if f(shift || key == gdk::Key::ISO_Left_Tab) {
                            return glib::Propagation::Stop;
                        }
                    }
                    glib::Propagation::Proceed
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.view.add_controller(keys);
        // Clipboard keeps formatting, pictures and tables between editors.
        let w = self.weak();
        self.view.connect_copy_clipboard(move |v| {
            if let Some(e) = Editor::up(&w) {
                e.copy(false);
            }
            v.stop_signal_emission_by_name("copy-clipboard");
        });
        let w = self.weak();
        self.view.connect_cut_clipboard(move |v| {
            if let Some(e) = Editor::up(&w) {
                e.copy(true);
            }
            v.stop_signal_emission_by_name("cut-clipboard");
        });
        let w = self.weak();
        self.view.connect_paste_clipboard(move |v| {
            if let Some(e) = Editor::up(&w) {
                e.paste(false);
            }
            v.stop_signal_emission_by_name("paste-clipboard");
        });
    }
    fn notify(&self) {
        for f in self.changed.borrow().iter() {
            f();
        }
    }
    /// Tell listeners, once per main loop turn, that the caret or selection moved.
    fn cursor_moved(&self) {
        if self.moving.replace(true) {
            return;
        }
        let me = self.weak();
        glib::idle_add_local_once(move || {
            if let Some(e) = Editor::up(&me) {
                e.moving.set(false);
                for f in e.moved.borrow().iter() {
                    f();
                }
            }
        });
    }
    /// Run `f` after the caret or selection moves, here or in a table cell.
    pub fn on_cursor(&self, f: impl Fn() + 'static) {
        self.moved.borrow_mut().push(Box::new(f));
    }
    /// Run `f` whenever the text, formatting, selection focus or modified state changes.
    pub fn on_change(&self, f: impl Fn() + 'static) {
        self.changed.borrow_mut().push(Box::new(f));
    }
    fn recording(&self) -> bool {
        self.record.get() == 0 && self.history.borrow().open.is_some()
    }
    fn push(&self, op: Op) {
        if let Some(step) = self.history.borrow_mut().open.as_mut() {
            step.ops.push(op);
        }
        if !self.in_tag.get() {
            self.buffer.set_modified(true);
        }
    }
    fn touch(&self, a: i32, b: i32) {
        let v = match self.touched.get() {
            Some((x, y)) => (x.min(a), y.max(b)),
            None => (a, b),
        };
        self.touched.set(Some(v));
    }
    fn tag_changed(&self, tag: &gtk::TextTag, a: i32, z: i32, apply: bool) {
        let Some((c, _)) = class(tag) else { return };
        if self.in_tag.get() {
            return;
        }
        self.in_tag.set(true);
        if self.recording() {
            let runs = self.runs(a, z);
            self.push(Op::Retag { at: a, runs });
        }
        if apply {
            // Keep one tag of each class per character.
            let s = self.buffer.iter_at_offset(a);
            let e = self.buffer.iter_at_offset(z);
            let mut it = s;
            let mut others = vec![];
            while it.offset() < z {
                for t in self.exclusive(&it) {
                    if &t != tag && class(&t).is_some_and(|v| v.0 == c) && !others.contains(&t) {
                        others.push(t);
                    }
                }
                if !next_toggle(&mut it, z) {
                    break;
                }
            }
            for t in others {
                self.buffer.remove_tag(&t, &s, &e);
            }
        }
        if c == Class::Para {
            self.numbering.take();
        }
        self.in_tag.set(false);
        self.buffer.set_modified(true);
    }
    /// Give newly inserted characters the formatting of their surroundings.
    fn inserted(&self, at: i32, len: i32) {
        if len <= 0 {
            return;
        }
        if self.recording() {
            self.push(Op::Insert { at, len });
        }
        self.touch(at, at + len);
        self.numbering.take();
        if self.autotag.get() > 0 {
            return;
        }
        let start = self.buffer.iter_at_offset(at);
        let end = self.buffer.iter_at_offset(at + len);
        let before = (!start.starts_line()).then(|| self.buffer.iter_at_offset(at - 1));
        let after = (!end.is_end()).then_some(end);
        let tail = self.tail.borrow().clone();
        let font = match self.pending.borrow().clone() {
            Some(f) => f,
            None => {
                let mut f = match (&before, &after) {
                    (Some(b), _) => self.font_at(b),
                    (None, Some(a)) => self.font_at(a),
                    _ => tail.0.clone(),
                };
                f.attachment = None;
                // Typing at the end of a link does not extend it.
                if f.link.is_some()
                    && after
                        .as_ref()
                        .is_none_or(|a| self.font_at(a).link != f.link)
                {
                    f.link = None;
                }
                f
            }
        };
        let source = after.or(before);
        let mut para = source
            .and_then(|i| self.tag_at(&i, Class::Para))
            .unwrap_or_else(|| self.layout_tag(&tail.1));
        let mut slot = source.and_then(|i| self.tag_at(&i, Class::Slot));
        let mut font = font;
        if let Some((_, f, p, s)) = self.replaced.borrow().as_ref().filter(|r| r.0 == at) {
            if self.pending.borrow().is_none() {
                font = f.clone();
                font.attachment = None;
            }
            if let Some(p) = p {
                para = p.clone();
            }
            slot = s.clone();
        }
        let tag = self.font_tag(&font);
        // A new empty last paragraph continues the paragraph before it.
        if end.is_end() && end.starts_line() {
            let mut f = font.clone();
            f.link = None;
            *self.tail.borrow_mut() = (f, self.layout_of(&para).unwrap_or_default());
        }
        self.buffer.apply_tag(&tag, &start, &end);
        self.buffer.apply_tag(&para, &start, &end);
        if let Some(s) = slot {
            self.buffer.apply_tag(&s, &start, &end);
        }
    }
    /// After an edit, give each touched paragraph a single layout and slot.
    fn normalize(&self) {
        let Some((a, b)) = self.touched.take() else {
            return;
        };
        let count = self.buffer.char_count();
        let first = self.buffer.iter_at_offset(a.clamp(0, count)).line();
        let last = self.buffer.iter_at_offset(b.clamp(0, count)).line();
        for line in first..=last {
            let Some(start) = self.buffer.iter_at_line(line) else {
                break;
            };
            let mut end = start;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            if !end.is_end() {
                end.forward_char();
            }
            if start.offset() == end.offset() {
                continue;
            }
            let para = self
                .tag_at(&start, Class::Para)
                .unwrap_or_else(|| self.layout_tag(&self.tail.borrow().1));
            let slot = self.tag_at(&start, Class::Slot);
            let mut it = start;
            let (mut mixed_para, mut mixed_slot, mut no_font) = (false, false, false);
            while it.offset() < end.offset() {
                if self.tag_at(&it, Class::Para).as_ref() != Some(&para) {
                    mixed_para = true;
                }
                if self.tag_at(&it, Class::Slot) != slot {
                    mixed_slot = true;
                }
                if self.tag_at(&it, Class::Font).is_none() {
                    no_font = true;
                }
                if !next_toggle(&mut it, end.offset()) {
                    break;
                }
            }
            if mixed_para {
                self.buffer.apply_tag(&para, &start, &end);
            }
            if mixed_slot {
                self.strip(&start, &end, Some(Class::Slot));
                if let Some(s) = &slot {
                    self.buffer.apply_tag(s, &start, &end);
                }
            }
            if no_font {
                let mut it = start;
                while it.offset() < end.offset() {
                    let mut next = it;
                    next.forward_char();
                    if self.tag_at(&it, Class::Font).is_none() {
                        self.buffer
                            .apply_tag(&self.font_tag(&default_font()), &it, &next);
                    }
                    it = next;
                }
            }
        }
    }
    fn close_step(&self) {
        let mut h = self.history.borrow_mut();
        let Some(mut step) = h.open.take() else {
            return;
        };
        if step.ops.is_empty() {
            return;
        }
        // Typing a single character continues the previous typing step.
        let single = match step.ops.first() {
            Some(Op::Insert { at, len: 1 })
                if step.ops[1..].iter().all(|o| matches!(o, Op::Retag { .. })) =>
            {
                let c = self.buffer.iter_at_offset(*at).char();
                (c != '\n' && c != BREAK).then_some(*at)
            }
            _ => None,
        };
        if let Some(at) = single {
            let now = Instant::now();
            if let Some(prev) = h.undo.last_mut() {
                if prev.typing == Some(at)
                    && prev
                        .time
                        .is_some_and(|t| now.duration_since(t).as_millis() < 2000)
                {
                    prev.ops.append(&mut step.ops);
                    prev.typing = Some(at + 1);
                    prev.time = Some(now);
                    h.redo.clear();
                    return;
                }
            }
            step.typing = Some(at + 1);
            step.time = Some(now);
        }
        h.undo.push(step);
        if h.undo.len() > 500 {
            h.undo.remove(0);
        }
        h.redo.clear();
    }

    // ----- history ----------------------------------------------------------

    pub fn can_undo(&self) -> bool {
        !self.history.borrow().undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.history.borrow().redo.is_empty()
    }
    pub fn undo(&self) {
        self.replay(true)
    }
    pub fn redo(&self) {
        self.replay(false)
    }
    fn replay(&self, undo: bool) {
        let step = {
            let mut h = self.history.borrow_mut();
            if undo {
                h.undo.pop()
            } else {
                h.redo.pop()
            }
        };
        let Some(step) = step else { return };
        self.record.set(self.record.get() + 1);
        self.autotag.set(self.autotag.get() + 1);
        let mut inverse = Step::default();
        let mut caret = None;
        for op in step.ops.into_iter().rev() {
            let (inv, at) = self.invert(op);
            caret = Some(at);
            inverse.ops.push(inv);
        }
        self.autotag.set(self.autotag.get() - 1);
        self.record.set(self.record.get() - 1);
        {
            let mut h = self.history.borrow_mut();
            if undo {
                h.redo.push(inverse);
            } else {
                h.undo.push(inverse);
            }
        }
        if let Some(at) = caret {
            let it = self.buffer.iter_at_offset(at);
            self.buffer.place_cursor(&it);
            self.view.scroll_mark_onscreen(&self.buffer.get_insert());
        }
        self.buffer.set_modified(true);
        self.numbering.take();
        self.notify();
    }
    fn invert(&self, op: Op) -> (Op, i32) {
        match op {
            Op::Insert { at, len } => {
                let pieces = self.pieces(at, at + len);
                let mut a = self.buffer.iter_at_offset(at);
                let mut b = self.buffer.iter_at_offset(at + len);
                self.buffer.delete(&mut a, &mut b);
                (Op::Delete { at, pieces }, at)
            }
            Op::Delete { at, pieces } => {
                let mut it = self.buffer.iter_at_offset(at);
                self.insert_pieces(&mut it, &pieces);
                let len = it.offset() - at;
                (Op::Insert { at, len }, at + len)
            }
            Op::Retag { at, runs } => {
                let len: i32 = runs.iter().map(|r| r.0).sum();
                let now = self.runs(at, at + len);
                self.apply_runs(at, &runs);
                (Op::Retag { at, runs: now }, at)
            }
            Op::Table { at, table } => {
                let now = self.table_at(at).map(|t| t.capture());
                if let Some(t) = self.table_at(at) {
                    t.rebuild(self, &table);
                }
                (
                    Op::Table {
                        at,
                        table: now.unwrap_or_default(),
                    },
                    at,
                )
            }
        }
    }
    pub fn clear_history(&self) {
        let mut h = self.history.borrow_mut();
        h.undo.clear();
        h.redo.clear();
    }

    // ----- content ----------------------------------------------------------

    /// Run `f` without recording history or giving inserted text automatic formatting.
    fn quietly<T>(&self, f: impl FnOnce() -> T) -> T {
        self.record.set(self.record.get() + 1);
        self.autotag.set(self.autotag.get() + 1);
        let v = f();
        self.autotag.set(self.autotag.get() - 1);
        self.record.set(self.record.get() - 1);
        v
    }
    /// Group buffer changes into one undo step.
    pub fn action<T>(&self, f: impl FnOnce() -> T) -> T {
        self.buffer.begin_user_action();
        let v = f();
        self.buffer.end_user_action();
        v
    }
    fn pieces(&self, a: i32, b: i32) -> Vec<Piece> {
        self.pieces_on(a, b, &mut Walk::default())
    }
    fn pieces_on(&self, a: i32, b: i32, walk: &mut Walk) -> Vec<Piece> {
        let mut out = vec![];
        let mut it = self.buffer.iter_at_offset(a);
        while it.offset() < b {
            let (tags, until) = walk.at(self, &it);
            let tags = tags.to_vec();
            let next = self.buffer.iter_at_offset(until.min(b));
            let text = self.buffer.slice(&it, &next, true);
            let mut chunk = String::new();
            let mut pos = it.offset();
            for c in text.chars() {
                if c == OBJECT {
                    let at = self.buffer.iter_at_offset(pos);
                    if let Some(p) = at.paintable().and_then(|p| p.downcast::<Picture>().ok()) {
                        if !chunk.is_empty() {
                            out.push(Piece::Text(std::mem::take(&mut chunk), tags.clone()));
                        }
                        if let Some(pic) = p.picture() {
                            out.push(Piece::Picture(pic, tags.clone()));
                        }
                    } else if let Some(t) = at.child_anchor().and_then(|a| self.table_for(&a)) {
                        if !chunk.is_empty() {
                            out.push(Piece::Text(std::mem::take(&mut chunk), tags.clone()));
                        }
                        out.push(Piece::Table(t.capture(), t.paragraph, tags.clone()));
                    }
                } else {
                    chunk.push(c);
                }
                pos += 1;
            }
            if !chunk.is_empty() {
                out.push(Piece::Text(chunk, tags));
            }
            if next.offset() <= it.offset() {
                break;
            }
            it = next;
        }
        out
    }
    fn insert_pieces(&self, it: &mut gtk::TextIter, pieces: &[Piece]) {
        for p in pieces {
            let start = it.offset();
            let tags = match p {
                Piece::Text(s, tags) => {
                    self.buffer.insert(it, s);
                    tags
                }
                Piece::Picture(pic, tags) => {
                    self.insert_picture_at(it, pic);
                    tags
                }
                Piece::Table(t, paragraph, tags) => {
                    self.insert_table_at(it, t, *paragraph);
                    tags
                }
            };
            let a = self.buffer.iter_at_offset(start);
            for t in tags {
                self.buffer.apply_tag(t, &a, it);
            }
        }
    }
    fn insert_picture_at(&self, it: &mut gtk::TextIter, pic: &layout::Picture) -> bool {
        match Picture::new(pic, self.zoom.clone(), self.width.clone()) {
            Some(p) => {
                self.buffer.insert_paintable(it, &p);
                true
            }
            None => false,
        }
    }
    fn insert_table_at(&self, it: &mut gtk::TextIter, table: &Table, paragraph: bool) {
        let anchor = self.buffer.create_child_anchor(it);
        let t = TableBox::new(self, table, anchor.clone(), paragraph);
        self.view.add_child_at_anchor(&t.root, &anchor);
        self.tables.borrow_mut().push(t.clone());
        t.layout(self);
    }
    fn table_for(&self, anchor: &gtk::TextChildAnchor) -> Option<Rc<TableBox>> {
        self.tables
            .borrow()
            .iter()
            .find(|t| &t.anchor == anchor)
            .cloned()
    }
    fn table_at(&self, at: i32) -> Option<Rc<TableBox>> {
        self.buffer
            .iter_at_offset(at)
            .child_anchor()
            .and_then(|a| self.table_for(&a))
    }

    /// Insert paragraphs and tables with their own formatting. With `merge`,
    /// the first paragraph continues the paragraph at the insertion point.
    fn insert_items(&self, it: &mut gtk::TextIter, items: &[Item], merge: bool) {
        self.autotag.set(self.autotag.get() + 1);
        for (i, item) in items.iter().enumerate() {
            let last = i + 1 == items.len();
            let line_start = {
                let mut s = *it;
                s.set_line_offset(0);
                s.offset()
            };
            // The end of the paragraph, put in with its last words if it looks
            // like them.
            let mut ended = last;
            let (layout, extra, images, len, font) = match item {
                Item::Para(p) if p.extra.nested.is_none() => {
                    for (i, pic) in p.extra.images.iter().enumerate() {
                        if !layout::trails(p, i) {
                            self.insert_picture_at(it, pic);
                        }
                    }
                    let trailing = (0..p.extra.images.len()).any(|i| layout::trails(p, i));
                    for (n, (f, s)) in p.runs.iter().enumerate() {
                        let mut s = to_buffer(s);
                        if s.is_empty() {
                            continue;
                        }
                        if !ended && !trailing && n + 1 == p.runs.len() && f.link.is_none() && f.attachment.is_none() {
                            s.push('\n');
                            ended = true;
                        }
                        let start = it.offset();
                        self.buffer.insert(it, &s);
                        let a = self.buffer.iter_at_offset(start);
                        self.buffer.apply_tag(&self.font_tag(f), &a, it);
                    }
                    // Pictures placed after the text.
                    for (i, pic) in p.extra.images.iter().enumerate() {
                        if layout::trails(p, i) {
                            self.insert_picture_at(it, pic);
                        }
                    }
                    let mut extra = p.extra.clone();
                    extra.images.clear();
                    // The paragraph mark takes the format of the last run.
                    let font = p.runs.last().map(|r| r.0.clone()).unwrap_or_default();
                    let len = p.runs.iter().map(|r| r.1.len()).sum();
                    (p.layout.clone(), extra, p.extra.images.clone(), len, font)
                }
                Item::Para(p) => {
                    let mut extra = p.extra.clone();
                    let table = extra.nested.take().map(|t| *t).unwrap_or_default();
                    self.insert_table_at(it, &table, true);
                    let s = self.buffer.iter_at_offset(it.offset() - 1);
                    self.buffer
                        .apply_tag(&self.font_tag(&Font::default()), &s, it);
                    (p.layout.clone(), extra, vec![], 0, Font::default())
                }
                Item::Table(t) => {
                    self.insert_table_at(it, t, false);
                    let s = self.buffer.iter_at_offset(it.offset() - 1);
                    self.buffer
                        .apply_tag(&self.font_tag(&Font::default()), &s, it);
                    (
                        Layout::default(),
                        Extra::default(),
                        vec![],
                        0,
                        Font::default(),
                    )
                }
            };
            let font = {
                let mut f = font;
                f.link = None;
                f.attachment = None;
                f
            };
            if !ended {
                let start = it.offset();
                self.buffer.insert(it, "\n");
                let a = self.buffer.iter_at_offset(start);
                self.buffer.apply_tag(&self.font_tag(&font), &a, it);
            }
            if merge && i == 0 {
                continue;
            }
            let start = self.buffer.iter_at_offset(line_start);
            // The last paragraph continues to the end of the line it joins.
            let mut end = *it;
            if last {
                if !end.ends_line() {
                    end.forward_to_line_end();
                }
                if !end.is_end() {
                    end.forward_char();
                }
            }
            if start.offset() == end.offset() {
                // An empty final paragraph has no character to carry its format.
                *self.tail.borrow_mut() = (font, layout);
                continue;
            }
            let ptag = self.layout_tag(&layout);
            self.buffer.apply_tag(&ptag, &start, &end);
            let mut extra = extra;
            if extra != Extra::default() || !images.is_empty() {
                extra.images = images;
                let stag = self.slot_tag(extra, len);
                self.buffer.apply_tag(&stag, &start, &end);
            }
        }
        self.autotag.set(self.autotag.get() - 1);
    }

    fn install(&self, mut doc: Vec<Block>) -> Result<()> {
        {
            let mut meta = self.meta.borrow_mut();
            if let Some(p) = doc.first_mut().and_then(layout::head_mut) {
                meta.margins = p.extra.margins.take();
                meta.paper = p.extra.placement.paper.take();
                meta.columns = p.extra.columns.take();
            }
        }
        let mut budget = 64 * 1024 * 1024usize;
        layout::each(&mut doc, |p, _| {
            for pic in &p.extra.images {
                budget = budget
                    .checked_sub(pic.data.len())
                    .ok_or("Too many pictures to display.")?;
            }
            Ok(())
        })?;
        let mut items: Vec<Item> = doc
            .into_iter()
            .map(|b| match b {
                Block::Para(p) => Item::Para(p),
                Block::Table(t) => Item::Table(t),
            })
            .collect();
        // Leave a paragraph after a final table, as Rich Edit does.
        if matches!(items.last(), Some(Item::Table(_)) | None)
            || matches!(items.last(), Some(Item::Para(p)) if p.extra.nested.is_some())
        {
            items.push(Item::Para(Paragraph::default()));
        }
        self.quietly(|| {
            let mut it = self.buffer.start_iter();
            // There are no other tags yet that new ones would take the place of.
            self.in_tag.set(true);
            self.insert_items(&mut it, &items, false);
            self.in_tag.set(false);
            self.numbering.take();
        });
        let start = self.buffer.start_iter();
        self.buffer.place_cursor(&start);
        self.buffer.set_modified(false);
        self.clear_history();
        Ok(())
    }

    /// Read paragraphs and tables between two offsets.
    fn capture_range(&self, a: i32, b: i32, whole: bool) -> Vec<Item> {
        let mut out = vec![];
        let mut used = std::collections::HashSet::new();
        let first = self.buffer.iter_at_offset(a).line();
        let last = self.buffer.iter_at_offset(b).line();
        let mut walk = Walk::default();
        // The layout of the lines before, as most are like those.
        let mut before: Option<(gtk::TextTag, Layout)> = None;
        for line in first..=last {
            let Some(ls) = self.buffer.iter_at_line(line) else {
                break;
            };
            let mut le = ls;
            if !le.ends_line() {
                le.forward_to_line_end();
            }
            let s = ls.offset().max(a);
            let e = le.offset().min(b);
            if s > e || (!whole && s == e && line == last && line != first) {
                continue;
            }
            let layout = match (!ls.is_end()).then(|| walk.tag(self, &ls, Class::Para)).flatten() {
                Some(t) => {
                    if before.as_ref().is_none_or(|b| b.0 != t) {
                        let layout = self.layout_of(&t).unwrap_or_default();
                        before = Some((t, layout));
                    }
                    before.as_ref().map(|b| b.1.clone()).unwrap_or_default()
                }
                None => self.layout_at_line(line),
            };
            let slot = if ls.is_end() {
                None
            } else {
                walk.tag(self, &ls, Class::Slot)
                    .and_then(|t| class(&t))
                    .map(|v| v.1)
            };
            let mut para = Paragraph {
                layout,
                ..Default::default()
            };
            if let Some(i) = slot.filter(|i| used.insert(*i)) {
                if let Some((slot, _)) = self.slots.borrow().get(i) {
                    para.extra = slot.extra.clone();
                    para.extra.images.clear();
                }
            }
            let template = para.clone();
            let mut started = false;
            // Where each picture is in the text, by bytes.
            let mut picture_at = vec![];
            for piece in self.pieces_on(s, e, &mut walk) {
                match piece {
                    Piece::Text(text, tags) => {
                        let font = tags
                            .iter()
                            .find_map(|t| self.font_of(t))
                            .unwrap_or_default();
                        let text = from_buffer(&text);
                        match para.runs.last_mut() {
                            Some((f, s)) if *f == font => s.push_str(&text),
                            _ => para.runs.push((font, text)),
                        }
                        started = true;
                    }
                    Piece::Picture(p, _) => {
                        picture_at.push(para.runs.iter().map(|r| r.1.len()).sum::<usize>());
                        para.extra.images.push(p);
                        started = true;
                    }
                    Piece::Table(t, paragraph, _) => {
                        if started {
                            if picture_at.len() == para.extra.images.len() && picture_at.iter().any(|&i| i > 0) {
                                para.extra.placement.inline_at = std::mem::take(&mut picture_at);
                            }
                            out.push(Item::Para(std::mem::replace(&mut para, template.clone())));
                            para.extra = Extra::default();
                        }
                        if self.cell || paragraph {
                            let mut p = template.clone();
                            p.runs.clear();
                            p.extra.images.clear();
                            p.extra.nested = Some(Box::new(t));
                            out.push(Item::Para(p));
                        } else {
                            out.push(Item::Table(t));
                        }
                        para = template.clone();
                        para.extra = Extra::default();
                        picture_at.clear();
                        started = false;
                        // Text after a table on the same line forms its own paragraph.
                        continue;
                    }
                }
            }
            if let Some(i) = slot {
                // Drop line positions when the paragraph text changed length.
                if let Some((slot, _)) = self.slots.borrow().get(i) {
                    let len: usize = para.runs.iter().map(|r| r.1.len()).sum();
                    if slot.len != len {
                        para.extra.placement.breaks.clear();
                        para.extra.placement.inline_at.clear();
                    }
                }
            }
            // A picture moved after the text keeps its place.
            if picture_at.len() == para.extra.images.len() && picture_at.iter().any(|&i| i > 0) {
                para.extra.placement.inline_at = picture_at;
            }
            let only_table = !started
                && matches!(
                    out.last(),
                    Some(Item::Table(_))
                        | Some(Item::Para(Paragraph {
                            extra: Extra {
                                nested: Some(_),
                                ..
                            },
                            ..
                        }))
                )
                && self
                    .pieces(s, e)
                    .iter()
                    .any(|p| matches!(p, Piece::Table(..)));
            if !only_table {
                out.push(Item::Para(para));
            }
        }
        out
    }
    /// The whole document, with document-level layout restored.
    pub fn document(&self) -> Vec<Block> {
        let end = self.buffer.end_iter().offset();
        let mut doc: Vec<Block> = self
            .capture_range(0, end, true)
            .into_iter()
            .map(|i| match i {
                Item::Para(p) => Block::Para(p),
                Item::Table(t) => Block::Table(t),
            })
            .collect();
        let meta = self.meta.borrow();
        if let Some(p) = doc.first_mut().and_then(layout::head_mut) {
            p.extra.placement.paper = meta.paper;
            if let Some(m) = &meta.margins {
                p.extra.margins = Some(m.clone());
            }
            if meta.columns.is_some() {
                p.extra.columns = meta.columns;
            }
        }
        self.capture_areas(&mut doc);
        doc
    }
    fn paragraphs(&self) -> Vec<Paragraph> {
        let end = self.buffer.end_iter().offset();
        self.capture_range(0, end, true)
            .into_iter()
            .map(|i| match i {
                Item::Para(p) => p,
                Item::Table(t) => layout::nested(t),
            })
            .collect()
    }
    /// Content in the form a file of the given type needs.
    pub fn export_for(&self, ext: &str) -> Result<Content> {
        Ok(content_for(self.document(), ext))
    }
    pub fn dirty(&self) -> bool {
        self.buffer.is_modified()
    }
    pub fn set_dirty(&self, on: bool) {
        self.buffer.set_modified(on);
        if !on {
            for a in self.areas.borrow().iter() {
                a.editor.set_dirty(false);
            }
            for t in self.tables.borrow().iter() {
                for cell in t.rows.borrow().iter().flatten() {
                    cell.set_dirty(false);
                }
            }
        }
    }
    /// Visible text including table cells, for counting words and characters.
    pub fn visible_text(&self) -> String {
        let (a, b) = self.buffer.bounds();
        let mut s = self.buffer.text(&a, &b, false).to_string();
        for area in self.areas.borrow().iter() {
            if area.editor.buffer.char_count() > 0 {
                s.push('\n');
                s.push_str(&area.editor.visible_text());
            }
        }
        for t in self
            .tables
            .borrow()
            .iter()
            .filter(|t| !t.anchor.is_deleted())
        {
            for cell in t.rows.borrow().iter().flatten() {
                s.push('\n');
                s.push_str(&cell.visible_text());
            }
        }
        s
    }
    pub fn selection(&self) -> (i32, i32) {
        match self.buffer.selection_bounds() {
            Some((a, b)) => (a.offset(), b.offset()),
            None => {
                let o = self.buffer.cursor_position();
                (o, o)
            }
        }
    }
    pub fn select(&self, a: i32, b: i32) {
        let n = self.buffer.char_count();
        let x = self.buffer.iter_at_offset(a.clamp(0, n));
        let y = self.buffer.iter_at_offset(b.clamp(0, n));
        self.buffer.select_range(&y, &x);
        self.view.scroll_mark_onscreen(&self.buffer.get_insert());
    }
    pub fn header(&self) -> Option<(String, u16)> {
        self.meta
            .borrow()
            .margins
            .as_ref()
            .and_then(|m| m.summary())
    }
    pub fn has_layout(&self) -> bool {
        let m = self.meta.borrow();
        m.margins.is_some()
            || m.columns.is_some()
            || m.paper.is_some()
            || !self.slots.borrow().is_empty()
    }
    /// Whether RTF can't hold all of the layout. It has paper and columns.
    /// Whether there is something here that a text file can't have: pictures,
    /// tables, attached files, emphasis, colors, links and paragraph layout.
    /// The font and its size aren't looked at: they are how a text is shown.
    pub fn text_loses(&self) -> bool {
        let (start, end) = self.buffer.bounds();
        if !self.tables.borrow().is_empty() || !self.floats.borrow().is_empty() || self.buffer.slice(&start, &end, true).contains('\u{fffc}') {
            return true;
        }
        let used = |tag: &gtk::TextTag| start.has_tag(tag) || start.clone().forward_to_tag_toggle(Some(tag));
        let bare = |f: &Font| Font { face: String::new(), size: 0, ..f.clone() } == Font { face: String::new(), size: 0, ..Font::default() };
        self.fonts.borrow().0.iter().any(|(f, tag)| !bare(f) && used(tag)) || self.layouts.borrow().0.iter().any(|(l, tag)| *l != Layout::default() && used(tag))
    }
    pub fn rtf_loses(&self) -> bool { self.meta.borrow().margins.is_some() || !self.slots.borrow().is_empty() }
    /// The editor that has keyboard focus: this one or a table cell inside it.
    pub fn active(&self) -> Editor {
        self.focus
            .borrow()
            .upgrade()
            .map(Editor)
            .filter(|e| e.view.root().is_some())
            .unwrap_or_else(|| self.clone())
    }
    pub fn is_cell(&self) -> bool {
        self.cell
    }

    // ----- zoom and size ----------------------------------------------------

    pub fn zoom(&self) -> f64 {
        self.zoom.get()
    }
    /// The width there is for pictures, in twips: the page on screen in a
    /// notebook, or the text's width.
    pub fn picture_space(&self) -> i32 {
        let shown = self.view.width();
        let px = if self.free.get() && shown > 50 { shown } else { self.width.get() };
        (px.max(1) as f64 * 15. / self.zoom().max(0.1)).round() as i32
    }
    pub fn set_dark(&self, on: bool) {
        if self.dark.replace(on) != on {
            // Drawings are shown again, for the new page color.
            self.forget_floats();
            self.schedule_floats();
            self.restyle();
        }
    }
    pub fn set_zoom(&self, z: f64) {
        self.zoom.set(z.clamp(0.1, 5.));
        self.restyle();
        self.schedule_floats();
    }
    fn restyle(&self) {
        for area in self.areas.borrow().iter() {
            area.editor.restyle();
        }
        for (f, t) in self.fonts.borrow().0.iter() {
            self.style_font(t, f);
        }
        for (l, t) in self.layouts.borrow().0.iter() {
            self.style_layout(t, l);
        }
        let (a, b) = self.buffer.bounds();
        let text = self.buffer.slice(&a, &b, true);
        for (i, c) in text.chars().enumerate() {
            if c == OBJECT {
                if let Some(p) = self
                    .buffer
                    .iter_at_offset(i as i32)
                    .paintable()
                    .and_then(|p| p.downcast::<Picture>().ok())
                {
                    p.invalidate_size();
                }
            }
        }
        for t in self.tables.borrow().iter() {
            for cell in t.rows.borrow().iter().flatten() {
                cell.restyle();
            }
            t.layout(self);
        }
        self.view.queue_draw();
    }
    fn set_width(&self, w: i32) {
        let w = w.max(60);
        if self.width.replace(w) != w {
            if !self.areas.borrow().is_empty() { self.schedule_floats(); }
            let me = self.weak();
            glib::idle_add_local_once(move || {
                if let Some(e) = Editor::up(&me) {
                    // Pictures on the right span the line.
                    let (a, b) = e.buffer.bounds();
                    let text = e.buffer.slice(&a, &b, true);
                    for (i, c) in text.chars().enumerate() {
                        if c != OBJECT {
                            continue;
                        }
                        if let Some(p) = e
                            .buffer
                            .iter_at_offset(i as i32)
                            .paintable()
                            .and_then(|p| p.downcast::<Picture>().ok())
                        {
                            if p.picture().is_some_and(|p| p.right) {
                                p.invalidate_size();
                            }
                        }
                    }
                    e.tables.borrow_mut().retain(|t| !t.anchor.is_deleted());
                    for t in e.tables.borrow().iter() {
                        t.layout(&e);
                    }
                }
            });
        }
    }

    // ----- formatting -------------------------------------------------------

    /// The font at the caret, or the common font of a selection (None if mixed).
    pub fn format(&self) -> (Font, bool) {
        if let Some(f) = self.pending.borrow().clone() {
            return (f, true);
        }
        let (a, b) = self.selection();
        if a == b {
            let it = self.buffer.iter_at_offset(a);
            let f = if !it.starts_line() {
                self.font_at(&self.buffer.iter_at_offset(a - 1))
            } else if !it.is_end() {
                self.font_at(&it)
            } else {
                self.tail.borrow().0.clone()
            };
            return (f, true);
        }
        let runs = self.runs(a, b);
        let fonts: Vec<Font> = runs
            .iter()
            .filter_map(|r| r.1.iter().find_map(|t| self.font_of(t)))
            .collect();
        let first = fonts.first().cloned().unwrap_or_default();
        let same = fonts.iter().all(|f| *f == first);
        (first, same)
    }
    /// True when every selected character has the effect.
    pub fn active_effect(&self, bit: u32) -> bool {
        if let Some(f) = self.pending.borrow().as_ref() {
            return f.effects & bit != 0;
        }
        let (a, b) = self.selection();
        if a == b {
            return self.format().0.effects & bit != 0;
        }
        self.runs(a, b)
            .iter()
            .filter_map(|r| r.1.iter().find_map(|t| self.font_of(t)))
            .all(|f| f.effects & bit != 0)
    }
    /// Change the font of the selection, or the typing format at the caret.
    pub fn map_font(&self, f: impl Fn(&mut Font)) {
        let (a, b) = self.selection();
        if a == b {
            let mut font = self.format().0;
            f(&mut font);
            let it = self.buffer.iter_at_offset(a);
            if it.is_end() && it.starts_line() {
                self.tail.borrow_mut().0 = font.clone();
            }
            self.pending.replace(Some(font));
            self.notify();
            return;
        }
        self.action(|| {
            for (start, len, font) in self.font_spans(a, b) {
                let mut font = font;
                f(&mut font);
                let tag = self.font_tag(&font);
                let s = self.buffer.iter_at_offset(start);
                let e = self.buffer.iter_at_offset(start + len);
                self.buffer.apply_tag(&tag, &s, &e);
            }
        });
        self.notify();
    }
    fn font_spans(&self, a: i32, b: i32) -> Vec<(i32, i32, Font)> {
        let mut out = vec![];
        let mut pos = a;
        for (len, tags) in self.runs(a, b) {
            let f = tags
                .iter()
                .find_map(|t| self.font_of(t))
                .unwrap_or_default();
            out.push((pos, len, f));
            pos += len;
        }
        out
    }
    pub fn toggle(&self, bit: u32) {
        let on = !self.active_effect(bit);
        self.map_font(|f| {
            if on {
                if bit & (SUBSCRIPT | SUPERSCRIPT) != 0 {
                    f.effects &= !(SUBSCRIPT | SUPERSCRIPT);
                }
                f.effects |= bit
            } else {
                f.effects &= !bit
            }
        });
    }
    pub fn set_face(&self, face: &str) {
        let face = face.to_string();
        self.map_font(move |f| f.face = face.clone());
    }
    pub fn set_size(&self, points: f64) {
        let size = (points * 20.).round().clamp(20., 32760.) as i32;
        self.map_font(move |f| f.size = size);
    }
    pub fn set_color(&self, color: Option<u32>) {
        self.map_font(move |f| f.color = color);
    }
    pub fn set_highlight(&self, color: Option<u32>) {
        self.map_font(move |f| f.back = color);
    }
    /// Reset character formatting but keep links and embedded objects.
    pub fn clear_format(&self) {
        self.map_font(|f| {
            *f = Font {
                link: f.link.take(),
                attachment: f.attachment.take(),
                ..Font::default()
            }
        });
    }
    /// Lines covered by the selection, as in Rich Edit: a selection ending at
    /// the start of a line does not include that line.
    fn selected_lines(&self) -> (i32, i32) {
        let (a, b) = self.selection();
        let s = self.buffer.iter_at_offset(a);
        let e = self.buffer.iter_at_offset(b);
        let last = if b > a && e.starts_line() {
            e.line() - 1
        } else {
            e.line()
        };
        (s.line(), last.max(s.line()))
    }
    pub fn layout(&self) -> (Layout, bool) {
        let (a, b) = self.selected_lines();
        let first = self.layout_at_line(a);
        let same = (a..=b).all(|l| self.layout_at_line(l) == first);
        (first, same)
    }
    /// Change the layout of the selected paragraphs.
    pub fn map_layout(&self, f: impl Fn(&mut Layout)) {
        let (a, b) = self.selected_lines();
        self.action(|| {
            for line in a..=b {
                let mut l = self.layout_at_line(line);
                f(&mut l);
                let Some(start) = self.buffer.iter_at_line(line) else {
                    break;
                };
                let mut end = start;
                if !end.ends_line() {
                    end.forward_to_line_end();
                }
                if !end.is_end() {
                    end.forward_char();
                }
                if start.offset() == end.offset() {
                    self.tail.borrow_mut().1 = l;
                    continue;
                }
                let tag = self.layout_tag(&l);
                self.buffer.apply_tag(&tag, &start, &end);
            }
        });
        self.numbering.take();
        self.view.queue_draw();
        self.notify();
    }
    pub fn align(&self, align: u16) {
        self.map_layout(|l| l.align = align);
    }
    pub fn indent(&self, delta: i32) {
        self.map_layout(|l| {
            let start = l.left + l.first;
            let next = (start + delta).clamp(0, 7200);
            l.left += next - start;
        });
    }
    /// Set list style 0–6 on the selected paragraphs (0 removes the list).
    pub fn list(&self, style: u16) {
        self.map_layout(|l| {
            let start = l.left + l.first;
            if style == 0 {
                l.list = 0;
                l.list_start = 0;
                l.left = start;
                l.first = 0;
            } else {
                if l.list == 0 {
                    l.left = start + 360;
                    l.first = -360;
                }
                l.list = style;
            }
        });
    }
    pub fn toggle_bullets(&self) {
        let on = self.layout().0.list != 1;
        self.list(if on { 1 } else { 0 });
    }
    pub fn spacing(&self, lines: f64) {
        let leading = if (lines - 1.).abs() < 0.01 {
            Leading::Single
        } else {
            Leading::Multiple((lines * 240.).round() as i32)
        };
        self.map_layout(|l| l.leading = leading);
    }
    pub fn toggle_space_after(&self) {
        let on = self.layout().0.after != 200;
        self.map_layout(|l| l.after = if on { 200 } else { 0 });
    }
    /// Apply indents and spacing in twips: left, right, first line, before, after.
    pub fn paragraph_settings(&self, values: [i32; 5], tabs: Vec<i32>) {
        let [left, right, first, before, after] = values;
        self.map_layout(|l| {
            l.left = left;
            l.right = right;
            l.first = first;
            l.before = before;
            l.after = after;
            if l.tabs.iter().map(|t| t.position).ne(tabs.iter().copied()) {
                l.tabs = tabs
                    .iter()
                    .map(|&position| crate::odt::TabStop {
                        position,
                        align: TabAlign::Left,
                    })
                    .collect();
            }
        });
    }
    /// Heading level 1–6 sets size and bold for whole paragraphs; 0 is normal text.
    pub fn heading(&self, level: usize) {
        let (a, b) = self.selected_lines();
        let start = self.buffer.iter_at_line(a).map(|i| i.offset()).unwrap_or(0);
        let end = self
            .buffer
            .iter_at_line(b)
            .map(|mut i| {
                if !i.ends_line() {
                    i.forward_to_line_end();
                }
                i.offset()
            })
            .unwrap_or(0);
        let size = [240, 480, 400, 340, 300, 260, 240][level.min(6)];
        let (oa, ob) = self.selection();
        self.select(start, end);
        self.map_font(|f| {
            f.size = size;
            if level == 0 {
                f.effects &= !BOLD
            } else {
                f.effects |= BOLD
            }
        });
        self.select(oa, ob);
    }

    // ----- insertion --------------------------------------------------------

    /// Replace the selection with text in the current format.
    pub fn insert_text(&self, text: &str) {
        let text = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace(OBJECT, "");
        self.action(|| {
            self.buffer.delete_selection(true, true);
            self.buffer.insert_at_cursor(&text);
        });
        self.view.scroll_mark_onscreen(&self.buffer.get_insert());
    }
    /// Insert formatted content at the caret, replacing the selection.
    pub fn insert_document(&self, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        self.action(|| {
            self.buffer.delete_selection(true, true);
            let mut it = self.buffer.iter_at_mark(&self.buffer.get_insert());
            let single =
                items.len() == 1 && matches!(&items[0], Item::Para(p) if p.extra.nested.is_none());
            let merge = single || it.line_offset() > 0;
            self.insert_items(&mut it, &items, merge);
            self.buffer.place_cursor(&it);
        });
        self.view.scroll_mark_onscreen(&self.buffer.get_insert());
    }
    /// Anchor a picture at the start of the current paragraph.
    pub fn insert_picture(&self, pic: layout::Picture) -> bool {
        let mut ok = false;
        self.action(|| {
            let mut it = self.buffer.iter_at_mark(&self.buffer.get_insert());
            it.set_line_offset(0);
            while it.paintable().is_some() {
                it.forward_char();
            }
            ok = self.insert_picture_at(&mut it, &pic);
        });
        ok
    }
    /// Pictures in the paragraph at the caret, with their offsets.
    pub fn pictures_here(&self) -> Vec<(i32, Picture)> {
        let mut it = self.buffer.iter_at_mark(&self.buffer.get_insert());
        it.set_line_offset(0);
        let mut out = vec![];
        loop {
            if let Some(p) = it.paintable().and_then(|p| p.downcast::<Picture>().ok()) {
                out.push((it.offset(), p));
            }
            if it.ends_line() || !it.forward_char() {
                break;
            }
        }
        out
    }
    /// Replace a picture, recording the change for undo.
    pub fn replace_picture(&self, at: i32, pic: Option<layout::Picture>) {
        self.action(|| {
            let mut a = self.buffer.iter_at_offset(at);
            let mut b = self.buffer.iter_at_offset(at + 1);
            let tags = self.exclusive(&a);
            self.buffer.delete(&mut a, &mut b);
            if let Some(pic) = pic {
                let mut it = self.buffer.iter_at_offset(at);
                self.insert_pieces(&mut it, &[Piece::Picture(pic, tags)]);
            }
        });
    }
    /// Insert a horizontal rule paragraph after the current paragraph.
    pub fn insert_rule(&self) -> bool {
        if self.cell {
            return false;
        }
        let crate::odt::Block::Para(p) = crate::structure::rule() else {
            return false;
        };
        self.insert_block_after(Item::Para(p));
        true
    }
    pub fn insert_table(&self, cols: usize, rows: usize) {
        let crate::odt::Block::Table(t) = crate::structure::table(cols, rows) else {
            return;
        };
        self.insert_block_after(if self.cell {
            Item::Para(layout::nested(t))
        } else {
            Item::Table(t)
        });
    }
    /// Insert a block as its own paragraph: in place of an empty paragraph,
    /// otherwise after the current one. Keeps a paragraph after it.
    fn insert_block_after(&self, item: Item) {
        self.action(|| {
            let mut it = self.buffer.iter_at_mark(&self.buffer.get_insert());
            let empty = it.starts_line() && it.ends_line();
            if !empty {
                if !it.ends_line() {
                    it.forward_to_line_end();
                }
                self.insert_items(&mut it, &[Item::Para(Paragraph::default()), item], true);
            } else {
                self.insert_items(&mut it, &[item], false);
            }
            if it.is_end() {
                let mut end = it;
                self.insert_items(
                    &mut end,
                    &[
                        Item::Para(Paragraph::default()),
                        Item::Para(Paragraph::default()),
                    ],
                    true,
                );
            }
            let mut next = it;
            next.forward_line();
            self.buffer.place_cursor(&next);
        });
        self.view.scroll_mark_onscreen(&self.buffer.get_insert());
    }

    /// Side margin of the text in this view, in pixels.
    pub fn base_margin(&self) -> i32 {
        self.base
    }
    /// Set where the first line of the selected paragraphs starts, in twips.
    pub fn set_start_indent(&self, twips: i32) {
        self.map_layout(|l| {
            let start = l.left + l.first;
            l.left += twips.clamp(0, 7200) - start;
        });
    }
    /// Insert an embedded file after the selection, shown as its bracketed name.
    pub fn insert_attachment(&self, label: &str, attachment: crate::odt::Attachment) {
        let (_, end) = self.selection();
        self.action(|| {
            let it = self.buffer.iter_at_offset(end);
            let mut font = self.font_at(&if it.starts_line() || end == 0 {
                it
            } else {
                self.buffer.iter_at_offset(end - 1)
            });
            font.link = None;
            font.attachment = Some(std::sync::Arc::new(attachment));
            let mut at = self.buffer.iter_at_offset(end);
            let start = at.offset();
            self.autotag.set(self.autotag.get() + 1);
            self.buffer.insert(&mut at, label);
            self.autotag.set(self.autotag.get() - 1);
            let a = self.buffer.iter_at_offset(start);
            self.buffer.apply_tag(&self.font_tag(&font), &a, &at);
            let para = self.tag_at(&self.buffer.iter_at_offset(start.max(1) - 1), Class::Para);
            if let Some(p) = para.filter(|_| start > 0) {
                self.buffer.apply_tag(&p, &a, &at);
            }
            self.touch(start, at.offset());
            self.buffer.place_cursor(&at);
        });
    }
    /// Embedded files in the document and its tables: editor, offset and label.
    pub fn objects(&self) -> Vec<(Editor, i32, String)> {
        let mut out = vec![];
        let end = self.buffer.char_count();
        let mut pos = 0;
        for (len, tags) in self.runs(0, end) {
            if let Some(f) = tags.iter().find_map(|t| self.font_of(t)) {
                if f.attachment.is_some() {
                    let a = self.buffer.iter_at_offset(pos);
                    let b = self.buffer.iter_at_offset(pos + len);
                    out.push((
                        self.clone(),
                        pos,
                        self.buffer.text(&a, &b, false).to_string(),
                    ));
                }
            }
            pos += len;
        }
        for t in self
            .tables
            .borrow()
            .iter()
            .filter(|t| !t.anchor.is_deleted())
        {
            for cell in t.rows.borrow().iter().flatten() {
                out.extend(cell.objects());
            }
        }
        out
    }

    // ----- links ------------------------------------------------------------

    /// The link under the caret: its range, label and address.
    pub fn link_here(&self) -> Option<(i32, i32, String, String)> {
        let (a, _) = self.selection();
        let it = self.buffer.iter_at_offset(a);
        let probe = if self.font_at(&it).link.is_some() {
            it
        } else if a > 0 {
            self.buffer.iter_at_offset(a - 1)
        } else {
            return None;
        };
        let url = self.font_at(&probe).link?;
        let mut s = probe;
        while s.offset() > 0 {
            let mut prev = s;
            prev.backward_char();
            if self.font_at(&prev).link.as_ref() != Some(&url) {
                break;
            }
            s = prev;
        }
        let mut e = probe;
        while !e.is_end() && self.font_at(&e).link.as_ref() == Some(&url) {
            e.forward_char();
        }
        let label = from_buffer(&self.buffer.text(&s, &e, false));
        Some((s.offset(), e.offset(), label, url))
    }
    /// The paragraph a place is in, and where it starts.
    fn paragraph_at(&self, at: &gtk::TextIter) -> (String, i32) {
        let mut start = *at;
        start.set_line_offset(0);
        let mut end = start;
        if !end.ends_line() {
            end.forward_to_line_end();
        }
        (self.buffer.slice(&start, &end, true).to_string(), start.offset())
    }
    /// A click on a tag's check box checks it, or unchecks it; a double
    /// click on a recording plays it.
    fn click_note(&self, x: f64, y: f64, count: i32) -> bool {
        let view: &gtk::TextView = self.view.upcast_ref();
        let (bx, by) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        // The character under the pointer, not the nearest gap.
        let Some((it, _)) = view.iter_at_position(bx, by) else { return false };
        if count == 2 {
            let file = self.font_at(&it).attachment.as_deref().and_then(crate::onenote_write::recording);
            if let Some((name, data)) = &file {
                crate::linux::window::play(view, name, data);
            }
            return file.is_some();
        }
        let (line, start) = self.paragraph_at(&it);
        let at = (it.offset() - start) as usize;
        if !self.notes.get() || !crate::note_tags::box_at(&line, at) {
            return false;
        }
        let Some(new) = line.chars().nth(at).and_then(crate::note_tags::toggled) else { return false };
        self.put(it.offset(), 1, &new.to_string());
        true
    }
    /// Replaces a few characters, keeping their look and the selection.
    pub fn put(&self, at: i32, drop: i32, new: &str) {
        let (a, b) = self.selection();
        let by = new.chars().count() as i32 - drop;
        self.select(at, at + drop);
        self.insert_text(new);
        let moved = |v: i32| if v > at { (v + by).max(at) } else { v };
        self.select(moved(a), moved(b));
    }
    /// Puts a tag on the paragraphs selected, or takes it off.
    pub fn press_tag(&self, symbol: char) {
        let (a, b) = self.selected_lines();
        self.action(|| {
            for n in (a..=b).rev() {
                let Some(it) = self.buffer.iter_at_line(n) else { continue };
                let (line, start) = self.paragraph_at(&it);
                let (at, drop, new) = crate::note_tags::press(&line, symbol);
                let caret = self.selection();
                self.put(start + at as i32, drop as i32, &new);
                // The caret stays with the text the tag went in front of.
                if caret.0 == caret.1 && caret.0 == start && drop == 0 {
                    let to = start + new.chars().count() as i32;
                    self.select(to, to);
                }
            }
        });
        self.view.grab_focus();
    }
    pub fn link_at(&self, it: &gtk::TextIter) -> Option<String> {
        self.font_at(it).link
    }
    /// Insert or replace a link. An empty address removes the link.
    pub fn set_link(&self, label: &str, url: Option<&str>) {
        let label = to_buffer(label);
        let range = self.link_here().map(|v| (v.0, v.1));
        self.action(|| {
            let (a, b) = range.unwrap_or_else(|| self.selection());
            let base = self.font_at(&self.buffer.iter_at_offset(a));
            let mut s = self.buffer.iter_at_offset(a);
            let mut e = self.buffer.iter_at_offset(b);
            self.buffer.delete(&mut s, &mut e);
            let mut f = base;
            f.link = url.map(str::to_owned);
            f.attachment = None;
            let mut it = self.buffer.iter_at_offset(a);
            self.autotag.set(self.autotag.get() + 1);
            self.buffer.insert(&mut it, &label);
            self.autotag.set(self.autotag.get() - 1);
            let s = self.buffer.iter_at_offset(a);
            self.buffer.apply_tag(&self.font_tag(&f), &s, &it);
            let ptag = self.tag_at(&self.buffer.iter_at_offset(a.max(1) - 1), Class::Para);
            if let Some(p) = ptag.filter(|_| a > 0) {
                self.buffer.apply_tag(&p, &s, &it);
            }
            self.touch(a, it.offset());
            self.buffer.place_cursor(&it);
        });
    }

    // ----- find and replace -------------------------------------------------

    /// Find the next match after the selection; with a replacement, replace
    /// the current match first. Wraps to the start of the document.
    pub fn find(&self, needle: &str, replace: Option<&str>) -> bool {
        if needle.is_empty() {
            return false;
        }
        let flags = gtk::TextSearchFlags::CASE_INSENSITIVE | gtk::TextSearchFlags::TEXT_ONLY;
        if let (Some(value), Some((a, b))) = (replace, self.buffer.selection_bounds()) {
            if self.buffer.text(&a, &b, false).to_lowercase() == needle.to_lowercase() {
                self.insert_text(value);
            }
        }
        let start = self
            .buffer
            .selection_bounds()
            .map(|(_, b)| b)
            .unwrap_or_else(|| self.buffer.iter_at_mark(&self.buffer.get_insert()));
        let found = start
            .forward_search(needle, flags, None)
            .or_else(|| self.buffer.start_iter().forward_search(needle, flags, None));
        match found {
            Some((a, b)) => {
                self.buffer.select_range(&a, &b);
                self.view.scroll_to_iter(&mut a.clone(), 0.1, false, 0., 0.);
                true
            }
            None => false,
        }
    }
    /// Puts `title` in the page's title line, its first line, if that shows
    /// `old`, in the line's own formatting, as one step to undo.
    pub fn retitle(&self, old: &str, title: &str) -> bool {
        let line_end = |it: &mut gtk::TextIter| {
            if !it.ends_line() {
                it.forward_to_line_end();
            }
        };
        let mut end = self.buffer.start_iter();
        line_end(&mut end);
        let shown = self.buffer.text(&self.buffer.start_iter(), &end, false);
        if !shown.trim().eq_ignore_ascii_case(old.trim()) {
            return false;
        }
        self.action(|| {
            let mut a = self.buffer.start_iter();
            let mut b = a;
            line_end(&mut b);
            let tags = self.exclusive(&a);
            self.buffer.delete(&mut a, &mut b);
            let mut pos = self.buffer.start_iter();
            self.insert_pieces(&mut pos, &[Piece::Text(to_buffer(title), tags)]);
        });
        true
    }
    /// Replace every match in the document and in its tables.
    pub fn replace_all(&self, needle: &str, value: &str) -> usize {
        if needle.is_empty() {
            return 0;
        }
        let flags = gtk::TextSearchFlags::CASE_INSENSITIVE | gtk::TextSearchFlags::TEXT_ONLY;
        let mut count = 0;
        self.action(|| {
            let mut it = self.buffer.start_iter();
            while let Some((mut a, mut b)) = it.forward_search(needle, flags, None) {
                let at = a.offset();
                let font = self.font_at(&a);
                let tags = self.exclusive(&a);
                self.buffer.delete(&mut a, &mut b);
                let mut pos = self.buffer.iter_at_offset(at);
                let _ = font;
                self.insert_pieces(&mut pos, &[Piece::Text(to_buffer(value), tags)]);
                it = pos;
                count += 1;
            }
        });
        for t in self
            .tables
            .borrow()
            .iter()
            .filter(|t| !t.anchor.is_deleted())
        {
            for cell in t.rows.borrow().iter().flatten() {
                count += cell.replace_all(needle, value);
            }
        }
        count
    }

    // ----- clipboard --------------------------------------------------------

    fn copy(&self, cut: bool) {
        // A chosen placed picture is what is copied or cut.
        if let Some(at) = self.chosen.borrow().clone().and_then(|p| self.offset_of(&p)) {
            self.select(at, at + 1);
        }
        let (a, b) = self.selection();
        if a == b {
            return;
        }
        // A picture on its own also goes to other programs as a picture.
        let picture = (b == a + 1)
            .then(|| self.buffer.iter_at_offset(a).paintable()?.downcast::<Picture>().ok()?.texture())
            .flatten();
        let items = self.capture_range(a, b, false);
        let doc: Vec<Block> = items
            .iter()
            .map(|i| match i {
                Item::Para(p) => Block::Para(p.clone()),
                Item::Table(t) => Block::Table(t.clone()),
            })
            .collect();
        let s = self.buffer.iter_at_offset(a);
        let e = self.buffer.iter_at_offset(b);
        let text = from_buffer(&self.buffer.text(&s, &e, false)).replace('\u{b}', "\n");
        if !crate::linux::clipboard::put(&self.view, doc, text, picture) {
            // What isn't on the clipboard stays in the text.
            self.view.error_bell();
            return;
        }
        if cut {
            self.action(|| {
                self.buffer.delete_selection(true, self.view.is_editable());
            });
        }
    }
    /// Paste formatted content when available, otherwise plain text.
    pub fn paste(&self, plain: bool) {
        let me = self.weak();
        crate::linux::clipboard::get(&self.view, plain, move |content| {
            let Some(e) = Editor::up(&me) else { return };
            match content {
                crate::linux::clipboard::Pasted::Text(t) => e.insert_text(&t),
                crate::linux::clipboard::Pasted::Rich(mut doc) => {
                    // Pictures can be placed anywhere only on notebook pages:
                    // elsewhere a placed picture goes into the text.
                    if !e.free.get() {
                        for p in doc.iter_mut().flat_map(|b| match b {
                            Block::Para(p) => vec![p],
                            Block::Table(t) => t.rows.iter_mut().flatten().flatten().collect(),
                        }) {
                            for pic in &mut p.extra.images {
                                pic.at = None;
                            }
                        }
                    }
                    e.insert_document(
                    doc.into_iter()
                        .map(|b| match b {
                            Block::Para(p) => Item::Para(p),
                            Block::Table(t) => Item::Table(t),
                        })
                        .collect(),
                    )
                }
                crate::linux::clipboard::Pasted::Picture(data) => {
                    if let Ok(p) = crate::linux::canvas::picture(data, false) {
                        e.insert_picture(p);
                    }
                }
            }
        });
    }

    // ----- tables -----------------------------------------------------------

    /// The table and cell position of a cell editor inside this editor tree.
    fn locate(&self, cell: &Editor) -> Option<(Editor, Rc<TableBox>, usize, usize)> {
        for t in self
            .tables
            .borrow()
            .iter()
            .filter(|t| !t.anchor.is_deleted())
        {
            for (r, row) in t.rows.borrow().iter().enumerate() {
                for (c, e) in row.iter().enumerate() {
                    if e == cell {
                        return Some((self.clone(), t.clone(), r, c));
                    }
                    if let Some(v) = e.locate(cell) {
                        return Some(v);
                    }
                }
            }
        }
        None
    }
    pub fn inside_table(&self) -> bool {
        let a = self.active();
        a.cell && self.locate(&a).is_some()
    }
    /// Row and column commands for the table around the focused cell.
    pub fn table_action(&self, action: &str) -> Result<()> {
        let cell = self.active();
        let (owner, t, r, c) = self.locate(&cell).ok_or("Click inside a table first.")?;
        let before = t.capture();
        let mut table = before.clone();
        let cols = table.rows.get(r).map_or(1, Vec::len);
        match action {
            "row-above" | "row-below" => {
                let at = if action == "row-above" { r } else { r + 1 };
                table
                    .rows
                    .insert(at, vec![crate::structure::empty_cell(); cols]);
            }
            "col-left" | "col-right" => {
                if cols >= 63 {
                    return Err("Tables support up to 63 columns.".into());
                }
                let at = if action == "col-left" { c } else { c + 1 };
                for row in &mut table.rows {
                    let i = at.min(row.len());
                    row.insert(i, crate::structure::empty_cell());
                }
                if table.widths.len() >= at && !table.widths.is_empty() {
                    let avg = table.widths.iter().sum::<usize>() / table.widths.len();
                    table.widths.insert(at.min(table.widths.len()), avg.max(1));
                }
            }
            "delete-row" => {
                if table.rows.len() <= 1 {
                    return self.table_action("delete-table");
                }
                table.rows.remove(r);
            }
            "delete-col" => {
                if cols <= 1 {
                    return self.table_action("delete-table");
                }
                for row in &mut table.rows {
                    if c < row.len() {
                        row.remove(c);
                    }
                }
                if c < table.widths.len() {
                    table.widths.remove(c);
                }
            }
            "delete-table" => {
                let at = owner
                    .anchor_offset(&t)
                    .ok_or("The table is no longer available.")?;
                owner.view.grab_focus();
                owner.action(|| {
                    let mut a = owner.buffer.iter_at_offset(at);
                    let mut b = owner.buffer.iter_at_offset(at + 1);
                    owner.buffer.delete(&mut a, &mut b);
                });
                return Ok(());
            }
            "fit" => {
                table.widths.clear();
            }
            "select-cell" => {
                cell.select(0, cell.buffer.char_count());
                return Ok(());
            }
            "select-row" | "select-table" => {
                // Select the table as one object in the text around it.
                let at = owner
                    .anchor_offset(&t)
                    .ok_or("The table is no longer available.")?;
                owner.view.grab_focus();
                owner.select(at, at + 1);
                return Ok(());
            }
            _ => return Ok(()),
        }
        let at = owner
            .anchor_offset(&t)
            .ok_or("The table is no longer available.")?;
        owner.action(|| {
            if owner.recording() {
                owner.push(Op::Table { at, table: before });
            }
            t.rebuild(&owner, &table);
        });
        let (r, c) = (r.min(table.rows.len() - 1), c);
        if let Some(e) = t
            .rows
            .borrow()
            .get(r)
            .and_then(|row| row.get(c.min(row.len().max(1) - 1)))
        {
            e.view.grab_focus();
        }
        Ok(())
    }
    /// Where the table is in the text. GTK finds the anchor directly, so a
    /// document with many tables does not rescan its text for each one.
    fn anchor_offset(&self, t: &TableBox) -> Option<i32> {
        (!t.anchor.is_deleted()).then(|| self.buffer.iter_at_child_anchor(&t.anchor).offset())
    }

    /// GTK keeps the height of a line with a child widget until the line
    /// changes. Touch the anchor so a table row follows its cells.
    fn refresh_anchor(&self, anchor: &gtk::TextChildAnchor) {
        let owner = self.weak();
        let anchor = anchor.clone();
        glib::idle_add_local_once(move || {
            let Some(e) = Editor::up(&owner) else { return };
            if anchor.is_deleted() {
                return;
            }
            let Some(t) = e.table_for(&anchor) else {
                return;
            };
            let Some(at) = e.anchor_offset(&t) else {
                return;
            };
            let modified = e.buffer.is_modified();
            let tag = e.buffer.tag_table().lookup("relayout").unwrap_or_else(|| {
                let tag = gtk::TextTag::new(Some("relayout"));
                e.buffer.tag_table().add(&tag);
                tag
            });
            let a = e.buffer.iter_at_offset(at);
            let b = e.buffer.iter_at_offset(at + 1);
            e.record.set(e.record.get() + 1);
            e.buffer.apply_tag(&tag, &a, &b);
            e.buffer.remove_tag(&tag, &a, &b);
            e.record.set(e.record.get() - 1);
            e.buffer.set_modified(modified);
        });
    }

    // ----- drawing ----------------------------------------------------------

    fn labels(&self) -> Rc<HashMap<i32, String>> {
        if let Some(v) = self.numbering.borrow().as_ref() {
            return v.clone();
        }
        let mut out = HashMap::new();
        let (mut list, mut ordinal) = (0u16, 0usize);
        let (mut line, count) = (0, self.buffer.line_count());
        while line < count {
            let l = self.layout_at_line(line);
            if l.list != list {
                ordinal = 0;
                list = l.list;
            }
            let this = line;
            line += 1;
            if l.list == 0 {
                // To where the layout ends: the lines up to there have no
                // labels, and that is most of a document.
                let end = self.buffer.iter_at_line(this).and_then(|mut it| {
                    let tag = self.tag_at(&it, Class::Para)?;
                    it.forward_to_tag_toggle(Some(&tag));
                    Some(it.line() + i32::from(!it.starts_line()))
                });
                line = line.max(end.unwrap_or(0));
            }
            let line = this;
            if l.list != 0 {
                ordinal = if l.list_start != 0 {
                    l.list_start as usize
                } else {
                    ordinal + 1
                };
                out.insert(
                    line,
                    crate::tools::list_label(l.list, ordinal)
                        .trim_end()
                        .to_string(),
                );
            }
        }
        let out = Rc::new(out);
        self.numbering.replace(Some(out.clone()));
        out
    }
    /// Draw list markers and paragraph rules over the text.
    fn draw(&self, s: &gtk::Snapshot) {
        let view: &gtk::TextView = self.view.upcast_ref();
        let rect = view.visible_rect();
        let (mut it, _) = view.line_at_y(rect.y());
        let labels = self.labels();
        #[allow(deprecated)]
        let color = view.style_context().color();
        let z = self.zoom.get();
        loop {
            let (y, h) = view.line_yrange(&it);
            if y > rect.y() + rect.height() {
                break;
            }
            let line = it.line();
            let l = self.layout_at_line(line);
            if let Some(label) = labels.get(&line) {
                let font = if it.ends_line() {
                    self.tail.borrow().0.clone()
                } else {
                    let mut probe = it;
                    while probe.paintable().is_some() && !probe.ends_line() {
                        probe.forward_char();
                    }
                    self.font_at(&probe)
                };
                let layout = view.create_pango_layout(Some(label));
                let mut d = pango::FontDescription::new();
                d.set_family(&crate::linux::canvas::family(&font.face));
                d.set_size((font.size as f64 / 20. * z * pango::SCALE as f64) as i32);
                if font.effects & BOLD != 0 {
                    d.set_weight(pango::Weight::Bold);
                }
                layout.set_font_description(Some(&d));
                let (lw, lh) = layout.pixel_size();
                let loc = view.iter_location(&it);
                let mut x = self.base as f64;
                let first = l.left + l.first;
                if l.first < 0 {
                    x += px(first.max(0), z) as f64;
                } else {
                    x = loc.x() as f64 - lw as f64 - px(120, z) as f64;
                }
                let baseline_y = y as f64
                    + px(l.before.max(0), z) as f64
                    + (loc.height() - lh).max(0) as f64 * 0.8;
                s.save();
                s.translate(&gtk::graphene::Point::new(
                    x.max(0.) as f32,
                    baseline_y as f32,
                ));
                let c = font.color.map(rgba).unwrap_or(color);
                s.append_layout(&layout, &c);
                s.restore();
            }
            if l.rule != 0 {
                let w = rect.width().max(view.width()) as f32;
                let left = self.base as f32 + px(l.left.max(0), z) as f32;
                let right = w - self.base as f32 - px(l.right.max(0), z) as f32;
                let mut line_color = color;
                line_color.set_alpha(0.85);
                if l.rule & 2 != 0 {
                    let mut end = it;
                    if !end.ends_line() {
                        end.forward_to_line_end();
                    }
                    let (ey, eh) = view.line_yrange(&end);
                    let by = ey + eh - px(l.after.clamp(0, 31680), z) - 3;
                    s.append_color(
                        &line_color,
                        &gtk::graphene::Rect::new(left, by as f32, (right - left).max(1.), 1.5),
                    );
                }
                if l.rule & 1 != 0 {
                    s.append_color(
                        &line_color,
                        &gtk::graphene::Rect::new(
                            left,
                            (y + 1) as f32,
                            (right - left).max(1.),
                            1.5,
                        ),
                    );
                }
            }
            let _ = h;
            if !it.forward_line() {
                break;
            }
        }
    }
}

/// A document in the form saved as `ext`.
pub fn content_for(doc: Vec<Block>, ext: &str) -> Content {
    match ext {
        "txt" => Content::Plain(crate::odt::plain_text(&doc)),
        "rtf" => Content::Rich(crate::linux::rtf::encode(&doc)),
        _ => Content::Document(doc),
    }
}

impl TableBox {
    fn new(
        owner: &Editor,
        table: &Table,
        anchor: gtk::TextChildAnchor,
        paragraph: bool,
    ) -> Rc<Self> {
        let root = widgets::Table::new();
        root.add_css_class("wordpad-table");

        let t = Rc::new(TableBox {
            root,
            anchor,
            rows: RefCell::default(),
            widths: RefCell::default(),
            paragraph,
        });
        t.rebuild(owner, table);
        t
    }
    fn rebuild(self: &Rc<Self>, owner: &Editor, table: &Table) {
        while let Some(child) = self.root.first_child() {
            self.root.remove(&child);
        }
        self.widths.replace(table.widths.clone());
        let mut rows = vec![];
        for (r, row) in table.rows.iter().enumerate() {
            let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            hbox.add_css_class("wordpad-row");
            let mut cells = vec![];
            for (c, paragraphs) in row.iter().enumerate() {
                let cell = Editor::cell(owner, paragraphs);
                let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
                frame.add_css_class("wordpad-table-cell");
                if let Some(fill) = paragraphs.first().and_then(|p| p.layout.cell_fill) {
                    frame.add_css_class(&crate::linux::style::fill_class(fill));
                }
                frame.append(&cell.view);
                cell.view.set_vexpand(true);
                hbox.append(&frame);
                // Changes inside a cell change the document.
                let parent = owner.weak();
                let child = cell.weak();
                cell.on_change(move || {
                    if let (Some(p), Some(c)) = (Editor::up(&parent), Editor::up(&child)) {
                        if c.dirty() && !p.dirty() {
                            p.buffer.set_modified(true);
                        }
                        p.notify();
                    }
                });
                let parent = owner.weak();
                cell.on_cursor(move || {
                    if let Some(p) = Editor::up(&parent) {
                        p.cursor_moved();
                    }
                });
                let parent = owner.weak();
                let anchor = self.anchor.clone();
                cell.view.set_height_changed(move || {
                    if let Some(p) = Editor::up(&parent) {
                        p.refresh_anchor(&anchor);
                    }
                });
                let me = Rc::downgrade(self);
                cell.tab.replace(Some(Box::new(move |back| {
                    let Some(t) = me.upgrade() else { return false };
                    let rows = t.rows.borrow();
                    let flat: Vec<&Editor> = rows.iter().flatten().collect();
                    let index = rows[..r].iter().map(Vec::len).sum::<usize>() + c;
                    let next = if back {
                        index.checked_sub(1)
                    } else {
                        Some(index + 1).filter(|&i| i < flat.len())
                    };
                    if let Some(e) = next.and_then(|i| flat.get(i)) {
                        e.view.grab_focus();
                        e.select(0, e.buffer.char_count());
                    }
                    true
                })));
                cells.push(cell);
            }
            self.root.append(&hbox);
            rows.push(cells);
        }
        self.rows.replace(rows);
        self.layout(owner);
    }
    fn capture(&self) -> Table {
        Table {
            rows: self
                .rows
                .borrow()
                .iter()
                .map(|row| row.iter().map(|e| e.paragraphs()).collect())
                .collect(),
            widths: self.widths.borrow().clone(),
        }
    }
    /// Size cells from the column proportions and the available width.
    fn layout(&self, owner: &Editor) {
        let width = (owner.width.get() - 4).max(40) as usize;
        let shape = Table {
            rows: vec![],
            widths: self.widths.borrow().clone(),
        };
        for row in self.rows.borrow().iter() {
            let cols = shape.columns(row.len(), width);
            for (e, w) in row.iter().zip(cols) {
                let w = w as i32;
                if let Some(frame) = e.view.parent() {
                    frame.set_size_request(w, -1);
                }
                e.view.set_size_request((w - 2).max(10), -1);
                e.set_width(w - 12);
            }
        }
        owner.refresh_anchor(&self.anchor);
    }
}
