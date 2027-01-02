//! A PDF as it is shown and worked on in its window: which part of which
//! page is where, the tools, the selection, undo and searching. The windows
//! (linux/pdf_view.rs and ui/pdf_view.rs) pass on what the user does, and show
//! the picture that this makes.
//!
//! Places are in pixels from the top left of the part of the window that the
//! pages are in.
use super::{draw::{length, Engine, Letter}, edit::{self, Area, Color, Field, Line, Mark}, object::{Doc, Obj, Page}, recovery::Recovery};
use crate::{crypt::{self, Password}, drafts::{self, Stamp}, files::{self, Result}, outline::Face};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, mpsc::{channel, Receiver, Sender}, Arc, Condvar, Mutex},
};
use tiny_skia::{BlendMode, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapMut, PixmapPaint, Rect, Stroke, Transform};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Select,
    EditText,
    AddText,
    Highlight,
    Draw,
}
/// What tools, menus and keys do. A window does those up to `FindBack` itself.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    Save,
    SaveAs,
    Print,
    Copy,
    Find,
    FindNext,
    FindBack,
    Undo,
    Redo,
    SelectAll,
    Use(Tool),
    /// The color of the text that is put on a page.
    Color(u32),
    /// The color of the highlighter.
    Marker(u32),
    /// The color and width of the pen.
    Ink(u32),
    Pen(u8),
    /// How text that is put on a page looks.
    Font(&'static str),
    Bold,
    Italic,
    Size(u8),
    Underline,
    Strike,
    Delete,
    TurnLeft,
    TurnRight,
    PageUp,
    PageDown,
    DeletePage,
    Larger,
    Smaller,
    ActualSize,
    FitWidth,
    FitPage,
}
/// What a key with Ctrl does, or Command on a Mac.
pub fn keyed(name: &str) -> Option<Cmd> {
    Some(match name {
        "S" => Cmd::Save,
        "Shift+S" => Cmd::SaveAs,
        "P" => Cmd::Print,
        "F" => Cmd::Find,
        "G" => Cmd::FindNext,
        "Shift+G" => Cmd::FindBack,
        "C" => Cmd::Copy,
        "A" => Cmd::SelectAll,
        "Z" => Cmd::Undo,
        "Y" | "Shift+Z" => Cmd::Redo,
        "E" => Cmd::Use(Tool::EditText),
        "T" => Cmd::Use(Tool::AddText),
        "H" => Cmd::Use(Tool::Highlight),
        "D" => Cmd::Use(Tool::Draw),
        "U" => Cmd::Underline,
        "B" => Cmd::Bold,
        "I" => Cmd::Italic,
        "+" => Cmd::Larger,
        "-" => Cmd::Smaller,
        "0" => Cmd::FitPage,
        "1" => Cmd::ActualSize,
        "2" => Cmd::FitWidth,
        _ => return None,
    })
}

/// The ribbon for a PDF: the name of each tool, which one for a document has as
/// well, what it does here, its label and what it says about itself. Where they
/// are is in `shared::pdf_ribbon_boxes`. Without one of them, text and what was
/// added can be selected.
pub struct Slot(pub &'static str, pub Cmd, pub &'static str, pub &'static str);
pub const RIBBON: [Slot; 26] = [
    Slot("cut", Cmd::Delete, "Delete", "Delete the added item that is selected   Delete"),
    Slot("copy", Cmd::Copy, "Copy", "Copy   Ctrl+C"),
    Slot("font", Cmd::Font("Arial"), "", "Font of added text"),
    Slot("size", Cmd::Size(12), "", "Size of added text"),
    Slot("bold", Cmd::Bold, "", "Bold for added text   Ctrl+B"),
    Slot("italic", Cmd::Italic, "", "Italic for added text   Ctrl+I"),
    Slot("underline", Cmd::Underline, "", "Underline the selected text   Ctrl+U"),
    Slot("strike", Cmd::Strike, "", "Strike out the selected text"),
    Slot("color", Cmd::Color(0), "", "Color of added text"),
    Slot("mark", Cmd::Use(Tool::Highlight), "Highlight", "Highlight text. Click again to stop   Ctrl+H"),
    Slot("outdent", Cmd::TurnLeft, "Turn left", "Turn the page left"),
    Slot("indent", Cmd::TurnRight, "Turn right", "Turn the page right"),
    Slot("list", Cmd::PageUp, "Move up", "Move the page up"),
    Slot("spacing", Cmd::PageDown, "Move down", "Move the page down"),
    Slot("align", Cmd::DeletePage, "Delete page", "Delete the page"),
    Slot("undo", Cmd::Undo, "", "Undo   Ctrl+Z"),
    Slot("redo", Cmd::Redo, "", "Redo   Ctrl+Y"),
    Slot("picture", Cmd::Use(Tool::AddText), "Add text", "Add text to the page. Click again to stop   Ctrl+T"),
    Slot("draw", Cmd::Use(Tool::Draw), "Draw", "Draw on the page. Click again to stop   Ctrl+D"),
    Slot("table", Cmd::Use(Tool::EditText), "Edit text", "Change a line of the page's own text. Click again to stop   Ctrl+E"),
    Slot("date", Cmd::FitWidth, "Width", "Fit the width   Ctrl+2"),
    Slot("link", Cmd::FitPage, "Page", "Fit the page   Ctrl+0"),
    Slot("object", Cmd::ActualSize, "100%", "Actual size   Ctrl+1"),
    Slot("find", Cmd::Find, "Find", "Find   Ctrl+F"),
    Slot("replace", Cmd::FindNext, "Find next", "Find the next one   F3"),
    Slot("all", Cmd::SelectAll, "Select all", "Select all text of the page   Ctrl+A"),
];
/// How wide the pen can be, in points.
pub const PENS: [(u8, &str); 3] = [(1, "Thin"), (2, "Medium"), (5, "Thick")];
/// The commands for a page in the side bar.
pub const PAGE: [(Cmd, &str); 5] = [(Cmd::TurnLeft, "Turn left"), (Cmd::TurnRight, "Turn right"), (Cmd::PageUp, "Move up"), (Cmd::PageDown, "Move down"), (Cmd::DeletePage, "Delete page")];

/// Something for the window to do.
pub enum Do {
    Say(String),
    /// A box to type in, or a list to choose from.
    Enter(Entry),
    Link(String),
    /// A question, for `View::agreed` if the answer is yes: with what that
    /// button says.
    Ask(String, &'static str),
    /// To ask for the password of unsaved changes, for `View::open_draft`.
    Draft,
}
/// What is asked before a signed PDF is saved, or saved as another file.
const SIGNED: [(&str, &str); 3] = [
    ("Save changes to a signed PDF?", "The signature is for the document as it was. Other programs will show that it was changed after that. The signed version stays inside the file, with anything you have deleted since; File > Save as leaves it out."),
    ("Save a signed PDF as a new file?", "The signature won't be valid in that file: it is written anew, without the signed version and without anything that was deleted. To keep the signature, copy the file instead."),
    ("Save a signed PDF with other encryption?", "The signature won't be valid any more: the file is written anew, without the signed version. To keep that, use Save as with another name."),
];
/// What to say when asking for the password of unsaved changes.
pub const DRAFT: &str = "Your unsaved changes from the last time have another password. Enter it to get them back, or cancel to see the file as it was saved.";
/// The same for the owner's password.
pub const OWNER: &str = "The author of this PDF restricts what can be done with it. Enter the owner's password to change its encryption.";
/// Why a save doesn't go on by itself. It does after `View::allow_old`.
pub const KEEPS_OLD: &str = "This PDF is built in a way that Wordpad++ can't be sure to take out of it all that was deleted or replaced. Some of that may still be inside the file, where someone who looks for it can find it. Nothing was saved yet.";
#[derive(Clone)]
pub struct Entry {
    pub area: Area,
    pub text: String,
    /// The height of the letters.
    pub size: f32,
    pub lines: bool,
    /// What to choose from, with the one that is chosen. The answer is its
    /// number.
    pub options: Vec<String>,
    pub at: Option<usize>,
    pub face: Face,
}
enum Entering {
    /// On a page, with the number of a text that is changed.
    Text(usize, (f32, f32), Option<u32>),
    Line(usize, Box<Line>),
    Field(u32),
}
#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    Width,
    Page,
    /// Pixels for a point, at 96 for an inch.
    At(f32),
}
struct Drawn {
    map: Arc<Pixmap>,
    letters: Arc<Vec<Letter>>,
    scale: f32,
    revision: u64,
}
/// What the thread that draws is to do.
#[derive(Default)]
struct Wanted {
    pages: Vec<(Page, f32, u64)>,
    doc: Option<Doc>,
    now: Option<(u32, f32, u64)>,
    over: bool,
}
enum News {
    Page(u32, Drawn),
    /// The page and the letters of what was found.
    Found(u64, Option<(usize, usize, usize)>),
}
enum Drag {
    Letters(usize, usize),
    Pen(usize, Vec<(f32, f32)>),
    /// Where it began, where it is.
    Item(usize, u32, (f32, f32), (f32, f32)),
}
#[derive(Clone)]
struct Moment {
    doc: Doc,
    order: u64,
}
pub struct View {
    doc: Doc,
    pages: Vec<Page>,
    /// Whether those are all that the file has.
    whole: bool,
    tops: Vec<f32>,
    /// The width of everything.
    wide: f32,
    engine: Engine,
    pub path: PathBuf,
    stamp: Stamp,
    /// The user knows that what was deleted stays in the file this time.
    old_stays: bool,
    /// Its file was saved as a new one, without what was in it that nothing
    /// shows. What was read still has that, so the next saves leave it out too.
    anew: bool,
    /// The user agreed to lose the other form (`edit::is_double`).
    one_form: bool,
    /// The field that this was asked for.
    asked: Option<(usize, edit::Item)>,
    past: Vec<Moment>,
    next: Vec<Moment>,
    /// Tells the state of the document from all others.
    order: u64,
    orders: u64,
    kept: u64,
    pub tool: Tool,
    color: u32,
    highlighter: u32,
    ink: u32,
    face: Face,
    size: f32,
    pen: f32,
    zoom: Zoom,
    dpi: f32,
    room: (f32, f32),
    scroll: (f32, f32),
    drawn: HashMap<u32, Drawn>,
    wanted: Arc<(Mutex<Wanted>, Condvar)>,
    news: (Sender<News>, Receiver<News>),
    notify: Arc<dyn Fn() + Send + Sync>,
    /// A page, and from which to which letter.
    selected: Option<(usize, usize, usize)>,
    item: Option<(usize, u32)>,
    drag: Option<Drag>,
    entering: Option<Entering>,
    search: Arc<AtomicU64>,
    searching: bool,
    pub todo: Vec<Do>,
    back: u32,
    recovery: Recovery,
    /// Unsaved changes that have another password.
    waiting: Option<(Option<drafts::Slot>, Vec<u8>, Stamp)>,
}
const ACCENT: u32 = 0x3b82f6;
/// The most pixels of a page that are drawn; a larger one is stretched.
const MOST: f32 = 18e6;
/// The same for one that is printed.
const PRINTED: f32 = 36e6;

fn color(c: u32) -> Color {
    [c >> 16 & 255, c >> 8 & 255, c & 255].map(|v| v as f32 / 255.)
}
/// Pixels are blue first, as Windows and Cairo have them.
fn paint(c: u32, alpha: f32) -> Paint<'static> {
    let mut p = Paint { anti_alias: true, ..Default::default() };
    p.set_color(tiny_skia::Color::from_rgba((c & 255) as f32 / 255., (c >> 8 & 255) as f32 / 255., (c >> 16 & 255) as f32 / 255., alpha).unwrap_or(tiny_skia::Color::BLACK));
    p
}
fn draw_page(engine: &mut Engine, doc: &Doc, page: &Page, scale: f32) -> (Pixmap, Vec<Letter>) {
    let one = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.page(doc, page, scale)));
    let (mut map, letters) = match one {
        Ok(Ok(done)) => done,
        // It stays white.
        _ => {
            let mut map = Pixmap::new(((page.size().0 * scale) as u32).clamp(1, 4000), ((page.size().1 * scale) as u32).clamp(1, 4000)).expect("a small picture");
            map.fill(tiny_skia::Color::WHITE);
            (map, vec![])
        }
    };
    map.data_mut().chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    (map, letters)
}

/// The letters as they are read, with the spaces and line ends that a page
/// just has as gaps.
fn flow(letters: &[Letter]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = vec![];
    let mut last: Option<&Letter> = None;
    for (i, l) in letters.iter().enumerate().filter(|l| !l.1.text.is_empty()) {
        if let Some(p) = last {
            let (dx, dy) = (l.at.0 - p.at.0, l.at.1 - p.at.1);
            let along = dx * p.along.0 + dy * p.along.1;
            let away = (dy * p.along.0 - dx * p.along.1).abs();
            let wide = (p.area[2] - p.area[0]) * p.along.0.abs() + (p.area[3] - p.area[1]) * p.along.1.abs();
            let size = p.size.max(l.size);
            if away > size * 0.6 || along < -size * 2. {
                out.push(("\n".into(), i));
            } else if along - wide > size * 0.18 && !p.text.ends_with(' ') && !l.text.starts_with(' ') {
                out.push((" ".into(), i));
            }
        }
        out.push((l.text.clone(), i));
        last = Some(l);
    }
    out
}
/// What letters have to be alike to be found.
fn alike(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().flat_map(char::to_lowercase).map(|c| if c.is_whitespace() { ' ' } else { c })
}
/// Where a text is on a page: from which to which letter.
pub fn occurrences(letters: &[Letter], what: &str) -> Vec<(usize, usize)> {
    let what: Vec<char> = alike(what.trim()).collect();
    let mut all: Vec<(char, usize)> = vec![];
    for (text, i) in flow(letters) {
        for c in alike(&text) {
            if c != ' ' || all.last().is_some_and(|l| l.0 != ' ') {
                all.push((c, i));
            }
        }
    }
    if what.is_empty() || all.len() < what.len() {
        return vec![];
    }
    (0..=all.len() - what.len()).filter(|i| all[*i..i + what.len()].iter().zip(&what).all(|(a, b)| a.0 == *b)).map(|i| (all[i].1, all[i + what.len() - 1].1)).collect()
}

impl View {
    /// Opens a file. `notify` is called from another thread when there is
    /// something new to show.
    pub fn open(path: &Path, password: Option<&Password>, notify: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        Self::open_with(path, password, notify, Recovery::new())
    }
    pub fn open_with(path: &Path, password: Option<&Password>, notify: Arc<dyn Fn() + Send + Sync>, mut recovery: Recovery) -> Result<Self> {
        let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if size > super::object::LIMIT as u64 {
            return Err("This PDF is larger than 256 MiB, which is more than Wordpad++ opens.".into());
        }
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        let stamp = drafts::stamp_of(path, &data);
        let mut doc = Doc::open(data, password)?;
        // What was not saved the last time, unless that is turned off.
        let (mut before, mut waiting) = (None, None);
        if let Some((draft, was)) = recovery.on.then(|| recovery.find(path)).flatten() {
            match Doc::open(draft.clone(), password) {
                Ok(d) => (doc, before) = (d, Some(was)),
                Err(e) if e == crypt::LOCKED || e == crypt::WRONG => waiting = Some((recovery.take(), draft, was)),
                Err(_) => recovery.leave(),
            }
        }
        let wanted: Arc<(Mutex<Wanted>, Condvar)> = Default::default();
        let news = channel();
        {
            let (wanted, send, notify) = (wanted.clone(), news.0.clone(), notify.clone());
            std::thread::spawn(move || work(&wanted, &send, &*notify));
        }
        let (pages, whole) = doc.page_list();
        let mut view = Self {
            pages, whole, doc, tops: vec![], wide: 1., engine: Engine::new()?, path: path.into(), stamp, old_stays: false, anew: false, one_form: false, asked: None,
            past: vec![], next: vec![], order: 0, orders: 0, kept: 0,
            tool: Tool::Select, color: 0, highlighter: 0xffe14d, ink: 0x1d4ed8, face: edit::usual(), size: 12., pen: 2.,
            zoom: Zoom::Width, dpi: 1., room: (1., 1.), scroll: (0., 0.), drawn: HashMap::new(), wanted, news, notify,
            selected: None, item: None, drag: None, entering: None, search: Arc::default(), searching: false, todo: vec![], back: 0x8a8f98, recovery, waiting,
        };
        if view.waiting.is_some() {
            view.todo.push(Do::Draft);
        }
        if let Some(was) = before {
            view.is_draft(was);
        }
        if !whole {
            view.todo.push(Do::Say("Some pages of this PDF can't be read, so not all of them are shown. The pages can't be moved or deleted, as that would lose the others.".into()));
        }
        view.place();
        Ok(view)
    }
    /// The document is now what wasn't saved the last time.
    fn is_draft(&mut self, was: Stamp) {
        self.orders += 1;
        self.order = self.orders;
        self.todo.push(Do::Say(if self.stamp.is(was) {
            "Your unsaved changes from the last time are back. Save to keep them.".into()
        } else {
            "These are your unsaved changes from the last time. Another program has changed the file since: use Save as to keep yours, or close without saving to see the file.".into()
        }));
        // Saving over what the other program wrote is refused.
        self.stamp = was;
    }
    /// Opens unsaved changes that have another password, or leaves them for a
    /// later time.
    pub fn open_draft(&mut self, password: Option<&Password>) -> Result<()> {
        let (Some(_), Some((_, data, was))) = (password, &self.waiting) else {
            self.waiting = None;
            return Ok(());
        };
        let (doc, was) = (Doc::open(data.clone(), password)?, *was);
        self.recovery.put(self.waiting.take().and_then(|w| w.0));
        self.past.push(Moment { doc: std::mem::replace(&mut self.doc, doc), order: self.order });
        self.is_draft(was);
        self.changed();
        Ok(())
    }

    // ----- Encryption ------------------------------------------------------------------

    /// Whether the PDF has a password, or will have one when it is saved.
    pub fn locked(&self) -> bool {
        self.doc.is_locked()
    }
    /// Whether its encryption can be changed. If not, `own` has to come first.
    pub fn owned(&self) -> bool {
        self.doc.is_owned()
    }
    pub fn own(&mut self, password: &Password) -> Result<()> {
        self.doc.own(password)?;
        // Also where undoing leads. Unsaved changes that came back can be of
        // another file.
        self.past.iter_mut().chain(&mut self.next).for_each(|m| drop(m.doc.own(password)));
        Ok(())
    }
    /// The next save encrypts it with this password, or not any more. It is a
    /// change like others, and can be undone.
    pub fn lock(&mut self, password: Option<&Password>) -> Result<()> {
        let mut doc = self.doc.clone();
        doc.lock(password)?;
        self.keep_moment(doc);
        Ok(())
    }
    /// The size of the part of the window with the pages, how many pixels
    /// there are for one at 96 for an inch, and the color around the pages.
    pub fn resize(&mut self, room: (f32, f32), dpi: f32, back: u32) {
        let at = self.anchor();
        (self.room, self.dpi, self.back) = ((room.0.max(1.), room.1.max(1.)), dpi, back);
        self.place();
        self.go_to(at);
    }
    pub fn dirty(&self) -> bool {
        self.order != self.kept
    }
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
    /// For the title of the window, where it says so for other documents too.
    pub fn failed(&self) -> bool {
        self.recovery.failed
    }
    pub fn place_name(&self) -> String {
        format!("Page {} of {}", self.current() + 1, self.pages.len())
    }
    pub fn count(&self) -> usize {
        self.pages.len()
    }
    pub fn searching(&self) -> bool {
        self.searching
    }
    pub fn percent(&self) -> i32 {
        (self.scale(self.current()) / self.dpi * 0.75 * 100.).round() as i32
    }
    /// The colors of text, the highlighter and the pen.
    pub fn colors(&self) -> (u32, u32, u32) {
        (self.color, self.highlighter, self.ink)
    }
    /// How text that is put on a page looks: its font and size.
    pub fn letters_look(&self) -> (&str, f32) {
        (&self.face.0, self.size)
    }
    /// Follows File > Auto save.
    pub fn auto_save(&mut self, on: bool) {
        self.recovery.on = on;
        if !on {
            self.recovery.clear();
        }
    }
    /// Whether a command can do something now.
    pub fn can(&self, cmd: Cmd) -> bool {
        self.can_at(cmd, self.current())
    }
    pub fn can_at(&self, cmd: Cmd, page: usize) -> bool {
        match cmd {
            Cmd::Undo => !self.past.is_empty(),
            Cmd::Redo => !self.next.is_empty(),
            Cmd::Save => self.dirty(),
            Cmd::Copy | Cmd::Underline | Cmd::Strike => self.selected.is_some(),
            Cmd::Delete => self.item.is_some(),
            Cmd::DeletePage => self.whole && self.pages.len() > 1,
            Cmd::PageUp => self.whole && page > 0,
            Cmd::PageDown => self.whole && page + 1 < self.pages.len(),
            _ => true,
        }
    }
    /// Whether a command's choice is the one that is on.
    pub fn is_on(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Use(t) => self.tool == t,
            Cmd::Color(c) => self.color == c,
            Cmd::Marker(c) => self.highlighter == c,
            Cmd::Ink(c) => self.ink == c,
            Cmd::Font(name) => self.face.0 == name,
            Cmd::Bold => self.face.1,
            Cmd::Italic => self.face.2,
            Cmd::Size(s) => self.size == s as f32,
            Cmd::Pen(p) => self.pen == p as f32,
            _ => false,
        }
    }

    // ----- Where things are ------------------------------------------------------------------

    /// Pixels for a point.
    /// A page that is fitted to the window is that by itself: a wide one
    /// doesn't make the others small.
    fn scale(&self, i: usize) -> f32 {
        let (w, h) = self.pages[i].size();
        match self.zoom {
            Zoom::Width => self.room.0 / w,
            Zoom::Page => (self.room.0 / w).min(self.room.1 / h),
            Zoom::At(s) => s * self.dpi * 96. / 72.,
        }
        .clamp(0.05, 8. * self.dpi)
    }
    fn place(&mut self) {
        let (mut y, mut wide) = (0., self.room.0);
        self.tops.clear();
        for (i, p) in self.pages.iter().enumerate() {
            let ((w, h), s) = (p.size(), self.scale(i));
            self.tops.push(y);
            // The next one starts where it ends.
            y += (h * s).round();
            wide = wide.max((w * s).round());
        }
        self.tops.push(y);
        self.wide = wide;
        self.scroll_to(self.scroll);
    }
    /// The height and width of everything.
    pub fn extent(&self) -> (f32, f32) {
        (self.wide, self.tops.last().copied().unwrap_or(1.))
    }
    #[cfg(windows)]
    pub fn height(&self) -> f32 {
        self.room.1
    }
    pub fn scrolled(&self) -> (f32, f32) {
        self.scroll
    }
    pub fn scroll_to(&mut self, to: (f32, f32)) {
        let all = self.extent();
        self.scroll = (to.0.round().clamp(0., (all.0 - self.room.0).max(0.).floor()), to.1.round().clamp(0., (all.1 - self.room.1).max(0.).floor()));
    }
    pub fn scroll_by(&mut self, by: (f32, f32)) {
        self.scroll_to((self.scroll.0 + by.0, self.scroll.1 + by.1));
    }
    fn current_at(&self, y: f32) -> usize {
        let y = self.scroll.1 + y;
        self.tops.partition_point(|t| *t <= y).saturating_sub(1).min(self.pages.len() - 1)
    }
    /// The page that commands are about: the one in the middle.
    pub fn current(&self) -> usize {
        self.current_at(self.room.1 * 0.4)
    }
    /// What is at the top, to go back to when the size changes.
    fn anchor(&self) -> (usize, f32) {
        let i = self.current_at(1.);
        (i, self.tops.get(i).map_or(0., |t| (self.scroll.1 - t) / (self.pages[i].size().1 * self.scale(i)).max(1.)))
    }
    fn go_to(&mut self, (i, part): (usize, f32)) {
        let i = i.min(self.pages.len() - 1);
        let to = self.tops[i] + part.max(0.) * self.pages[i].size().1 * self.scale(i);
        self.scroll_to((self.scroll.0, to));
    }
    pub fn go_page(&mut self, i: usize) {
        self.go_to((i, 0.));
    }
    /// Where the page is in the window.
    fn area(&self, i: usize) -> Area {
        let (w, h) = self.pages[i].size();
        let s = self.scale(i);
        let (w, h) = ((w * s).round(), (h * s).round());
        let x = ((self.extent().0 - w) / 2.).round() - self.scroll.0;
        let y = self.tops[i].round() - self.scroll.1;
        [x, y, x + w, y + h]
    }
    /// The page at a place, and where that is on it.
    fn at(&self, p: (f32, f32)) -> (usize, (f32, f32)) {
        let i = self.current_at(p.1);
        let (a, s) = (self.area(i), self.scale(i));
        (i, ((p.0 - a[0]) / s, (p.1 - a[1]) / s))
    }
    /// From points on a page as it is shown.
    pub fn window(&self, i: usize, r: Area) -> Area {
        let (a, s) = (self.area(i), self.scale(i));
        [a[0] + r[0] * s, a[1] + r[1] * s, a[0] + r[2] * s, a[1] + r[3] * s]
    }
    fn visible(&self) -> std::ops::Range<usize> {
        self.current_at(0.)..self.current_at(self.room.1) + 1
    }

    // ----- Showing ------------------------------------------------------------------

    /// Takes what the threads have ready. True if something is to be shown.
    pub fn update(&mut self) -> bool {
        let mut new = false;
        while let Ok(news) = self.news.1.try_recv() {
            new = true;
            match news {
                News::Page(id, drawn) => drop(self.drawn.insert(id, drawn)),
                News::Found(n, found) if n == self.search.load(Ordering::Relaxed) => {
                    self.searching = false;
                    match found {
                        Some(found) => self.show_found(found),
                        None => self.todo.push(Do::Say("The text wasn't found.".into())),
                    }
                }
                News::Found(..) => {}
            }
        }
        new
    }
    /// What the window shows, with pixels that are blue first.
    pub fn paint(&mut self) -> Pixmap {
        let mut out = Pixmap::new(self.room.0 as u32, self.room.1 as u32).unwrap_or_else(|| Pixmap::new(1, 1).expect("a pixel"));
        let back = paint(self.back, 1.);
        if let tiny_skia::Shader::SolidColor(c) = back.shader {
            out.fill(c);
        }
        let mut ask = vec![];
        let seen = self.visible();
        for i in seen.start.saturating_sub(1)..(seen.end + 1).min(self.pages.len()) {
            let page = &self.pages[i];
            let (w, h) = page.size();
            // No finer than there is memory for.
            let fine = self.scale(i).min((MOST / (w * h).max(1.)).sqrt());
            if self.drawn.get(&page.id).is_none_or(|d| d.revision != self.order || (d.scale - fine).abs() > 1e-4) {
                ask.push((i, (page.clone(), fine, self.order)));
            }
            if !seen.contains(&i) {
                continue;
            }
            let a = self.area(i);
            if let Some(r) = Rect::from_ltrb(a[0], a[1], a[2].max(a[0] + 1.), a[3].max(a[1] + 1.)) {
                out.fill_rect(r, &Paint { anti_alias: false, ..paint(0xffffff, 1.) }, Transform::identity(), None);
            }
            if let Some(d) = self.drawn.get(&page.id) {
                lay(&mut out, &d.map, a);
            }
            // The window stays whatever happens here.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.paint_marks(&mut out.as_mut(), i)));
        }
        // What is in sight comes first, from the top.
        ask.sort_unstable_by_key(|(i, _)| (!seen.contains(i), *i));
        let (lock, wake) = &*self.wanted;
        if let Ok(mut wanted) = lock.lock() {
            let now = wanted.now;
            wanted.pages = ask.into_iter().map(|a| a.1).filter(|a| now != Some((a.0.id, a.1, a.2))).rev().collect();
            wanted.doc = Some(self.doc.clone());
        }
        wake.notify_one();
        let near = seen.start.saturating_sub(2)..seen.end + 2;
        let keep: Vec<u32> = near.filter_map(|i| self.pages.get(i)).map(|p| p.id).collect();
        self.drawn.retain(|id, _| keep.contains(id));
        out
    }
    fn paint_marks(&self, out: &mut PixmapMut, i: usize) {
        let page = &self.pages[i];
        let mut fill = |a: Area, c: u32, alpha: f32, mode: BlendMode| {
            // On whole pixels: tiny-skia can't draw all thin ones smoothly.
            let a = a.map(f32::round);
            if let Some(r) = Rect::from_ltrb(a[0], a[1], a[2].max(a[0] + 1.), a[3].max(a[1] + 1.)) {
                out.fill_rect(r, &Paint { blend_mode: mode, anti_alias: false, ..paint(c, alpha) }, Transform::identity(), None);
            }
        };
        // Fields that can be filled in are easier to see so, if they have no
        // color of their own.
        let plain = |id: u32| !self.doc.of(&self.doc.object(id).dict(), "MK").dict().has("BG") && edit::field(&self.doc, id).is_some_and(|f| f != Field::Password);
        for item in edit::items(&self.doc, page).iter().filter(|t| t.kind == "Widget" && plain(t.id)) {
            fill(self.window(i, item.area), 0xdce8ff, 1., BlendMode::Multiply);
        }
        if let (Some((p, a, b)), Some(d)) = (self.selected, self.drawn.get(&page.id)) {
            if p == i {
                let some = d.letters.get(a.min(b)..=a.max(b).min(d.letters.len().saturating_sub(1))).unwrap_or(&[]);
                let c = if matches!(self.drag, Some(Drag::Letters(..))) && self.tool == Tool::Highlight { self.highlighter } else { 0x9cc3ff };
                for r in edit::rows(some) {
                    fill(self.window(i, edit::shown(page, r)), c, 1., BlendMode::Multiply);
                }
            }
        }
        if let (Some((p, id)), Some(item)) = (self.item, self.item.and_then(|s| edit::items(&self.doc, page).into_iter().find(|t| t.id == s.1))) {
            if p == i {
                let by = match &self.drag {
                    Some(Drag::Item(_, d, from, to)) if *d == id => (to.0 - from.0, to.1 - from.1),
                    _ => (0., 0.),
                };
                let r = item.area;
                let a = self.window(i, [r[0] + by.0, r[1] + by.1, r[2] + by.0, r[3] + by.1]);
                let (d, t) = (2. * self.dpi, 1.5 * self.dpi);
                let a = [a[0] - d, a[1] - d, a[2] + d, a[3] + d];
                for e in [[a[0], a[1], a[2], a[1] + t], [a[0], a[3] - t, a[2], a[3]], [a[0], a[1], a[0] + t, a[3]], [a[2] - t, a[1], a[2], a[3]]] {
                    fill(e, ACCENT, 1., BlendMode::SourceOver);
                }
            }
        }
        if let Some(Drag::Pen(p, points)) = &self.drag {
            if *p == i {
                let (a, s) = (self.area(i), self.scale(i));
                let mut path = PathBuilder::new();
                for (n, p) in points.iter().enumerate() {
                    let (x, y) = (a[0] + p.0 * s, a[1] + p.1 * s);
                    if n == 0 { path.move_to(x, y) } else { path.line_to(x, y) }
                }
                if let Some(path) = path.finish() {
                    let stroke = Stroke { width: self.pen * s, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
                    out.stroke_path(&path, &paint(self.ink, 1.), &stroke, Transform::identity(), None);
                }
            }
        }
    }

    // ----- Changes ------------------------------------------------------------------

    /// Makes a change that can be undone. `right` is what its author has to
    /// allow (`Doc::allows`). The change can tell what it made.
    fn change(&mut self, right: u32, f: &mut dyn FnMut(&mut Doc, &mut Engine, &[Page]) -> Result<Option<u32>>) -> Option<Option<u32>> {
        if !self.doc.allows(right) && !(right == 9 && self.doc.allows(6)) {
            self.todo.push(Do::Say("The author of this PDF doesn't allow this change. Open it with the owner's password to make it.".into()));
            return None;
        }
        let mut doc = self.doc.clone();
        // Whatever goes wrong in here, the document stays as it was.
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut doc, &mut self.engine, &self.pages))).unwrap_or_else(|_| {
            self.engine = Engine::new()?;
            Err("This change didn't work, so the PDF is as it was.".into())
        });
        match done {
            Err(e) => {
                self.todo.push(Do::Say(e));
                None
            }
            Ok(made) => {
                self.keep_moment(doc);
                Some(made)
            }
        }
    }
    fn keep_moment(&mut self, doc: Doc) {
        self.past.push(Moment { doc: std::mem::replace(&mut self.doc, doc), order: self.order });
        self.next.clear();
        self.orders += 1;
        self.order = self.orders;
        self.changed();
    }
    fn changed(&mut self) {
        // What is being looked for is in the document as it was.
        if self.searching {
            self.search.fetch_add(1, Ordering::Relaxed);
            self.searching = false;
        }
        let at = self.anchor();
        let was: HashMap<u32, (f32, f32)> = self.drawn.keys().filter_map(|id| self.pages.iter().find(|p| p.id == *id)).map(|p| (p.id, p.size())).collect();
        (self.pages, self.whole) = self.doc.page_list();
        // The picture of a page that was turned doesn't fit it now.
        for p in self.pages.iter().filter(|p| was.get(&p.id).is_some_and(|s| *s != p.size())) {
            self.drawn.remove(&p.id);
        }
        self.selected = None;
        let there = |(_, id): (usize, u32)| {
            let i = self.pages.iter().position(|p| self.doc.of(&p.dict, "Annots").array().iter().any(|o| matches!(o, Obj::Ref(n, _) if *n == id)))?;
            Some((i, id))
        };
        self.item = self.item.and_then(there);
        self.place();
        self.go_to(at);
    }
    fn step(&mut self, back: bool) {
        let from = if back { &mut self.past } else { &mut self.next };
        let Some(m) = from.pop() else { return };
        let now = Moment { doc: std::mem::replace(&mut self.doc, m.doc), order: std::mem::replace(&mut self.order, m.order) };
        if back { &mut self.next } else { &mut self.past }.push(now);
        if !self.dirty() {
            // It is as it was saved: a copy of what was undone must not come
            // back.
            self.recovery.clear();
        }
        self.changed();
    }
    /// A page's letters as they are now.
    fn letters(&mut self, i: usize) -> Arc<Vec<Letter>> {
        let page = &self.pages[i];
        if let Some(d) = self.drawn.get(&page.id).filter(|d| d.revision == self.order) {
            return d.letters.clone();
        }
        Arc::new(draw_page(&mut self.engine, &self.doc, page, 0.).1)
    }
    pub fn command(&mut self, cmd: Cmd) {
        self.command_at(cmd, self.current())
    }
    /// Does a command for a page.
    pub fn command_at(&mut self, cmd: Cmd, i: usize) {
        match cmd {
            Cmd::Undo | Cmd::Redo => self.step(cmd == Cmd::Undo),
            Cmd::Use(tool) => {
                // The same one again puts it away.
                let tool = if self.tool == tool { Tool::Select } else { tool };
                self.tool = tool;
                self.item = None;
                match tool {
                    // What is selected already.
                    Tool::Highlight if self.selected.is_some() => {
                        self.mark(Mark::Highlight);
                        self.tool = Tool::Select;
                    }
                    Tool::Select | Tool::Highlight => {}
                    _ => self.selected = None,
                }
            }
            Cmd::Underline => self.mark(Mark::Underline),
            Cmd::Strike => self.mark(Mark::Strike),
            Cmd::Color(c) => {
                self.color = c;
                self.restyle();
            }
            Cmd::Marker(c) => {
                self.highlighter = c;
                if self.selected.is_some() {
                    self.mark(Mark::Highlight);
                    self.tool = Tool::Select;
                }
            }
            Cmd::Ink(c) => self.ink = c,
            Cmd::Font(name) => {
                self.face.0 = name.into();
                self.restyle();
            }
            Cmd::Bold => {
                self.face.1 = !self.face.1;
                self.restyle();
            }
            Cmd::Italic => {
                self.face.2 = !self.face.2;
                self.restyle();
            }
            Cmd::Size(s) => {
                self.size = s as f32;
                self.restyle();
            }
            Cmd::Pen(p) => self.pen = p as f32,
            Cmd::Delete => {
                if let Some((i, id)) = self.item.take() {
                    self.change(6, &mut |doc, _, pages| {
                        edit::remove(doc, &pages[i], id);
                        Ok(None)
                    });
                }
            }
            Cmd::TurnLeft | Cmd::TurnRight => drop(self.change(11, &mut |doc, _, pages| {
                edit::turn(doc, &pages[i], if cmd == Cmd::TurnLeft { -90 } else { 90 });
                Ok(None)
            })),
            Cmd::PageUp | Cmd::PageDown | Cmd::DeletePage if self.can_at(cmd, i) => {
                let mut order: Vec<usize> = (0..self.pages.len()).collect();
                let to = match cmd {
                    Cmd::PageUp => i - 1,
                    Cmd::PageDown => i + 1,
                    _ => {
                        order.remove(i);
                        i
                    }
                };
                if cmd != Cmd::DeletePage {
                    order.swap(i, to);
                }
                if self.change(11, &mut |doc, _, _| {
                    doc.arrange(&order)?;
                    Ok(None)
                }).is_some() {
                    self.go_page(to);
                }
            }
            Cmd::SelectAll => {
                let n = self.letters(i).len();
                self.selected = n.checked_sub(1).map(|last| (i, 0, last));
            }
            Cmd::Larger => self.zoom_by(1.25, None),
            Cmd::Smaller => self.zoom_by(0.8, None),
            Cmd::ActualSize => self.set_zoom(Zoom::At(1.)),
            Cmd::FitWidth => self.set_zoom(Zoom::Width),
            Cmd::FitPage => {
                self.set_zoom(Zoom::Page);
                self.go_page(i);
            }
            _ => {}
        }
    }
    fn set_zoom(&mut self, zoom: Zoom) {
        let at = self.anchor();
        self.zoom = zoom;
        self.place();
        self.go_to(at);
    }
    /// Zooms around a place, or the middle.
    pub fn zoom_by(&mut self, by: f32, at: Option<(f32, f32)>) {
        let at = at.unwrap_or((self.room.0 / 2., self.room.1 / 2.));
        let (i, p) = self.at(at);
        let now = self.scale(i) / (self.dpi * 96. / 72.);
        self.zoom = Zoom::At((now * by).clamp(0.1, 6.));
        self.place();
        let (a, s) = (self.area(i), self.scale(i));
        self.scroll_by((a[0] + p.0 * s - at.0, a[1] + p.1 * s - at.1));
    }
    fn mark(&mut self, kind: Mark) {
        let Some((i, a, b)) = self.selected.take() else { return };
        let letters = self.letters(i);
        let some = letters.get(a.min(b)..=a.max(b)).unwrap_or(&[]);
        let rows = edit::rows(some);
        let c = color(if kind == Mark::Highlight { self.highlighter } else { self.color });
        self.change(6, &mut |doc, _, pages| edit::mark(doc, &pages[i], &rows, kind, c).map(|_| None));
    }
    /// Gives a selected text the color and size that were chosen.
    fn restyle(&mut self) {
        let Some((i, id)) = self.item else { return };
        let Some(item) = self.items(i).into_iter().find(|t| t.id == id && t.kind == "FreeText") else { return };
        let look = self.look();
        self.change(6, &mut |doc, engine, pages| {
            let text = edit::text_of(doc, id).0;
            edit::put_text(doc, engine, &pages[i], (item.area[0], item.area[1]), &text, &look, Some(id))
        });
    }
    fn take_look(&mut self, look: edit::Look) {
        self.color = look.color.iter().fold(0, |n, v| n << 8 | (v * 255.).round() as u32);
        (self.size, self.face) = (look.size, look.face);
    }
    fn look(&self) -> edit::Look {
        edit::Look { face: self.face.clone(), size: self.size, color: color(self.color) }
    }
    fn items(&self, i: usize) -> Vec<edit::Item> {
        edit::items(&self.doc, &self.pages[i])
    }

    // ----- The mouse ------------------------------------------------------------------

    fn letter_at(&mut self, i: usize, p: (f32, f32), near: bool) -> Option<usize> {
        let page = self.pages[i].clone();
        let (x, y) = edit::to_page(&page, p);
        let letters = self.letters(i);
        let away = |l: &Letter| {
            let dx = (l.area[0] - x).max(x - l.area[2]).max(0.);
            let dy = (l.area[1] - y).max(y - l.area[3]).max(0.);
            // The same line counts for more than what is above or below.
            if l.along.0.abs() > 0.5 { dx + dy * 6. } else { dy + dx * 6. }
        };
        let (n, best) = letters.iter().enumerate().filter(|l| !l.1.text.is_empty()).map(|(n, l)| (n, away(l))).min_by(|a, b| a.1.total_cmp(&b.1))?;
        (near || best < 3.).then_some(n)
    }
    /// The button goes down. `twice` for a double click.
    pub fn press(&mut self, at: (f32, f32), twice: bool) {
        let (i, p) = self.at(at);
        let on_page = (0. ..=self.pages[i].size().0).contains(&p.0) && (0. ..=self.pages[i].size().1).contains(&p.1);
        self.selected = None;
        let item = edit::item_at(&self.doc, &self.pages[i], p).filter(|_| on_page);
        if let Some(item) = item.clone().filter(|t| t.kind == "Widget" && self.tool != Tool::Draw) {
            self.item = None;
            return self.use_field(i, item);
        }
        match self.tool {
            Tool::Select => {
                let link = item.clone().filter(|t| t.kind == "Link");
                self.item = item.filter(|t| t.kind != "Link").map(|t| (i, t.id));
                if let Some(link) = link {
                    return self.follow(link.id);
                }
                if let Some((_, id)) = self.item {
                    let kind = self.items(i).into_iter().find(|t| t.id == id).map(|t| t.kind).unwrap_or_default();
                    if kind == "FreeText" {
                        // The font tools show how it looks, and change just what is chosen.
                        let look = edit::text_of(&self.doc, id).1;
                        self.take_look(look);
                    }
                    if twice && kind == "FreeText" {
                        return self.enter_text(i, p, Some(id));
                    }
                    if matches!(kind.as_str(), "FreeText" | "Ink" | "Stamp") {
                        self.drag = Some(Drag::Item(i, id, p, p));
                    }
                    return;
                }
                if let Some(n) = self.letter_at(i, p, twice) {
                    if twice {
                        self.select_word(i, n);
                    } else {
                        self.drag = Some(Drag::Letters(i, n));
                    }
                }
            }
            Tool::Highlight => {
                if let Some(n) = self.letter_at(i, p, true).filter(|_| on_page) {
                    self.drag = Some(Drag::Letters(i, n));
                }
            }
            Tool::Draw if on_page => self.drag = Some(Drag::Pen(i, vec![p])),
            Tool::AddText if on_page => {
                let old = item.filter(|t| t.kind == "FreeText").map(|t| t.id);
                let p = if old.is_some() { p } else { (p.0, p.1 - self.size * 0.7) };
                self.enter_text(i, p, old);
            }
            Tool::EditText if on_page => {
                if let Some(id) = item.filter(|t| t.kind == "FreeText").map(|t| t.id) {
                    return self.enter_text(i, p, Some(id));
                }
                let letters = self.letters(i);
                match edit::line_at(&self.pages[i], &letters, p) {
                    None => {}
                    Some(Err(e)) => self.todo.push(Do::Say(e)),
                    Some(Ok(line)) => {
                        let a = self.window(i, edit::shown(&self.pages[i], line.area));
                        let more = (a[3] - a[1]) * 0.25;
                        let entry = Entry { area: [a[0] - more, a[1] - more, (a[2] + (a[2] - a[0]) * 0.25 + more * 8.).min(self.room.0.max(a[2])), a[3] + more], text: line.text.clone(), size: line.size * self.scale(i), lines: false, options: vec![], at: None, face: edit::usual() };
                        self.entering = Some(Entering::Line(i, line.into()));
                        self.todo.push(Do::Enter(entry));
                    }
                }
            }
            _ => {}
        }
    }
    pub fn moved(&mut self, at: (f32, f32)) -> bool {
        let Some(drag) = &self.drag else { return false };
        let i = match drag {
            Drag::Letters(i, _) | Drag::Pen(i, _) | Drag::Item(i, ..) => *i,
        };
        let (a, s) = (self.area(i), self.scale(i));
        let p = ((at.0 - a[0]) / s, (at.1 - a[1]) / s);
        let near = if matches!(drag, Drag::Letters(..)) { self.letter_at(i, p, true) } else { None };
        match self.drag.as_mut() {
            Some(Drag::Letters(_, from)) => self.selected = near.map(|n| (i, *from, n)),
            Some(Drag::Pen(_, points)) => points.push(p),
            Some(Drag::Item(.., to)) => *to = p,
            None => {}
        }
        true
    }
    pub fn release(&mut self) {
        match self.drag.take() {
            Some(Drag::Letters(..)) if self.tool == Tool::Highlight => self.mark(Mark::Highlight),
            Some(Drag::Pen(i, points)) => {
                let (pen, c) = (self.pen, color(self.ink));
                self.change(6, &mut |doc, _, pages| edit::draw(doc, &pages[i], std::slice::from_ref(&points), pen, c).map(|_| None));
            }
            Some(Drag::Item(i, id, from, to)) => {
                let by = (to.0 - from.0, to.1 - from.1);
                if length(by.0, by.1) * self.scale(i) > 3. * self.dpi {
                    self.change(6, &mut |doc, _, pages| {
                        edit::shift(doc, &pages[i], id, by);
                        Ok(None)
                    });
                }
            }
            _ => {}
        }
    }
    /// Whether what is under the mouse can be clicked, or its text selected.
    pub fn over(&mut self, at: (f32, f32)) -> (bool, bool) {
        let (i, p) = self.at(at);
        let item = edit::item_at(&self.doc, &self.pages[i], p);
        let link = item.as_ref().is_some_and(|t| t.kind == "Link" || t.kind == "Widget" && edit::field(&self.doc, t.id).is_some());
        let text = match self.tool {
            Tool::Draw => false,
            Tool::AddText => true,
            _ => {
                let q = edit::to_page(&self.pages[i], p);
                item.is_none() && self.drawn.get(&self.pages[i].id).is_some_and(|d| d.letters.iter().any(|l| (l.area[0]..=l.area[2]).contains(&q.0) && (l.area[1]..=l.area[3]).contains(&q.1)))
            }
        };
        (link, text)
    }
    fn select_word(&mut self, i: usize, n: usize) {
        let letters = self.letters(i);
        let all = flow(&letters);
        let Some(at) = all.iter().position(|(t, k)| *k == n && !t.trim().is_empty()) else { return };
        let word = |k: &usize| all[*k].0.chars().all(char::is_alphanumeric);
        let from = (0..=at).rev().take_while(word).last().unwrap_or(at);
        let to = (at..all.len()).take_while(word).last().unwrap_or(at);
        self.selected = Some((i, all[from].1, all[to].1));
    }
    fn follow(&mut self, id: u32) {
        let d = self.doc.object(id).dict();
        let action = self.doc.of(&d, "A").dict();
        if self.doc.of(&action, "S").as_name() == "URI" {
            return self.todo.push(Do::Link(self.doc.of(&action, "URI").string()));
        }
        let mut to = if d.has("Dest") { self.doc.of(&d, "Dest") } else { self.doc.of(&action, "D") };
        if matches!(to, Obj::Name(_) | Obj::Str(_)) {
            to = self.named(&to);
        }
        if let Obj::Dict(d) = &to {
            to = self.doc.of(d, "D");
        }
        if let Some(Obj::Ref(id, _)) = to.array().first() {
            if let Some(i) = self.pages.iter().position(|p| p.id == *id) {
                self.go_page(i);
            }
        }
    }
    /// The place that has a name.
    fn named(&self, name: &Obj) -> Obj {
        let catalog = self.doc.catalog().1;
        if let Obj::Name(n) = name {
            return self.doc.of(&self.doc.of(&catalog, "Dests").dict(), n);
        }
        let mut nodes = vec![self.doc.of(&self.doc.of(&catalog, "Names").dict(), "Dests").dict()];
        for _ in 0..5000 {
            let Some(node) = nodes.pop() else { break };
            if let Some(pair) = self.doc.of(&node, "Names").array().chunks_exact(2).find(|p| self.doc.get(&p[0]).bytes() == name.bytes()) {
                return self.doc.get(&pair[1]);
            }
            nodes.extend(self.doc.of(&node, "Kids").array().iter().map(|k| self.doc.get(k).dict()));
        }
        Obj::Null
    }

    // ----- Typing ------------------------------------------------------------------

    /// The answer to the last question was yes.
    pub fn agreed(&mut self) {
        self.one_form = true;
        if let Some((i, item)) = self.asked.take() {
            self.use_field(i, item);
        }
    }
    fn use_field(&mut self, i: usize, item: edit::Item) {
        let what = edit::field(&self.doc, item.id);
        if what.as_ref().is_some_and(|f| !matches!(f, Field::Password | Field::Several)) && !self.one_form && edit::is_double(&self.doc) {
            self.asked = Some((i, item));
            self.todo.push(Do::Ask("This form is in the PDF twice: as a plain form, and as an Adobe XFA form, which Wordpad++ can't fill in.\n\nFilling it in here keeps the plain one only. What just the XFA form has, such as calculations or extra pages, is lost when you save. To keep the original, use Save as with another name.".into(), "Fill in"));
            return;
        }
        let area = self.window(i, item.area);
        let high = area[3] - area[1];
        let size = |lines: bool| if lines { (12. * self.scale(i)).min(high * 0.7) } else { (high * 0.62).min(24. * self.scale(i)) };
        let entry = match what {
            None => return,
            Some(Field::Password) => {
                self.todo.push(Do::Say(edit::NO_PASSWORDS.into()));
                return;
            }
            Some(Field::Check(_)) => {
                self.fill(&mut |doc, _| edit::toggle(doc, item.id));
                return;
            }
            Some(Field::Several) => {
                self.todo.push(Do::Say("Several can be chosen from this list, which Wordpad++ can't do. It stays as it is.".into()));
                return;
            }
            Some(Field::Text { value, lines, .. }) => Entry { area, text: value, size: size(lines), lines, options: vec![], at: None, face: edit::usual() },
            Some(Field::Choice { value, options, at }) => Entry { area, text: value, size: size(false), lines: false, options: options.into_iter().map(|o| o.1).collect(), at, face: edit::usual() },
        };
        self.entering = Some(Entering::Field(item.id));
        self.todo.push(Do::Enter(entry));
    }
    /// Changes a field of a form.
    fn fill(&mut self, f: &mut dyn FnMut(&mut Doc, &mut Engine) -> Result<()>) {
        let one = self.one_form;
        self.change(9, &mut |doc, engine, _| {
            if one && edit::is_double(doc) {
                edit::make_plain(doc);
            }
            f(doc, engine).map(|_| None)
        });
    }
    fn enter_text(&mut self, i: usize, p: (f32, f32), old: Option<u32>) {
        let (mut text, mut area) = (String::new(), [p.0, p.1, p.0 + 240., p.1 + self.size * 3.]);
        let mut size = self.size;
        if let (Some(id), Some(item)) = (old, old.and_then(|id| self.items(i).into_iter().find(|t| t.id == id))) {
            let look;
            (text, look) = edit::text_of(&self.doc, id);
            size = look.size;
            self.take_look(look);
            let a = item.area;
            area = [a[0], a[1], (a[2] + size * 6.).max(a[0] + 120.), a[3] + size * 1.5];
        }
        let place = (area[0], area[1]);
        let area = self.window(i, area);
        self.entering = Some(Entering::Text(i, place, old));
        self.todo.push(Do::Enter(Entry { area, text, size: size * self.scale(i), lines: true, options: vec![], at: None, face: self.face.clone() }));
    }
    /// What was typed, or None if that was canceled.
    pub fn entered(&mut self, text: Option<&str>) {
        let (Some(what), Some(text)) = (self.entering.take(), text) else { return };
        let text = text.replace("\r\n", "\n");
        match what {
            Entering::Text(i, at, old) => {
                let look = self.look();
                if text.trim().is_empty() && old.is_none() || old.is_some_and(|id| edit::text_of(&self.doc, id) == (text.clone(), look.clone())) {
                    return;
                }
                let done = self.change(6, &mut |doc, engine, pages| edit::put_text(doc, engine, &pages[i], at, text.trim_end(), &look, old));
                if let Some(Some(id)) = done {
                    self.item = Some((i, id));
                }
                self.tool = Tool::Select;
            }
            Entering::Line(i, line) if text != line.text => {
                let other = self.change(4, &mut |doc, engine, pages| edit::change_line(doc, engine, &pages[i], &line, &text).map(|other| other.then_some(1)));
                if other == Some(Some(1)) {
                    self.todo.push(Do::Say("The font of this text doesn't have all of these letters, so some are in a similar one.".into()));
                }
            }
            Entering::Line(..) => {}
            Entering::Field(id) => match edit::field(&self.doc, id) {
                Some(Field::Choice { options, at, .. }) if !options.is_empty() => {
                    if let Some(n) = text.parse().ok().filter(|n| Some(*n) != at) {
                        self.fill(&mut |doc, engine| edit::choose(doc, engine, id, n));
                    }
                }
                Some(Field::Text { value, .. } | Field::Choice { value, .. }) if value == text => {}
                Some(Field::Text { most, .. }) => {
                    let text: String = text.chars().take(most.unwrap_or(usize::MAX)).collect();
                    self.fill(&mut |doc, engine| edit::fill(doc, engine, id, &text));
                }
                Some(Field::Choice { .. }) => self.fill(&mut |doc, engine| edit::fill(doc, engine, id, &text)),
                _ => {}
            },
        }
    }
    /// The pointer that is held is for something else now.
    #[cfg(not(windows))]
    pub fn let_go(&mut self) {
        if matches!(self.drag.take(), Some(Drag::Letters(..))) {
            self.selected = None;
        }
    }
    pub fn escape(&mut self) {
        self.drag = None;
        self.selected = None;
        self.item = None;
        self.tool = Tool::Select;
    }

    // ----- Text ------------------------------------------------------------------

    pub fn copied(&mut self) -> Option<String> {
        let (i, a, b) = self.selected?;
        if !self.doc.allows(5) {
            self.todo.push(Do::Say("The author of this PDF doesn't allow copying its text.".into()));
            return None;
        }
        let letters = self.letters(i);
        let text: String = flow(letters.get(a.min(b)..=a.max(b))?).into_iter().map(|p| p.0).collect();
        Some(if cfg!(windows) { text.replace('\n', "\r\n") } else { text })
    }
    /// Looks for the next one, or the one before, from what is selected.
    pub fn find(&mut self, what: &str, back: bool) {
        if what.trim().is_empty() {
            return;
        }
        let from = self.selected.map_or((self.current(), None), |s| (s.0, Some(s.1.min(s.2))));
        let n = self.search.fetch_add(1, Ordering::Relaxed) + 1;
        self.searching = true;
        let (what, doc, pages, search) = (what.to_owned(), self.doc.clone(), self.pages.clone(), self.search.clone());
        let (send, notify) = (self.news.0.clone(), self.notify.clone());
        std::thread::spawn(move || {
            let mut found = None;
            if let Ok(mut engine) = Engine::new() {
                let count = pages.len();
                // The page it starts on is looked at again at the end.
                for k in 0..=count {
                    if search.load(Ordering::Relaxed) != n {
                        return;
                    }
                    let i = (from.0 + if back { count * 2 - k } else { k }) % count;
                    let all = occurrences(&draw_page(&mut engine, &doc, &pages[i], 0.).1, &what);
                    let hit = match (k, from.1) {
                        (0, Some(at)) if back => all.iter().rev().find(|f| f.0 < at),
                        (0, Some(at)) => all.iter().find(|f| f.0 > at),
                        _ if back => all.last(),
                        _ => all.first(),
                    };
                    if let Some(hit) = hit {
                        found = Some((i, hit.0, hit.1));
                        break;
                    }
                }
            }
            let _ = send.send(News::Found(n, found));
            notify();
        });
    }
    fn show_found(&mut self, (i, a, b): (usize, usize, usize)) {
        if i >= self.pages.len() {
            return;
        }
        let letters = self.letters(i);
        self.selected = Some((i, a, b));
        let Some(l) = letters.get(a) else { return };
        let r = self.window(i, edit::shown(&self.pages[i], l.area));
        if r[1] < 0. || r[3] > self.room.1 || r[0] < 0. || r[2] > self.room.0 {
            self.scroll_by((if r[0] < 0. || r[2] > self.room.0 { r[0] - self.room.0 / 3. } else { 0. }, r[1] - self.room.1 / 3.));
        }
    }

    // ----- Saving ------------------------------------------------------------------

    /// Whether saving makes signatures in the document invalid. One that is
    /// saved as another file (`new`) is written anew, whatever was changed.
    pub fn signed(&self, new: bool) -> bool {
        (new || self.dirty()) && !self.anew && self.doc.signed()
    }
    /// What to ask before that.
    pub fn sign_question(&self, new: bool) -> (&'static str, &'static str) {
        SIGNED[if new { 1 } else if self.doc.is_relocked() { 2 } else { 0 }]
    }
    /// Saves to its file, without what was deleted or replaced (`Doc::kept`),
    /// or as another, also without what earlier versions left in it
    /// (`Doc::copied`). Where that can't be, nothing is written and the error
    /// is `KEEPS_OLD`, until the user was asked.
    pub fn save(&mut self, to: Option<&Path>) -> Result<()> {
        let anew = self.anew || to.is_some();
        let (data, clean) = if anew { self.doc.copied() } else { self.doc.kept() }?;
        let agreed = std::mem::take(&mut self.old_stays);
        if !clean && !agreed {
            return Err(KEEPS_OLD.into());
        }
        let own = to.is_none_or(|to| files::is_same(to, &self.path));
        let path = to.unwrap_or(&self.path).to_owned();
        if own { files::write_known(&path, &data, self.stamp) } else { files::write_bytes(&path, &data) }?;
        self.stamp = drafts::stamp_of(&path, &data);
        (self.path, self.anew) = (path, anew || self.doc.is_relocked());
        // That was said for this file, so it isn't asked at each save.
        self.old_stays = anew && !clean;
        self.kept = self.order;
        self.recovery.clear();
        Ok(())
    }
    /// The next save may leave in the file what was deleted.
    pub fn allow_old(&mut self) {
        self.old_stays = true;
    }
    /// Keeps a copy of unsaved changes. To be called every few seconds, and
    /// with `wait` when the computer is about to be turned off. True if there
    /// is something new to show.
    pub fn keep(&mut self, wait: bool) -> bool {
        if self.dirty() {
            return self.recovery.keep(&self.doc, self.anew, self.order, &self.path, self.stamp, wait);
        }
        self.recovery.clear();
        false
    }
    /// Whether nothing is lost if the program stops now.
    #[cfg(windows)]
    pub fn safe(&self) -> bool {
        !self.dirty() || self.recovery.on && !self.recovery.failed
    }
    /// Whether the window can close. With Auto save on, changes are saved;
    /// otherwise, or if that goes wrong, the user has to be asked, with what
    /// went wrong. A signature isn't given up without a question.
    pub fn finish(&mut self) -> std::result::Result<(), Option<String>> {
        if !self.dirty() {
            // A copy of what was undone since must not come back.
            self.recovery.clear();
            return Ok(());
        }
        if !self.recovery.on || self.signed(false) {
            return Err(None);
        }
        self.save(None).map_err(Some)
    }
    /// The changes aren't wanted.
    pub fn discard(&mut self) {
        self.recovery.clear();
    }

    // ----- Printing ------------------------------------------------------------------

    /// How many pages there are to print, or why they can't be.
    pub fn printable(&self) -> Result<usize> {
        if self.doc.allows(3) { Ok(self.pages.len()) } else { Err("The author of this PDF doesn't allow printing it.".into()) }
    }
    /// A page for paper with this much room, in points: a picture with this
    /// many dots for an inch, and where it goes. It is turned if that fits
    /// better, and made smaller if it has to be, but never larger.
    pub fn printed(&mut self, i: usize, room: (f32, f32), dpi: f32) -> Result<(Pixmap, Area)> {
        let page = self.pages.get(i).ok_or("This page isn't there.")?;
        let failed = || format!("Page {} can't be drawn.", i + 1);
        let (w, h) = page.size();
        let turn = (w > h) != (room.0 > room.1) && (w > room.0 || h > room.1);
        let (w, h) = if turn { (h, w) } else { (w, h) };
        let times = (room.0 / w).min(room.1 / h).min(1.);
        let (pw, ph) = (w * times, h * times);
        let fine = (dpi / 72. * times).min((PRINTED / (w * h).max(1.)).sqrt());
        let mut engine = Engine::new()?;
        engine.paper = true;
        let mut map = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.page(&self.doc, page, fine))).map_err(|_| failed())??.0;
        map.data_mut().chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        if turn {
            // To the side that makes it upright, where the page was turned
            // before: what was at the left goes to the top, or what was at the
            // right.
            let right = matches!(page.turn, 90 | 180);
            let (mw, mh) = (map.width() as usize, map.height() as usize);
            let from = map.data();
            let mut out = Pixmap::new(mh as u32, mw as u32).ok_or_else(failed)?;
            for (n, to) in out.data_mut().chunks_exact_mut(4).enumerate() {
                let (x, y) = (n % mh, n / mh);
                let at = if right { x * mw + mw - 1 - y } else { (mh - 1 - x) * mw + y };
                to.copy_from_slice(&from[at * 4..][..4]);
            }
            map = out;
        }
        let (x, y) = ((room.0 - pw) / 2., (room.1 - ph) / 2.);
        Ok((map, [x, y, x + pw, y + ph]))
    }
}
impl Drop for View {
    fn drop(&mut self) {
        if let Ok(mut w) = self.wanted.0.lock() {
            w.over = true;
        }
        self.search.fetch_add(1, Ordering::Relaxed);
        self.wanted.1.notify_all();
    }
}
/// Puts a drawn page where it belongs, stretched if it is of another size.
fn lay(out: &mut Pixmap, map: &Pixmap, a: Area) {
    let (w, h) = ((a[2] - a[0]) as i32, (a[3] - a[1]) as i32);
    if (map.width() as i32 - w).abs() > 1 || (map.height() as i32 - h).abs() > 1 {
        let t = Transform::from_row(w as f32 / map.width() as f32, 0., 0., h as f32 / map.height() as f32, a[0], a[1]);
        out.draw_pixmap(0, 0, map.as_ref(), &PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() }, t, None);
        return;
    }
    // Line by line is much faster.
    let (x, y, wide) = (a[0] as i32, a[1] as i32, out.width() as i32);
    let (from, to) = (x.max(0), (x + map.width() as i32).min(wide));
    if from >= to {
        return;
    }
    let len = (to - from) as usize * 4;
    let rows = (y.max(0))..(y + map.height() as i32).min(out.height() as i32);
    for row in rows {
        let source = ((row - y) as usize * map.width() as usize + (from - x) as usize) * 4;
        let target = (row as usize * wide as usize + from as usize) * 4;
        out.data_mut()[target..target + len].copy_from_slice(&map.data()[source..source + len]);
    }
}
/// Draws pages until the window is closed.
fn work(wanted: &(Mutex<Wanted>, Condvar), send: &Sender<News>, notify: &dyn Fn()) {
    let Ok(mut engine) = Engine::new() else { return };
    loop {
        let (doc, (page, scale, revision)) = {
            let Ok(mut w) = wanted.0.lock() else { return };
            w.now = None;
            loop {
                if w.over {
                    return;
                }
                if let (Some(doc), Some(next)) = (w.doc.clone(), w.pages.pop()) {
                    w.now = Some((next.0.id, next.1, next.2));
                    break (doc, next);
                }
                w = match wanted.1.wait(w) {
                    Ok(w) => w,
                    Err(_) => return,
                };
            }
        };
        let (map, letters) = draw_page(&mut engine, &doc, &page, scale);
        if send.send(News::Page(page.id, Drawn { map: map.into(), letters: letters.into(), scale, revision })).is_err() {
            return;
        }
        notify();
    }
}
