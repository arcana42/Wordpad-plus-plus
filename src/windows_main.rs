// Windows crate root, included from main.rs. Uses Rich Edit, GDI and GDI+.
// The document modules shared with Linux are declared in main.rs.
mod autosave;
mod edit;
mod frame;
mod layout;
mod links;
// Embedded files in OneNote pages; the Windows editor reads the rest itself.
#[path = "linux/package.rs"]
#[allow(dead_code)]
mod package;
mod print;
mod raster;
mod scroll;
mod structure;
mod theme;
mod tools;
mod ui;
use frame::*;

use edit::Editor;
use crypt::Password;
use files::{extension, Content};
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::Arc,
    thread::JoinHandle,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{LibraryLoader::*, Ole::*},
        UI::{
            Controls::{Dialogs::*, *},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            Shell::{DragAcceptFiles, DragFinish, DragQueryFileW},
            WindowsAndMessaging::*,
        },
    },
};

/// Show just the major and minor version.
fn version() -> String {
    let v = env!("CARGO_PKG_VERSION");
    v.splitn(3, '.').take(2).collect::<Vec<_>>().join(".")
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn unwide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&v| v == 0).unwrap_or(s.len())])
}
fn ptr<T>(v: &T) -> isize {
    v as *const T as _
}
fn mut_ptr<T>(v: &mut T) -> isize {
    v as *mut T as _
}
fn rgb(hex: u32) -> u32 {
    hex.swap_bytes() >> 8
}
unsafe fn window_text(h: HWND) -> String {
    let mut buf = vec![0; GetWindowTextLengthW(h) as usize + 1];
    let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as _);
    String::from_utf16_lossy(&buf[..n as usize])
}

const FILE: u16 = 1;
const VIEW: u16 = 3;
const NEW: u16 = 4;
const NEW_NOTEBOOK: u16 = 43;
const OPEN: u16 = 5;
const SAVE: u16 = 6;
const AS: u16 = 7;
const PDF: u16 = 8;
const PRINT: u16 = 9;
const EXIT: u16 = 10;
const UNDO: u16 = 11;
const REDO: u16 = 12;
const CUT: u16 = 13;
const COPY: u16 = 14;
const PASTE: u16 = 15;
const ALL: u16 = 16;
const FIND: u16 = 17;
const NEXT: u16 = 18;
const REPLACE: u16 = 19;
const HIDE: u16 = 20;
const FONT: u16 = 21;
const SIZE: u16 = 22;
const BOLD: u16 = 23;
const ITALIC: u16 = 24;
const UNDER: u16 = 25;
const STRIKE: u16 = 26;
const COLOR: u16 = 27;
const MARK: u16 = 28;
const LEFT: u16 = 29;
const CENTER: u16 = 30;
const RIGHT: u16 = 31;
const JUSTIFY: u16 = 32;
const BULLET: u16 = 33;
const INDENT: u16 = 34;
const OUTDENT: u16 = 35;
const MINUS: u16 = 36;
const PLUS: u16 = 37;
const RESET: u16 = 38;
const RULER: u16 = 39;
/// Posted when the box for renaming a tab loses the focus.
const RENAME_DONE: u32 = WM_APP + 41;
const SYNC_TIMER: usize = 62;
const TOAST_TIMER: usize = 63;
const WATCH_TIMER: usize = 64;
const OBJECTS: u16 = 40;
const DIALOG: u16 = 41;
const ABOUT: u16 = 42;
use crate::shared::{FONTS, SIZES};

enum Action {
    New,
    /// A new notebook, in notebook mode with its tabs.
    NewNotebook,
    Open(PathBuf),
    /// An earlier version of a document, opened as unsaved changes to it.
    OpenVersion(PathBuf, history::Version),
    Close,
}
enum Task {
    /// Reading a document, with its password once it has been asked for.
    Read(Option<Password>),
    /// Reading a version of the document at `doc`.
    ReadVersion { doc: PathBuf, version: history::Version, password: Option<Password> },
    Write(Option<Action>),
    Pdf,
}
enum Outcome {
    Open(Content, Option<Vec<u8>>),
    Notebook(Vec<onenote::Section>),
    Vault(obsidian::Opened),
    /// `kept`: the version history has what the file held before.
    Saved { preserved: bool, saved: files::Saved },
    ConfirmRebuild(Content),
    /// Another program has written the file since it was opened: nothing was
    /// saved yet.
    Changed(Content, Option<Arc<preserve::Source>>),
}
/// Reads any file Wordpad++ can open.
fn read_any(path: &std::path::Path, password: Option<&Password>) -> files::Result<Outcome> {
    if let Some(notebook) = onenote::open(path, password) {
        return notebook.map(Outcome::Notebook);
    }
    // A vault folder, or a note inside one, opens the whole vault.
    if let Some(vault) = obsidian::open(path) {
        return vault.map(Outcome::Vault);
    }
    files::open_with(path, password).map(|(c, b)| Outcome::Open(c, b))
}
/// The selection in an editor and how far it is scrolled.
struct Place(edit::Range, (i32, i32));
impl Place {
    unsafe fn of(e: Editor) -> Self {
        Self(e.selection(), e.scroll())
    }
    /// Goes there in the document as it is now, or to its end.
    unsafe fn give(self, e: Editor) {
        e.msg(EM_SETSEL, self.0.start.max(0) as _, self.0.end.max(0) as _);
        let mut to = POINT { x: self.1 .0, y: self.1 .1 };
        e.msg(WM_USER + 222, 0, mut_ptr(&mut to)); // EM_SETSCROLLPOS
    }
}
struct Job {
    path: PathBuf,
    task: Task,
    /// With what the document's file was when it was read, or is now that it
    /// is saved.
    /// The last one stands for its files, looked at before they were read.
    worker: JoinHandle<files::Result<(Outcome, autosave::Stamp, Option<u64>)>>,
}
struct App {
    hwnd: HWND,
    edit: Cell<Editor>,
    caption: Cell<Caption>,
    rules: RefCell<Vec<(usize, usize, u8)>>,
    pictures: RefCell<Vec<(usize, i32, i32)>>,
    popup: RefCell<Vec<(String, bool)>>,

    dark: Cell<bool>,
    glass: Cell<Option<(i32, i32)>>,
    search: HWND,
    replace: HWND,
    search_origin: Cell<HWND>,
    small_font: HFONT,
    path: RefCell<Option<PathBuf>>,
    objects: RefCell<layout::Objects>,
    source: RefCell<Option<Arc<preserve::Source>>>,
    job: RefCell<Option<Job>>,
    hover: Cell<u16>,
    ribbon_snapshot: Cell<Option<(edit::Format, edit::Para)>>,
    zoom: Cell<i32>,
    resizing: Cell<bool>,
    printer: print::Preferences,
    drag: Cell<Option<scroll::Drag>>,
    ink: Cell<Option<u32>>,
    marker: Cell<Option<u32>>,
    autosave: autosave::AutoSave,
    /// Notices changes that others make to the open document.
    watch: crate::watch::Watch<Outcome>,
    /// The open document's password. File → Encryption is on while it has one.
    password: RefCell<Option<Password>>,
    recent: RefCell<recent::Recent>,
    folded: Cell<bool>,
    status: Cell<bool>,
    scrollbar: Cell<bool>,
    track_hover: Cell<bool>,
    touch_track: Cell<Option<scroll::Contact>>,
    touch_screen: bool,
    wrap: Cell<u16>,
    units: Cell<u16>,
    wheel_delta: Cell<i32>,
    ruler: Cell<bool>,
    finding: Cell<bool>,
    stats: RefCell<String>,
    note: RefCell<String>,
    /// The date of the version open in place of the document, for the title.
    version: RefCell<Option<String>>,
    /// Auto save is saving the document before New, Open or Close: no
    /// questions, and anything that would need one keeps the recovery copy.
    quiet: Cell<bool>,
    /// An open OneNote notebook: sections, with their pages.
    notebook: RefCell<Vec<ui::notebook::NoteSection>>,
    areas: RefCell<Vec<ui::areas::Area>>,
    placing_areas: Cell<bool>,
    /// The placed picture selected on the shown page, one being moved, and
    /// whether a change to the text is part of a placed picture's change.
    float_selected: Cell<Option<usize>>,
    /// Drawing on a notebook page with the Draw button: the page's editor
    /// and the strokes.
    drawing: RefCell<Option<(HWND, crate::ink::Ink)>>,
    /// The pen color for drawing on notebook pages, 0xRRGGBB.
    pen: Cell<u32>,
    /// The text that had the cursor when drawing started; typing goes there.
    ink_from: Cell<HWND>,
    /// Placed pictures already known to be drawings, or not.
    #[allow(clippy::type_complexity)]
    drawings: RefCell<Vec<(std::sync::Arc<[u8]>, bool)>>,
    float_drag: RefCell<Option<ui::floats::FloatDrag>>,
    float_editing: Cell<bool>,
    /// Picture sizes to undo and redo in the document shown: its editor, and
    /// each picture's offset with its paragraph's pictures.
    #[allow(clippy::type_complexity)]
    sizes: RefCell<(HWND, Vec<(usize, layout::Extra)>, Vec<(usize, layout::Extra)>)>,
    /// The folder of an open Obsidian vault.
    vault: RefCell<Option<PathBuf>>,
    /// Some of the vault isn't shown, which its copies then lack.
    partial: Cell<bool>,
    /// What this text file doesn't have since it was last saved, as the user
    /// agreed. What is new since then is asked about.
    text_only: RefCell<Vec<u64>>,
    /// An open PDF, in place of the document.
    pdf: RefCell<Option<std::rc::Rc<ui::pdf_view::Pane>>>,
    section: Cell<usize>,
    /// Whether the notebook's tabs are shown (View → Tabs).
    tabs: Cell<bool>,
    page_scroll: Cell<i32>,
    sidebar_shown: Cell<bool>,
    /// Whether the sidebar shows in a notebook (View → Sidebar).
    show_pages: Cell<bool>,
    /// The sidebar shows the Table of Contents in place of the page tabs,
    /// with these folders open.
    toc_open: Cell<bool>,
    toc_folders: RefCell<std::collections::HashSet<String>>,
    /// A section or page was renamed since the notebook was saved.
    renamed: Cell<bool>,
    /// The password was set or taken off since the notebook was saved.
    rekeyed: Cell<bool>,
    /// The tab last clicked and when, to tell a double click.
    last_click: Cell<(u16, u32)>,
    /// The box for renaming a tab, while it is open, and what it renames.
    rename_box: Cell<HWND>,
    renaming: Cell<Option<(u16, ui::notebook::Renaming)>>,
    /// The tooltip with a tab's full name.
    tip: Cell<HWND>,
    /// How far the window was widened for the page tabs.
    widened: Cell<i32>,
    dpi: i32,
}

impl App {
    unsafe fn create(hwnd: HWND) -> files::Result<Box<Self>> {
        let prefs = prefs::get();
        let editor = Editor::create(hwnd, Content::Plain(String::new()))?;
        ui::floats::attach(editor);
        let dpi = GetDpiForWindow(hwnd) as i32;
        let small_font = ui::font(14 * dpi / 96, 400, "Segoe UI");
        let field = |hint: &str| {
            let h = CreateWindowExW(
                0,
                w!("EDIT"),
                null(),
                WS_CHILD | WS_CLIPSIBLINGS | ES_AUTOHSCROLL as u32,
                0,
                0,
                100,
                22,
                hwnd,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            SendMessageW(h, WM_SETFONT, small_font as _, 0);
            SendMessageW(h, EM_SETCUEBANNER, 1, wide(hint).as_ptr() as _);
            h
        };
        Ok(Box::new(Self {
            hwnd,
            edit: Cell::new(editor),
            popup: RefCell::default(),
            caption: Cell::new(Caption::system()),
            rules: RefCell::default(),
            pictures: RefCell::default(),

            dark: Cell::new(prefs.dark),
            glass: Cell::new(None),
            search: field("Find text"),
            search_origin: Cell::default(),
            replace: field("Replace with"),
            small_font,
            path: RefCell::default(),
            objects: RefCell::default(),
            source: RefCell::default(),
            job: RefCell::default(),
            hover: Cell::default(),
            ribbon_snapshot: Cell::new(None),
            zoom: Cell::new(100),
            resizing: Cell::new(false),
            printer: Default::default(),
            drag: Cell::new(None),
            ink: Cell::new(Some(0)),
            marker: Cell::new(Some(0)),
            autosave: autosave::AutoSave::new(),
            watch: Default::default(),
            password: RefCell::default(),
            recent: RefCell::new(recent::Recent::load()),
            folded: Cell::new(false),
            status: Cell::new(prefs.status),
            scrollbar: Cell::new(prefs.scrollbar),
            track_hover: Cell::new(false),
            touch_track: Cell::new(None),
            // NID_INTEGRATED_TOUCH | NID_EXTERNAL_TOUCH
            touch_screen: GetSystemMetrics(SM_DIGITIZER) & 3 != 0,
            wrap: Cell::new(WINDOW_WRAP),
            units: Cell::new(INCHES),
            wheel_delta: Cell::new(0),
            ruler: Cell::new(prefs.ruler),
            finding: Cell::default(),
            stats: RefCell::default(),
            note: RefCell::default(),
            version: RefCell::default(),
            quiet: Cell::new(false),
            notebook: RefCell::default(),
            areas: RefCell::default(),
            placing_areas: Cell::new(false),
            float_selected: Cell::new(None),
            drawing: RefCell::default(),
            pen: Cell::new(crate::ink::COLOR),
            ink_from: Cell::new(null_mut()),
            drawings: RefCell::default(),
            float_drag: RefCell::default(),
            float_editing: Cell::new(false),
            sizes: RefCell::new((null_mut(), vec![], vec![])),
            vault: RefCell::default(),
            partial: Cell::default(),
            text_only: RefCell::default(),
            pdf: RefCell::default(),
            section: Cell::new(0),
            tabs: Cell::new(true),
            page_scroll: Cell::new(0),
            sidebar_shown: Cell::new(false),
            show_pages: Cell::new(true),
            toc_open: Cell::new(false),
            toc_folders: RefCell::default(),
            renamed: Cell::new(false),
            rekeyed: Cell::new(false),
            last_click: Cell::new((0, 0)),
            rename_box: Cell::new(null_mut()),
            renaming: Cell::new(None),
            tip: Cell::new(null_mut()),
            widened: Cell::new(0),
            dpi,
        }))
    }
    fn px(&self, v: i32) -> i32 {
        (v * self.dpi + 48) / 96
    }
    unsafe fn redraw(&self) {
        InvalidateRect(self.hwnd, null(), 0);
    }
    unsafe fn message(&self, msg: &str, flags: u32) -> i32 {
        ui::dialogs::message_box(self.hwnd, msg, "Wordpad++", flags)
    }
    fn name(&self) -> String {
        crate::book::shown_name(self.path.borrow().as_deref(), self.autosave.recovered.borrow().as_deref(), self.version.borrow().as_deref())
    }
    unsafe fn title(&self) -> String {
        if let Some(p) = self.pdf() {
            let v = p.view.borrow();
            return format!("{}{}{}  —  Wordpad++", if v.dirty() { "*" } else { "" }, v.name(), if v.failed() { "  ·  Auto save failed" } else { "" });
        }
        format!(
            "{}{}{}  —  Wordpad++",
            if self.dirty() { "*" } else { "" },
            self.name(),
            if self.autosave.failed.get() {
                "  ·  Auto save failed"
            } else {
                ""
            }
        )
    }
    unsafe fn update(&self) {
        if let Some(p) = self.pdf() {
            let v = p.view.borrow();
            let searching = if v.searching() { "      ·      Searching…" } else { "" };
            *self.stats.borrow_mut() = format!("{}{searching}", v.place_name());
            drop(v);
            let title = self.title();
            if window_text(self.hwnd) != title {
                SetWindowTextW(self.hwnd, wide(&title).as_ptr());
            }
            return self.redraw();
        }
        self.refresh_rules();
        let mut text = self
            .edit
            .get()
            .visible_text()
            .unwrap_or_else(|_| window_text(self.edit.get().0));
        for a in self.page_areas(self.edit.get().0) {
            let note = window_text(a.editor.0);
            if !note.is_empty() {
                text.push('\r');
                text.push_str(&note);
            }
        }
        let words = text.split_whitespace().count();
        let chars = text.chars().filter(|c| *c != '\r').count();
        *self.stats.borrow_mut() = format!(
            "{} word{}      ·      {} character{}",
            words,
            if words == 1 { "" } else { "s" },
            chars,
            if chars == 1 { "" } else { "s" }
        );
        let title = self.title();
        SetWindowTextW(self.hwnd, wide(&title).as_ptr());
        self.redraw();
    }

    unsafe fn dialog(&self, save: bool, pdf: bool, format: Option<u32>) -> Option<PathBuf> {
        let mut buf = [0u16; 32768];
        let mut ofn: OPENFILENAMEW = zeroed();
        ofn.lStructSize = size_of::<OPENFILENAMEW>() as _;
        ofn.hwndOwner = self.hwnd;
        let filters="Word document (*.docx)\0*.docx\0OpenDocument Text (*.odt)\0*.odt\0Rich text (*.rtf)\0*.rtf\0Plain text (*.txt)\0*.txt\0";
        // Any document can also be saved as OneNote files (filters 5 to 7), a
        // Markdown file as another, and a recovered vault as a vault (8).
        let own = self.own_format().filter(|_| self.vault.borrow().is_none());
        let notebook = save && !pdf && self.in_notebook();
        let filter = wide(&if pdf {
            "PDF document (*.pdf)\0*.pdf\0".to_string()
        } else if save {
            let mut f = filters.to_string();
            for (ext, name) in onenote_write::NOTEBOOK_FORMATS.into_iter().filter(|f| obsidian::not_saved_as(f.0, own).is_none()) {
                let pattern = if ext == "vault" { "*.*".to_string() } else { format!("*.{ext}") };
                f += &format!("{name}\0{pattern}\0");
            }
            if own == Some("md") {
                f += "Markdown (*.md)\0*.md\0";
            }
            f
        } else {
            format!(
                "Documents\0*.docx;*.odt;*.rtf;*.txt;*.pdf;*.one;*.onetoc2;*.onepkg;*.md\0{filters}PDF document (*.pdf)\0*.pdf\0OneNote (*.one, *.onetoc2, *.onepkg)\0*.one;*.onetoc2;*.onepkg\0Markdown and Obsidian notes (*.md)\0*.md\0All files, opened as UTF-8 text (*.*)\0*.*\0"
            )
        });
        ofn.lpstrFilter = filter.as_ptr();
        // A notebook not yet saved (a recovered one) is saved as OneNote.
        ofn.nFilterIndex = if notebook { 5 } else if save && !pdf { 2 } else { 1 };
        if save {
            // A recovered copy suggests the name of the file it came from.
            let recovered = self.path.borrow().is_none().then(|| self.autosave.recovered.borrow().clone()).flatten();
            if let Some(p) = self.path.borrow().as_ref().or(recovered.as_ref()) {
                if !pdf && own.is_some() {
                    ofn.nFilterIndex = 8;
                }
                if !pdf && recovered.is_none() {
                    let ext = onenote::format(p).filter(|_| notebook).map_or_else(|| extension(p), str::to_owned);
                    ofn.nFilterIndex = match ext.as_str() {
                        _ if self.vault.borrow().is_some() => 6,
                        "one" => 5,
                        "onetoc2" => 6,
                        "onepkg" => 7,
                        "odt" => 2,
                        "rtf" => 3,
                        "txt" => 4,
                        "md" => 8,
                        e if files::is_text(e) => 4,
                        _ => 1,
                    };
                }
                for (c, v) in buf.iter_mut().take(32767).zip(onenote::save_name(p)?.encode_wide()) {
                    *c = v;
                }
            }
        }
        if let Some(index) = format {
            ofn.nFilterIndex = index;
        }
        // Start in the document's folder (or, for a recovered copy, the
        // folder of the file it came from).
        let folder = self
            .path
            .borrow()
            .clone()
            .or_else(|| self.autosave.recovered.borrow().clone())
            .and_then(|p| {
                let dir = p.parent()?;
                dir.is_dir().then(|| wide(&dir.to_string_lossy()))
            });
        if let Some(dir) = &folder {
            ofn.lpstrInitialDir = dir.as_ptr();
        }
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as _;
        ofn.lpstrDefExt = if pdf {
            w!("pdf")
        } else {
            match ofn.nFilterIndex {
                2 => w!("odt"),
                3 => w!("rtf"),
                4 => w!("txt"),
                5 => w!("one"),
                6 => w!("onetoc2"),
                7 => w!("onepkg"),
                8 if own == Some("md") => w!("md"),
                8 => null(),
                _ => w!("docx"),
            }
        };
        ofn.Flags = OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            };
        let ok = if save {
            GetSaveFileNameW(&mut ofn)
        } else {
            GetOpenFileNameW(&mut ofn)
        };
        if ok == 0 {
            return None;
        }
        let n = buf.iter().position(|v| *v == 0)?;
        let mut path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        if save && !pdf && ofn.nFilterIndex == 8 && own == Some("vault") {
            // A vault is a folder: mark the choice for save_as.
            let mut name = path.into_os_string();
            name.push(".vault");
            return Some(PathBuf::from(name));
        }
        if save && path.extension().is_none() {
            path.set_extension(if pdf {
                "pdf"
            } else {
                ["docx", "odt", "rtf", "txt", "one", "onetoc2", "onepkg", "md"]
                    .get(ofn.nFilterIndex as usize - 1)
                    .copied()
                    .unwrap_or("docx")
            });
            if path.exists()
                && self.message("Replace the existing file?", MB_YESNO | MB_DEFBUTTON2) != IDYES
            {
                return None;
            }
        }
        if save && (pdf != (extension(&path) == "pdf")) {
            self.message("Choose a matching file extension.", MB_ICONWARNING);
            return None;
        }
        if let Some(why) = obsidian::not_saved_as(&extension(&path), own).filter(|_| save) {
            self.message(why, MB_ICONWARNING);
            return None;
        }
        Some(path)
    }
    unsafe fn start(&self, path: PathBuf, task: Task, data: Option<Content>) {
        let source = self.source.borrow().clone();
        self.launch(path, task, data, source);
    }
    unsafe fn launch(
        &self,
        path: PathBuf,
        task: Task,
        data: Option<Content>,
        source: Option<Arc<preserve::Source>>,
    ) {
        let target = path.clone();
        let password = match &task {
            Task::Read(password) | Task::ReadVersion { password, .. } => password.clone(),
            _ => self.password.borrow().clone(),
        };
        // The document as it was when it was opened or last saved, when it is
        // saved to its own file.
        let own = matches!(task, Task::Write(_)) && self.path.borrow().as_ref().is_some_and(|p| files::is_same(p, &path));
        let was = own.then(|| self.autosave.stamp.get()).unwrap_or_default();
        let work = move || match data {
            None => read_any(&target, password.as_ref()),
            Some(content) => {
                if autosave::changed_since(&target, was) {
                    return Ok(Outcome::Changed(content, source));
                }
                if let (Some(source), Content::Document(doc)) = (source, &content) {
                    if source.ext == extension(&target) {
                        let Some(bytes) = source.save(doc) else {
                            return Ok(Outcome::ConfirmRebuild(content));
                        };
                        let mut saved = files::write_package(&target, &source.ext, &bytes, password.as_ref(), was)?;
                        if let Some(trouble) = history::record_save(&target, password.as_ref()) {
                            saved.trouble = Some(trouble);
                        }
                        return Ok(Outcome::Saved { preserved: true, saved });
                    }
                }
                let mut saved = files::save_over(&target, &extension(&target), content, password.as_ref(), was)?;
                if let Some(trouble) = history::record_save(&target, password.as_ref()) {
                    saved.trouble = Some(trouble);
                }
                Ok(Outcome::Saved { preserved: false, saved })
            }
        };
        let file = path.clone();
        let reads = matches!(task, Task::Read(_));
        let worker = std::thread::spawn(move || {
            let files = reads.then(|| crate::watch::survey(&file).0);
            let before = autosave::stamp(Some(&file));
            let done = work()?;
            let now = if let Outcome::Saved { saved, .. } = &done { saved.stamp } else { before };
            Ok((done, now, files))
        });
        self.job.replace(Some(Job { task, path, worker }));
        EnableWindow(self.edit.get().0, 0);
        for a in self.page_areas(self.edit.get().0) { EnableWindow(a.editor.0, 0); }
        SetTimer(self.hwnd, 1, 80, None);
        self.redraw();
    }
    unsafe fn finish(&self) {
        if !self
            .job
            .borrow()
            .as_ref()
            .is_some_and(|j| j.worker.is_finished())
        {
            return;
        }
        KillTimer(self.hwnd, 1);
        let Job { task, path, worker } = self.job.take().unwrap();
        let quiet = self.quiet.replace(false);
        EnableWindow(self.edit.get().0, 1);
        for a in self.page_areas(self.edit.get().0) { EnableWindow(a.editor.0, 1); }
        let mut then = None;
        let done = worker.join().unwrap_or_else(|_| Err("The conversion stopped unexpectedly.".into()));
        let (done, stamp, files) = match done {
            Ok((done, stamp, files)) => (Ok(done), stamp, files),
            Err(err) => (Err(err), Default::default(), None),
        };
        match done {
            Err(err) if err == crypt::LOCKED || err == crypt::WRONG => {
                // Ask for the password and try again, until it is canceled.
                match task {
                    Task::Read(_) => {
                        if let Some(p) = self.unlock_password(&path, &err) {
                            return self.start(path, Task::Read(Some(p)), None);
                        }
                    }
                    Task::ReadVersion { doc, version, password } => {
                        // The document's own password was tried first.
                        let first = password == *self.password.borrow();
                        if let Some(p) = self.unlock_password(&doc, if first { crypt::LOCKED } else { &err }) {
                            return self.start(path, Task::ReadVersion { doc, version, password: Some(p) }, None);
                        }
                    }
                    _ => {}
                }
            }
            Err(err) => {
                self.message(&err, MB_ICONERROR);
            }
            Ok(Outcome::Open(content,bytes))=>{
                let previous = self.edit.get().0;
                let password = match task {
                    Task::ReadVersion { doc, version, password } => {
                        self.install_version(doc, version, content, bytes);
                        password
                    }
                    Task::Read(password) => {
                        self.install(Some(path),content,bytes);
                        if self.edit.get().0 != previous {
                            self.autosave.stamp.set(stamp);
                        }
                        password
                    }
                    _ => None,
                };
                if self.edit.get().0 != previous {
                    let unchecked = password.is_some() && self.path.borrow().as_deref().is_some_and(crypt::unchecked);
                    self.password.replace(password);
                    if unchecked {
                        self.message(crypt::UNCHECKED, MB_ICONWARNING);
                    }
                }
            },
            Ok(Outcome::Notebook(sections)) => {
                self.install_notebook(Some(path), sections, None, (0, 0));
                if let (true, Task::Read(password)) = (self.in_notebook(), task) {
                    self.password.replace(password);
                }
            }
            Ok(Outcome::Vault(v)) => {
                let root = v.root.clone();
                self.install_notebook(Some(v.root), v.sections, Some(v.notes), v.focus);
                if self.in_notebook() {
                    self.vault.replace(Some(root));
                    self.partial.set(v.left_out.is_some());
                    if let Some(left_out) = v.left_out {
                        self.message(&left_out, MB_ICONWARNING);
                    }
                }
            }
            Ok(Outcome::ConfirmRebuild(_) | Outcome::Changed(..)) if quiet => {
                // Saving would simplify the document, or replace what another
                // program wrote: keep the recovery copy.
                if let Task::Write(Some(action)) = task {
                    self.stash_changes(action);
                    return;
                }
            }
            Ok(Outcome::ConfirmRebuild(content))=>{
                if self.message("Save a simplified document?\n\nThese changes require rebuilding the document. Advanced layout, images, embedded objects, comments, and other unsupported content may be lost. Choose No to cancel and use Save As to keep the original.",MB_YESNO|MB_DEFBUTTON2|MB_ICONWARNING)==IDYES{
                    self.launch(path,task,Some(content),None);
                    return;
                }
            }
            Ok(Outcome::Changed(content, source)) => {
                let (what, ask) = autosave::ask_about(&path);
                if self.message(&format!("{what}\n\n{ask} To save it elsewhere, choose No and use Save as."), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) == IDYES {
                    self.autosave.stamp.set(autosave::stamp(Some(&path)));
                    self.launch(path, task, Some(content), source);
                    return;
                }
            }
            Ok(Outcome::Saved { saved, .. }) if self.in_notebook() && matches!(task, Task::Write(_)) => {
                // A notebook or vault was saved as one document. That is the
                // document to go on with, so open it: its tabs belong to the
                // files it came from.
                self.recent.borrow_mut().remember(&path);
                match task {
                    Task::Write(Some(action)) => {
                        self.set_clean();
                        self.reset_draft(None);
                        then = Some(action);
                    }
                    _ => {
                        let password = self.password.borrow().clone();
                        if let Some(trouble) = saved.trouble {
                            self.message(trouble, MB_ICONWARNING);
                        }
                        return self.start(path, Task::Read(password), None);
                    }
                }
            }
            Ok(Outcome::Saved { preserved, saved }) => match task {
                Task::Write(action) => {
                    self.recent.borrow_mut().remember(&path);
                    self.reset_draft(Some(&path));
                    self.autosave.stamp.set(stamp);
                    // What it loses now was agreed to, and isn't asked again.
                    let lost = if files::is_text(&extension(&path)) { self.text_losses() } else { None };
                    self.text_only.replace(lost.unwrap_or_default());
                    self.path.replace(Some(path));
                    self.version.take();
                    if preserved{
                        self.note.replace("Saved with original layout".into());
                        SetTimer(self.hwnd,3,3000,None);
                    }else{self.source.take();}
                    if let Some(trouble) = saved.trouble {
                        self.note.replace(trouble.into());
                        SetTimer(self.hwnd, 3, 6000, None);
                    }
                    self.set_clean();
                    then = action;
                }
                Task::Pdf => {
                    let secret = if self.password.borrow().is_some() { ", encrypted" } else { "" };
                    self.note.replace(format!("PDF exported{secret}"));
                    SetTimer(self.hwnd, 3, 3000, None);
                }
                _ => {}
            },
        }
        self.watch.restart(files);
        SetFocus(if self.pdf().is_some() { self.page_window() } else { self.edit.get().0 });
        self.update();
        if let Some(action) = then {
            self.perform(action);
        }
    }
    /// "vault" or "md" for an Obsidian vault or a Markdown file, or a
    /// recovered copy of one. They can be saved in any format, but nothing
    /// else can be saved as one.
    fn own_format(&self) -> Option<&'static str> {
        if self.vault.borrow().is_some() {
            return Some("vault");
        }
        let path = self.path.borrow().clone().or_else(|| self.autosave.recovered.borrow().clone());
        path.as_deref().and_then(obsidian::own_format)
    }
    unsafe fn unlock_password(&self, path: &std::path::Path, why: &str) -> Option<Password> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        tools::password(self, false, &format!("{name}\n{why}"))
    }
    /// File → Encryption: asks for a password, or takes it off again. The
    /// file changes with the next save.
    unsafe fn toggle_encryption(&self) {
        if let Some(p) = self.pdf() {
            return self.toggle_pdf_encryption(&p);
        }
        if self.password.borrow().is_some() {
            self.password.take();
            self.note.replace("Encryption is off. The next save has no password.".into());
        } else if self.own_format().is_some() {
            self.message("Obsidian vaults and Markdown files can't be encrypted. Use Save as to save it in another format first, such as DOCX, and encrypt that.", MB_ICONINFORMATION);
            return;
        } else {
            let notebook = self.in_notebook();
            let kind = self.path.borrow().as_deref().map(extension).filter(|e| !notebook && !crypt::supports(e));
            let about = match &kind {
                Some(ext) => format!("{}\n{}", crypt::refusal(ext), crypt::FORGET),
                None => crypt::FORGET.into(),
            };
            let Some(password) = tools::password(self, true, &about) else { return };
            self.password.replace(Some(password));
            self.note.replace("Encryption is on. Save to encrypt the file.".into());
        }
        SetTimer(self.hwnd, 3, 4000, None);
        self.rekeyed.set(true);
        self.edit.get().msg(EM_SETMODIFY, 1, 0);
        self.schedule_draft();
        self.update();
    }
    /// The same for a PDF, which can have an owner's password of its own.
    unsafe fn toggle_pdf_encryption(&self, p: &crate::ui::pdf_view::Pane) {
        p.commit();
        let path = p.view.borrow().path.clone();
        let mut why = crate::pdf::view::OWNER.to_owned();
        while !p.view.borrow().owned() {
            let Some(password) = self.unlock_password(&path, &why) else { return };
            if let Err(e) = p.view.borrow_mut().own(&password) {
                why = e;
            }
        }
        let on = !p.view.borrow().locked();
        let password = if on { tools::password(self, true, crypt::FORGET) } else { None };
        if on && password.is_none() {
            return;
        }
        let done = p.view.borrow_mut().lock(password.as_ref());
        if let Err(e) = done {
            self.message(&e, MB_ICONERROR);
            return;
        }
        self.note.replace(if on { "Encryption is on. Save to encrypt the file." } else { "Encryption is off. The next save has no password." }.into());
        SetTimer(self.hwnd, 3, 4000, None);
        p.refresh();
    }
    /// File → Sync: sets it up the first time, and then turns it on and off.
    unsafe fn toggle_sync(&self) {
        use sync::Status;
        match sync::status() {
            Some(Status::New) => self.sync_window(),
            Some(Status::On) => sync::turn(false),
            Some(Status::Off) => sync::turn(true),
            Some(Status::Unavailable(_, why)) => {
                self.message(&why, MB_ICONINFORMATION);
            }
            Some(Status::Stopped) => {
                if self.message(sync::START, MB_YESNO | MB_ICONQUESTION) == IDYES {
                    sync::start();
                }
            }
            None => {}
        }
        self.watch_sync();
    }
    unsafe fn sync_window(&self) {
        tools::sync(self);
        self.watch_sync();
    }
    /// Tells about a computer that connects while the user works.
    unsafe fn watch_sync(&self) {
        if sync::active() {
            SetTimer(self.hwnd, SYNC_TIMER, 1000, None);
        }
    }
    /// Says something at the bottom of the window for a few seconds, where
    /// the status bar isn't shown.
    unsafe fn toast(&self, text: &str) {
        if IsIconic(self.hwnd) != 0 || !self.rename_box.get().is_null() {
            return;
        }
        let (w, h) = self.dimensions();
        self.tip_at(text, w / 2, h - 46);
        SetTimer(self.hwnd, TOAST_TIMER, 6000, None);
    }
    /// Says something at the bottom of the window, wherever that is.
    unsafe fn tell(&self, text: &str) {
        if !self.status.get() {
            self.toast(text);
        }
        self.note.replace(text.into());
        SetTimer(self.hwnd, 3, 8000, None);
        self.redraw();
    }
    /// Shows what others changed in the open document, unless the user is in
    /// the middle of something: then the next time.
    unsafe fn watch_tick(&self) {
        use crate::watch::{self, Found};
        let Some(path) = self.path.borrow().clone() else { return };
        let busy = self.job.borrow().is_some()
            || IsWindowEnabled(self.hwnd) == 0
            || !GetCapture().is_null()
            || self.drawing.borrow().is_some()
            || self.float_drag.borrow().is_some()
            || !self.rename_box.get().is_null();
        if busy {
            return;
        }
        let open = watch::Open { path: path.clone(), stamp: self.autosave.stamp.get(), password: self.password.borrow().clone() };
        let Some((found, said)) = self.watch.look(open, read_any) else { return };
        let news = match found {
            Found::Changed(Outcome::Open(content, bytes), stamp) if !self.in_notebook() => {
                let said = said.join(" ");
                let what = if self.dirty() || self.version.borrow().is_some() {
                    watch::BOTH
                } else {
                    self.refresh_document(path, content, bytes, stamp);
                    watch::UPDATED
                };
                Some(if said.is_empty() { what.into() } else { said })
            }
            Found::Changed(Outcome::Notebook(sections), _) if self.in_notebook() && self.vault.borrow().is_none() => {
                let (pages, both) = self.refresh_notebook(sections, None);
                if pages == 0 && both.is_empty() {
                    self.watch.has_all();
                }
                watch::news(pages, &both, &said)
            }
            Found::Changed(Outcome::Vault(v), _) if self.vault.borrow().is_some() => {
                self.partial.set(v.left_out.is_some());
                let (pages, both) = self.refresh_notebook(v.sections, Some(v.notes));
                watch::news(pages, &both, &said)
            }
            // Not changed, or another kind of file now.
            found => found.plainly(&said).unwrap_or(Some(watch::BOTH.into())),
        };
        if let Some(news) = news {
            self.tell(&news);
        }
    }
    /// Shows the document as its file has it now, at the same place.
    unsafe fn refresh_document(&self, path: PathBuf, content: Content, bytes: Option<Vec<u8>>, stamp: autosave::Stamp) {
        let place = Place::of(self.edit.get());
        let password = self.password.borrow().clone();
        let previous = self.edit.get().0;
        let (finding, focus) = (self.finding.get(), GetFocus());
        self.install(Some(path), content, bytes);
        let e = self.edit.get();
        if e.0 == previous {
            return;
        }
        self.password.replace(password);
        self.autosave.stamp.set(stamp);
        if finding {
            self.finding.set(true);
            self.layout();
        }
        place.give(e);
        if focus != previous && IsWindow(focus) != 0 {
            SetFocus(focus);
        }
        self.update();
    }
    unsafe fn sync_tick(&self) {
        if let Some(news) = sync::news() {
            if !self.status.get() {
                self.toast(&news);
            }
            self.note.replace(news);
            SetTimer(self.hwnd, 3, 6000, None);
            self.redraw();
        }
        if sync::ready() {
            self.sync_window();
        }
        if !sync::active() {
            KillTimer(self.hwnd, SYNC_TIMER);
        }
    }
    /// Shows an earlier version in place of the document at `doc`, as
    /// unsaved changes: saving puts that version back (and is itself kept as
    /// a version).
    unsafe fn install_version(&self, doc: PathBuf, version: history::Version, data: Content, bytes: Option<Vec<u8>>) {
        let previous = self.edit.get().0;
        // A package is kept for preservation only in the document's format.
        let bytes = bytes.filter(|_| version.ext == extension(&doc));
        self.install(Some(doc), data, bytes);
        let e = self.edit.get();
        if e.0 == previous {
            return;
        }
        e.msg(EM_SETMODIFY, 1, 0);
        self.version.replace(Some(history::title_date(&version)));
        self.update();
    }
    unsafe fn install(&self, path: Option<PathBuf>, data: Content, bytes: Option<Vec<u8>>) {
        self.ribbon_snapshot.set(None);
        self.version.take();
        self.drawing.take();
        let mut data = data;
        let mut objects = layout::Objects::default();
        if let Content::Document(doc) = &mut data {
            if let Err(err) = objects.project(doc) {
                self.message(&err, MB_ICONERROR);
                return;
            }
        }
        if let Content::Rich(rtf) = &data {
            let (_, paper, columns) = structure::rtf_setup(rtf);
            objects.rtf_paper = paper;
            objects.columns = Some(columns).filter(|c| c.count > 1);
        }
        match Editor::create(self.hwnd, data) {
            Err(err) => {
                self.message(&err, MB_ICONERROR);
            }
            Ok(e) => {
                // Pictures in documents are resized by their corners too.
                ui::floats::attach(e);
                self.leave_notebook();
                self.password.take();
                DestroyWindow(self.edit.replace(e).0);
                self.objects.replace(objects);
                self.wheel_delta.set(0);
                self.finding.set(false);
                self.note.take();
                if self.objects.borrow().margins.is_some()
                    || !self.objects.borrow().entries.is_empty()
                {
                    self.preview_hint();
                }
                self.source.replace(bytes.map(|bytes| {
                    let ext = extension(path.as_ref().unwrap());
                    // Rich Edit can normalize font names or add a final empty line.
                    let baseline = match self.capture(&ext) {
                        Ok(Content::Document(doc)) => Some(doc),
                        _ => None,
                    };
                    if self
                        .objects
                        .borrow()
                        .header
                        .iter()
                        .any(|v| v.0.contains(margins::TOTAL))
                    {
                        if let Some(n) = baseline.as_ref().and_then(|doc| {
                            pages::Canvas::new()
                                .and_then(|mut c| pages::paginate(&mut c, doc))
                                .ok()
                                .map(|list| list.len())
                        }) {
                            self.objects.borrow_mut().page_count = Some(n);
                        }
                    }
                    Arc::new(preserve::Source {
                        ext,
                        bytes,
                        baseline,
                    })
                }));
                if let Some(p) = &path {
                    self.recent.borrow_mut().remember(p);
                }
                self.reset_draft(path.as_deref());
                self.text_only.take();
                self.path.replace(path);
                self.layout();
                SetFocus(e.0);
                self.update();
            }
        }
    }
    /// What the document has that a text file can't have. None if that can't
    /// be told.
    unsafe fn text_losses(&self) -> Option<Vec<u64>> {
        if !self.edit.get().text_loses() {
            return Some(vec![]);
        }
        match self.capture("docx") {
            Ok(Content::Document(doc)) => Some(layout::losses(&doc)).filter(|l| !l.is_empty()),
            _ => None,
        }
    }
    /// Whether saving it as text loses something that wasn't agreed to.
    unsafe fn text_loses_more(&self) -> bool {
        self.text_losses().is_none_or(|now| layout::loses_more(&self.text_only.borrow(), &now))
    }
    unsafe fn capture(&self, ext: &str) -> files::Result<Content> {
        if self.in_notebook() {
            return self.capture_notebook(ext);
        }
        let mut content = self.edit.get().export_for(ext)?;
        if let Content::Document(doc) = &mut content {
            tools::capture_objects(self.edit.get(), doc)?;
            self.objects.borrow().restore(doc)?;
        } else if let Content::Rich(rtf) = &mut content {
            let o = self.objects.borrow();
            let columns = o.columns.or(o.entries.first().and_then(|e| e.columns)).unwrap_or_default();
            *rtf = structure::with_rtf_setup(std::mem::take(rtf), o.paper.or(o.rtf_paper), columns);
        }
        Ok(content)
    }
    unsafe fn save(&self, as_new: bool, pdf: bool, after: Option<Action>) {
        self.save_as(as_new, pdf, after, None)
    }
    unsafe fn save_as(&self, as_new: bool, pdf: bool, after: Option<Action>, format: Option<u32>) {
        let current = self.path.borrow().clone();
        // A vault saves its changed notes where they are.
        if !as_new && !pdf && self.vault.borrow().is_some() {
            if self.save_vault_notes() {
                if let Some(a) = after {
                    self.perform(a);
                }
            }
            return;
        }
        // A OneNote notebook saves to its own files.
        if let Some(path) = current.as_deref().filter(|_| !as_new && !pdf && self.in_notebook()) {
            let path = path.to_owned();
            if !self.quiet.get() {
                if self.save_notebook_asking(true) {
                    self.notebook_saved(path, after);
                }
                return;
            }
            return match (self.save_notebook(false), after) {
                (Ok(()), after) => self.notebook_saved(path, after),
                // Auto save doesn't ask. Its recovery copy has the changes,
                // and the file stays as another window or program left it.
                (Err(_), Some(action)) => self.stash_changes(action),
                (Err(err), None) => {
                    self.message(&err.to_string(), MB_ICONERROR);
                }
            };
        }
        let Some(path) = (if as_new || pdf || current.is_none() {
            self.dialog(true, pdf, format)
        } else {
            current.clone()
        }) else {
            return;
        };
        if self.vault.borrow().is_some() && self.partial.get() {
            if self.message("Save a copy of a part of this vault?\n\nSome of its notes or folders couldn't be shown, as Wordpad++ said when it opened, so the copy won't have them. The vault itself stays as it is.", MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES {
                return;
            }
        }
        // Never saved readable by mistake.
        if self.password.borrow().is_some() && !crypt::supports(&extension(&path)) {
            self.message(&crypt::refusal(&extension(&path)), MB_ICONWARNING);
            return;
        }
        if !pdf && onenote_write::is_notebook_format(&extension(&path)) {
            return self.save_notebook_to(path, after);
        }
        if extension(&path)=="rtf" && (self.objects.borrow().margins.is_some()||!self.objects.borrow().entries.is_empty())
            && self.message("RTF saves the continuous editing view. Headers, sections and nested table layout can be lost. Continue?",MB_YESNO|MB_ICONWARNING|MB_DEFBUTTON2)!=IDYES{return;}
        // Text files of any kind (.txt, .md, .log, ...) save as plain text.
        // Saving a text file back to itself doesn't ask: it is text already.
        let text = files::is_text(&extension(&path));
        let txt = text && current.as_deref() != Some(path.as_path());
        if text && !txt && self.text_loses_more() {
            // It is a text file, but has something now that one can't have.
            match self.message("Save text only?\n\nThis is a text file, which can't keep the pictures, tables, links or formatting in it now. Choose No to save a copy in another format, which keeps them.", MB_YESNOCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) {
                IDYES => {}
                IDNO => return self.save_as(true, false, None, Some(1)),
                _ => return,
            }
        }
        if txt
            && self.message(
                "Plain text discards formatting and embedded objects. Save text only?",
                MB_YESNO | MB_ICONWARNING,
            ) != IDYES
        {
            return;
        }
        match self.capture(&extension(&path)) {
            Ok(data) => self.start(
                path,
                if pdf { Task::Pdf } else { Task::Write(after) },
                Some(data),
            ),
            Err(e) => {
                self.message(&e, MB_ICONERROR);
            }
        }
    }
    /// Saves the notebook as OneNote files or an Obsidian vault.
    unsafe fn save_notebook_to(&self, path: PathBuf, after: Option<Action>) {
        let ext = extension(&path);
        // One page made into a notebook, or a vault into OneNote files, which
        // its notes don't belong to.
        let document = !self.in_notebook() || self.vault.borrow().is_some();
        // A recovered copy goes on from the file it was made from.
        let from = self.path.borrow().clone().or_else(|| self.autosave.recovered.borrow().clone()).filter(|_| !document);
        let sections = self.capture_sections();
        if let (true, Ok(sections)) = (ext == "vault", &sections) {
            let left_out = obsidian::objects_left_out(sections);
            if left_out > 0 && self.message(&format!("{} can't be saved in a vault and will be left out: a vault holds files, and these belong to another program. Save the vault without them?", if left_out == 1 { "An embedded object".into() } else { format!("{left_out} embedded objects") }), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) != IDYES {
                return;
            }
        }
        let written = sections.and_then(|sections| {
            let target = if ext == "vault" { path.with_extension("") } else { path.clone() };
            onenote_write::save_copy(&target, &ext, &sections, from.as_deref(), self.password.borrow().as_ref())
        });
        let opened = match written {
            Ok(p) => p,
            Err(e) => {
                self.message(&e, MB_ICONERROR);
                return;
            }
        };
        self.set_clean();
        self.recent.borrow_mut().remember(&opened);
        self.vault.replace(None);
        if (ext == "vault" || document) && after.is_none() {
            // Open the new vault, so its notes save where they now are, or
            // the document's new notebook, with its tabs.
            self.start(opened, Task::Read(self.password.borrow().clone()), None);
            return;
        }
        crate::book::saved_as(&mut self.notebook.borrow_mut(), &opened, self.password.borrow().as_ref());
        self.notebook_saved(opened, after);
    }
    unsafe fn notebook_saved(&self, path: PathBuf, after: Option<Action>) {
        self.set_clean();
        self.recent.borrow_mut().remember(&path);
        self.reset_draft(Some(&path));
        self.path.replace(Some(path));
        self.note.replace("Saved".into());
        SetTimer(self.hwnd, 3, 3000, None);
        self.update();
        if let Some(a) = after {
            self.perform(a);
        }
    }
    unsafe fn request(&self, action: Action) {
        if self.job.borrow().is_some() {
            return;
        }
        if let Some(p) = self.pdf() {
            if p.may_close() {
                self.perform(action);
            }
            return;
        }
        // With Auto save on, unsaved changes are kept without asking.
        if self.dirty() && self.autosave.enabled.get() {
            return self.keep_changes(action);
        }
        if self.dirty() {
            return self.ask_to_save(action);
        }
        self.perform(action);
    }
    /// Auto save keeps changes before New, Open or Close without asking. A
    /// document with a file is saved to it, and the file's previous contents
    /// stay in its version history. One that can't be saved without a
    /// question (untitled, an earlier version, RTF that would lose layout, or
    /// a file another program has changed) keeps its recovery copy, which opens again next time.
    unsafe fn keep_changes(&self, action: Action) {
        // An earlier version of a page that was only looked at goes.
        if self.in_notebook() && !self.has_edits() {
            return self.perform(action);
        }
        if self.saves_quietly() {
            self.quiet.set(true);
            self.save(false, false, Some(action));
            if self.job.borrow().is_none() {
                self.quiet.set(false);
            }
        } else {
            self.stash_changes(action);
        }
    }
    unsafe fn saves_quietly(&self) -> bool {
        let Some(path) = self.path.borrow().clone() else { return false };
        let objects = self.objects.borrow();
        if self.in_notebook() {
            let list = self.notebook.borrow();
            return !crate::book::edits_version(&list) && (self.vault.borrow().is_none() || crate::book::notes_changed_elsewhere(&list).is_empty());
        }
        self.version.borrow().is_none()
            && (self.password.borrow().is_none() || crypt::supports(&extension(&path)))
            && !(extension(&path) == "rtf" && (objects.margins.is_some() || !objects.entries.is_empty()))
            && !(files::is_text(&extension(&path)) && self.text_loses_more())
    }
    /// Writes the recovery copy and leaves it for the next start, then goes on.
    unsafe fn stash_changes(&self, action: Action) {
        match self.checkpoint(true) {
            Ok(()) => {
                if !matches!(action, Action::Close) {
                    // This window moves on; the copy waits for the next start.
                    self.autosave.leave_draft();
                }
                self.perform(action);
            }
            Err(err) => {
                self.message(&format!("Auto save could not keep the latest changes.\n\n{err}"), MB_ICONWARNING);
                self.ask_to_save(action);
            }
        }
    }
    unsafe fn ask_to_save(&self, action: Action) {
        {
            match self.message(
                &format!("Save changes to {}?", self.name()),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            ) {
                IDYES => {
                    self.save(false, false, Some(action));
                    return;
                }
                IDNO => {
                    if matches!(action, Action::Close) {
                        self.reset_draft(None);
                    }
                }
                _ => return,
            }
        }
        self.perform(action);
    }
    unsafe fn perform(&self, action: Action) {
        match action {
            Action::New => self.install(None, Content::Plain(String::new()), None),
            Action::NewNotebook => {
                self.install_notebook(None, onenote::new_notebook(), None, (0, 0));
                // Start typing below the page title and date.
                let edit = self.edit.get().0;
                SendMessageW(edit, EM_SETSEL, -1isize as usize, -1);
                SetFocus(edit);
            }
            Action::Open(path) => {
                if pdf::is_pdf(&path) {
                    ui::pdf_view::open(self, &path);
                } else if !self.resume_draft(Some(&path)) {
                    self.start(path, Task::Read(None), None);
                }
            }
            Action::OpenVersion(doc, version) => {
                self.start(version.file.clone(), Task::ReadVersion { doc, version, password: self.password.borrow().clone() }, None);
            }
            Action::Close => {
                if !self.has_edits() {
                    self.reset_draft(None);
                }
                DestroyWindow(self.hwnd);
            }
        }
    }
    unsafe fn command(&self, id: u16) {
        self.ribbon_snapshot.set(None);
        if id == MINIMIZE || id == MAXIMIZE {
            ShowWindow(
                self.hwnd,
                if id == MINIMIZE {
                    SW_MINIMIZE
                } else if IsZoomed(self.hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                },
            );
            return;
        }
        if self.job.borrow().is_some() {
            return;
        }
        if self.pdf_command(id) {
            return;
        }
        let e = self.typing_editor();
        match id {
            FOLD => {
                self.folded.set(!self.folded.get());
                self.layout();
            }
            FILE | VIEW | COLOR | MARK => {
                self.flyout(id);
                return;
            }
            ALIGN_MENU | FONT | SIZE | HEADING | OBJECTS | TABLE | SPACING | LIST | PASTE_MENU
            | DATE => {
                self.menu(id);
                return;
            }
            PREVIEW..=GROW_PIC => {
                if let Err(msg) = self.layout_command(id) {
                    self.message(&msg, MB_ICONWARNING);
                }
                self.update();
            }
            ROW_ABOVE..=FIT_TABLE => {
                if let Err(err) = e.table_action(id) {
                    self.message(&err, MB_ICONINFORMATION);
                }
                self.update();
            }
            RULE => {
                if e.insert_rule() {
                    self.refresh_rules();
                } else {
                    self.message(
                        "Place the cursor outside an existing table to insert a new block.",
                        MB_ICONINFORMATION,
                    );
                }
            }
            DARK => {
                self.dark.set(!self.dark.get());
                prefs::update(|p| p.dark = self.dark.get());
                ui::dialogs::set_mode(self.dark.get());
                self.layout();
            }
            NEW => self.request(Action::New),
            NEW_NOTEBOOK => self.request(Action::NewNotebook),
            OPEN => {
                if let Some(path) = self.dialog(false, false, None) {
                    self.request(Action::Open(path));
                }
            }
            SAVE | AS | PDF => self.save(id == AS, id == PDF, None),
            PAGE_SETUP => self.printer.setup(self),
            PRINT => {
                if let Err(err) = print::print(self, e, &self.name()) {
                    self.message(&err, MB_ICONERROR);
                }
            }
            EXIT => {
                self.request(Action::Close);
                return;
            }
            UNDO | REDO if e.0 == self.edit.get().0 && self.picture_history(id == REDO) => {}
            UNDO | REDO | CUT | COPY | PASTE => {
                e.msg(
                    match id {
                        UNDO => WM_UNDO,
                        REDO => edit::REDO,
                        CUT => WM_CUT,
                        COPY => WM_COPY,
                        _ => WM_PASTE,
                    },
                    0,
                    0,
                );
            }
            ALL => {
                e.msg(EM_SETSEL, 0, -1);
            }
            FIND | REPLACE_OPEN => {
                self.search_origin.set(e.0);
                self.finding.set(true);
                self.layout();
                let target = if id == REPLACE_OPEN && !window_text(self.search).is_empty() {
                    self.replace
                } else {
                    self.search
                };
                SetFocus(target);
                SendMessageW(target, EM_SETSEL, 0, -1);
                return;
            }
            HIDE => {
                SetFocus(self.page_window());
                self.finding.set(false);
                self.layout();
            }
            NEXT | REPLACE => {
                let needle = window_text(self.search);
                let replacement = window_text(self.replace);
                if !e.find(&needle, (id == REPLACE).then_some(replacement.as_str())) {
                    self.note.replace("No match".into());
                    SetTimer(self.hwnd, 3, 2000, None);
                } else {
                    self.note.take();
                }
                self.redraw();
                return;
            }
            TAG_TO_DO => self.press_tag(note_tags::TO_DO),
            TAG_IMPORTANT => self.press_tag('\u{2605}'),
            TAG_QUESTION => self.press_tag('\u{2753}'),
            GROW | SHRINK | SUB | SUPER | PASTE_TEXT | SINGLE..=AFTER | LIST_NONE..=LIST_LAST => {
                e.format_command(id)
            }
            AUTO_COLOR | CLEAR_MARK => self.set_color(id == CLEAR_MARK, None),
            AUTO_SAVE => self.toggle_autosave(),
            ENCRYPT => self.toggle_encryption(),
            SYNC => self.toggle_sync(),
            SYNC_CONNECT => self.sync_window(),
            SYNC_FOLDER => {
                if let Some(folder) = sync::shown().folder {
                    windows_sys::Win32::UI::Shell::ShellExecuteW(self.hwnd, w!("open"), wide(&folder.to_string_lossy()).as_ptr(), null(), null(), SW_SHOW);
                }
            }
            SHOW_SCROLL => {
                self.scrollbar.set(!self.scrollbar.get());
                prefs::update(|p| p.scrollbar = self.scrollbar.get());
                self.position_areas(true);
                if self.pdf().is_some() {
                    self.layout();
                }
            }
            HEADING_FIRST..=HEADING_LAST => e.heading((id - HEADING_FIRST) as usize),
            CLEAR_FORMAT => e.clear_format(),
            BROWSE_OBJECT => {
                if let Err(msg) = tools::browse_object(self) {
                    self.message(&msg, MB_ICONWARNING);
                }
            }
            STATUS => {
                self.status.set(!self.status.get());
                prefs::update(|p| p.status = self.status.get());
                self.layout();
            }
            NOWRAP..=PAGE_WRAP => {
                self.wrap.set(id);
                self.layout();
            }
            INCHES..=PICAS => {
                self.units.set(id);
                self.ruler.set(true);
                prefs::update(|p| p.ruler = true);
                self.layout();
            }
            DATE_FIRST..=DATE_LAST => {
                let value = tools::dates()[(id - DATE_FIRST) as usize].clone();
                e.msg(EM_REPLACESEL, 1, wide(&value).as_ptr() as _);
            }
            // In a notebook, Draw draws right on the page at once, and offers
            // the pen colors; while drawing, it stops.
            DRAW if self.in_notebook() => {
                self.toggle_ink();
                if self.inking() {
                    self.flyout(DRAW);
                }
            }
            DRAW | LINK | PARAGRAPH => {
                if let Err(msg) = tools::open(self, id) {
                    self.message(&msg, MB_ICONWARNING);
                }
                self.update();
            }
            REPLACE_ALL => {
                let n = e.replace_all(&window_text(self.search), &window_text(self.replace));
                self.note.replace(format!("{n} replaced"));
                SetTimer(self.hwnd, 3, 2500, None);
                self.update();
            }
            DIALOG => {
                if let Some((face, size)) = e.font_dialog(self.hwnd) {
                    prefs::remember_font(Some(&face), Some(size));
                }
            }
            100..=113 => {
                let face = FONTS[(id - 100) as usize];
                e.font(face);
                prefs::remember_font(Some(face), None);
            }
            200..=216 => {
                let size = SIZES[(id - 200) as usize];
                e.size(size);
                prefs::remember_font(None, Some(size * 20));
            }
            BOLD | ITALIC | UNDER | STRIKE => e.toggle(match id {
                BOLD => edit::BOLD,
                ITALIC => edit::ITALIC,
                UNDER => edit::UNDERLINE,
                _ => edit::STRIKE,
            }),

            LEFT..=OUTDENT => e.paragraph(id),
            MINUS | PLUS | RESET => {
                self.zoom.set(
                    match id {
                        RESET => 100,
                        PLUS => self.zoom.get() + 10,
                        _ => self.zoom.get() - 10,
                    }
                    .clamp(50, 250),
                );
                self.layout();
            }
            RULER if self.in_notebook() => self.toggle_tabs(),
            RULER => {
                self.ruler.set(!self.ruler.get());
                prefs::update(|p| p.ruler = self.ruler.get());
                self.layout();
            }
            SECTION_FIRST..=SECTION_LAST => self.show_section((id - SECTION_FIRST) as usize),
            TOC_TAB => self.set_toc(!self.toc_open.get()),
            TOC_FIRST..=TOC_LAST => self.toc_click((id - TOC_FIRST) as usize),
            SHOW_SIDEBAR if self.in_notebook() => self.toggle_sidebar(),
            PAGE_FIRST..=PAGE_LAST => {
                self.show_page(self.section.get(), (id - PAGE_FIRST) as usize)
            }
            NEXT_PAGE | PREVIOUS_PAGE => self.step_page(id == NEXT_PAGE),
            ABOUT => {
                self.message(&format!("Wordpad++  {}\n\nEdit DOCX, ODT, RTF, Markdown and plain text.\nOpen and save OneNote notebooks and Obsidian vaults.\nExport documents and notebooks to PDF.\n\nUse Save As to preserve the original file.", version()),MB_ICONINFORMATION);
            }
            _ => return,
        }
        if IsWindow(self.hwnd) != 0 {
            if self.dirty() {
                self.schedule_draft()
            }
            SetFocus(self.page_window());
            self.redraw();
        }
    }
}

unsafe extern "system" fn window_proc(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const App;
    if p.is_null() {
        return DefWindowProcW(h, msg, w, l);
    }
    // The main message loop owns the box. Synchronous child notifications can reenter here.

    let app = &*p;
    if matches!(msg, WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP | WM_POINTERCAPTURECHANGED)
        && app.track_pointer(msg, w, l)
    {
        return 0;
    }
    if matches!(msg, WM_CANCELMODE | WM_SIZE | WM_KILLFOCUS) {
        if app.touch_track.take().is_some() {
            app.redraw();
        }
        if msg == WM_SIZE && app.drag.get().is_some() {
            app.end_scroll();
        }
    }
    match msg {
        WM_MEASUREITEM if l != 0 => return app.measure_item(&mut *(l as *mut MEASUREITEMSTRUCT)),
        WM_DRAWITEM if l != 0 => return app.draw_item(&*(l as *const DRAWITEMSTRUCT)),
        WM_NCCALCSIZE if w != 0 => {
            if IsZoomed(h) != 0 {
                let frame = GetSystemMetrics(SM_CXSIZEFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);

                InflateRect(l as *mut RECT, -frame, -frame);
            }
            return 0;
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DWMCOLORIZATIONCOLORCHANGED | WM_SYSCOLORCHANGE => {
            app.caption.set(Caption::system());
            app.redraw();
            return DefWindowProcW(h, msg, w, l);
        }
        WM_NCHITTEST => return app.non_client(l),
        WM_CTLCOLOREDIT if l as HWND == app.search || l as HWND == app.replace || l as HWND == app.rename_box.get() => {
            return ui::dialogs::control_colors(w as _, app.dark.get(), true);
        }
        WM_SIZING => {
            app.resizing.set(true);
            return DefWindowProcW(h, msg, w, l);
        }
        WM_EXITSIZEMOVE => {
            if app.resizing.replace(false) && IsZoomed(h) == 0 && IsIconic(h) == 0 {
                let mut r = zeroed();
                if GetWindowRect(h, &mut r) != 0 {
                    if let Some(path) = size_file() {
                        save_size(&path, r.right - r.left, r.bottom - r.top, app.dpi);
                    }
                }
            }
            return DefWindowProcW(h, msg, w, l);
        }
        WM_SIZE => {
            if w != SIZE_MINIMIZED as usize {
                app.layout();
            }
        }
        WM_GETMINMAXINFO => {
            (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT {
                x: app.px(MIN_WIDTH),
                y: app.px(MIN_HEIGHT),
            };
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => app.paint(),
        WM_SETFOCUS => {
            SetFocus(if app.pdf().is_some() { app.page_window() } else { app.edit.get().0 });
        }
        WM_COMMAND => {
            if (w >> 16) as u32 == EN_SETFOCUS
                && (l as HWND == app.edit.get().0 || app.area(l as HWND).is_some())
            {
                app.search_origin.set(l as HWND);
            }
            if let Some(a) = app.area(l as HWND) {
                match (w >> 16) as u32 {
                    EN_CHANGE => {
                        ui::anchors::changed(a.editor);
                        SendMessageW(a.page, EM_SETMODIFY, 1, 0);
                        app.position_areas(false);
                        app.schedule_draft();
                        SetTimer(h, 2, 180, None);
                    }
                    EN_KILLFOCUS if GetWindowTextLengthW(a.editor.0) == 0 => {
                        ShowWindow(a.editor.0, SW_HIDE);
                    }
                    _ => {}
                }
                app.redraw();
                return 0;
            }
            if l != 0 && l as HWND == app.rename_box.get() && (w >> 16) as u32 == EN_KILLFOCUS {
                PostMessageW(h, RENAME_DONE, 0, 0);
            }
            if l as HWND == app.edit.get().0
                && (w >> 16) as u32 == EN_VSCROLL
                && app.track_visible()
            {
                app.redraw();
            }
            if l as HWND == app.edit.get().0 && (w >> 16) as u32 == EN_CHANGE {
                app.text_changed();
                ui::anchors::changed(app.edit.get());
                app.schedule_draft();
                SetTimer(h, 2, 180, None);
            }
        }
        WM_NOTIFY => {
            if l != 0 && ((*(l as *const NMHDR)).hwndFrom == app.edit.get().0
                || app.area((*(l as *const NMHDR)).hwndFrom).is_some()) {
                app.redraw();
            }
        }
        WM_LBUTTONUP | WM_CANCELMODE | WM_CAPTURECHANGED if app.drag.get().is_some() => {
            app.end_scroll()
        }
        WM_MOUSEWHEEL if w & 8 == 0 => return app.edit.get().msg(msg, w, l),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_CONTEXTMENU => {
            let mut point: POINT = zeroed();
            if msg == WM_CONTEXTMENU {
                GetCursorPos(&mut point);
                ScreenToClient(h, &mut point);
            } else {
                point = POINT {
                    x: l as i16 as _,
                    y: (l >> 16) as i16 as _,
                };
                if msg == WM_LBUTTONDOWN && app.begin_scroll(point) {
                    return 0;
                }
                if app.drag.get().is_some() {
                    app.move_scroll(point.y);
                    return 0;
                }
            }
            if msg == WM_CONTEXTMENU {
                // In the sidebar a right click opens its menu: new pages and
                // renaming. On a section tab it renames the section.
                let tab = if l != -1 { app.hit(point) } else { 0 };
                let idle = app.job.borrow().is_none();
                if idle && l != -1 && app.sidebar_menu(point) {
                } else if let Some(what) =
                    app.rename_target(tab, false).filter(|_| idle && (SECTION_FIRST..=SECTION_LAST).contains(&tab))
                {
                    app.rename_prompt(tab, what);
                } else if app.job.borrow().is_none() && app.on_track(point) && l != -1 {
                    app.menu_at(SCROLL_MENU, point);
                } else if app.job.borrow().is_none()
                    && (w as HWND == app.edit.get().0 || app.area(w as HWND).is_some())
                {
                    if w as HWND == app.edit.get().0 && app.edit.get().inside_table() {
                        app.menu_at(TABLE, point);
                    } else {
                        // Right-click (or the menu key) opens the emoji picker,
                        // at the caret when opened from the keyboard.
                        let mut at = point;
                        if l == -1 {
                            let edit = w as HWND;
                            if GetCaretPos(&mut at) != 0 {
                                at.y += app.px(20);
                                MapWindowPoints(edit, h, &mut at, 1);
                            }
                        }
                        // The emoji goes into the text box that was clicked.
                        if GetFocus() != w as HWND {
                            SetFocus(w as HWND);
                        }
                        app.emoji_picker(at);
                    }
                } else {
                    return DefWindowProcW(h, msg, w, l);
                }
                return 0;
            }
            let id = app.hit(point);
            if msg == WM_MOUSEMOVE {
                if id != 0 {
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                }
                let hot = app.on_track(point);
                if app.track_hover.replace(hot) != hot {
                    app.redraw();
                }
                if app.hover.replace(id) != id {
                    app.hover_changed(id);
                    app.redraw();
                }
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut t);
            } else if id != 0 {
                app.hide_tip();
                // A double click on a tab renames it; the first click has
                // already opened it.
                let now = GetMessageTime() as u32;
                let (last, at) = app.last_click.get();
                let double = last == id && now.wrapping_sub(at) <= GetDoubleClickTime();
                app.last_click.set((id, if double { 0 } else { now }));
                match app.rename_target(id, true).filter(|_| double && app.job.borrow().is_none()) {
                    Some(what) => app.rename_prompt(id, what),
                    None => app.command(id),
                }
            } else if !app.click_page_margin(point) {
                app.ruler_click(point);
            }
        }
        WM_MOUSELEAVE => {
            app.track_hover.set(false);
            app.hover.set(0);
            app.hide_tip();
            app.redraw();
        }
        // The rename box lost the focus: close it once it has finished
        // telling us.
        RENAME_DONE => app.close_rename(),
        WM_TIMER => match w {
            1 => app.finish(),
            ui::notebook::TIP_TIMER => app.show_tip(),
            autosave::TIMER => app.draft_tick(),
            SYNC_TIMER => app.sync_tick(),
            WATCH_TIMER => app.watch_tick(),
            TOAST_TIMER => {
                KillTimer(h, TOAST_TIMER);
                app.hide_tip();
            }
            4 => app.repeat_scroll(),
            2 => {
                KillTimer(h, 2);
                app.update();
            }
            3 => {
                KillTimer(h, 3);
                app.note.take();
                app.redraw();
            }
            _ => {}
        },
        WM_DROPFILES => {
            let mut buf = [0u16; 32768];
            let n = DragQueryFileW(w as _, 0, buf.as_mut_ptr(), buf.len() as _);
            DragFinish(w as _);
            if n > 0 {
                app.request(Action::Open(
                    std::ffi::OsString::from_wide(&buf[..n as usize]).into(),
                ));
            }
        }
        WM_QUERYENDSESSION => {
            if let Some(p) = app.pdf() {
                return p.session_ends() as isize;
            }
            if app.dirty() && !app.keep_on_close() {
                return 0;
            }
            return 1;
        }
        WM_CLOSE => app.request(Action::Close),
        WM_DESTROY => {
            onenote_write::forget_played();
            sync::leave();
            PostQuitMessage(0)
        }
        _ => return DefWindowProcW(h, msg, w, l),
    }
    0
}

unsafe fn shortcut(app: &App, m: &MSG) -> bool {
    let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
    // Plain Down navigates the document without changing the displayed
    // ribbon state. The next edit, click or command uses live formatting.
    if (matches!(m.message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_SYSKEYDOWN)
        || (m.message == WM_KEYDOWN
            && (m.wParam != VK_DOWN as usize || ctrl || GetKeyState(VK_SHIFT as i32) < 0)))
        && app.ribbon_snapshot.take().is_some() {
            app.redraw();
        }
    // The wheel over the OneNote page tabs scrolls them.
    if m.message == WM_MOUSEWHEEL && !ctrl && app.wheel_pages(m) {
        return true;
    }
    if let Some(p) = app.pdf() {
        if m.message == WM_MOUSEWHEEL && m.hwnd != p.pages && !p.is_typing() {
            SendMessageW(p.pages, m.message, m.wParam, m.lParam);
            return true;
        }
        if m.message == WM_MOUSEWHEEL {
            return false;
        }
        if m.message == WM_KEYDOWN && GetKeyState(VK_MENU as i32) >= 0 {
            if m.hwnd == app.search {
                // There is no second box to go to.
                if m.wParam == VK_TAB as usize {
                    p.focus();
                    return true;
                }
            } else if let Some(done) = p.key(m.wParam as u16) {
                return done;
            }
        }
    }
    if m.message == WM_MOUSEWHEEL && ctrl {
        app.command(if (m.wParam as i32) > 0 { PLUS } else { MINUS });
        return true;
    }
    if m.message == WM_SYSKEYDOWN && !ctrl {
        let id = match m.wParam {
            70 => FILE,
            86 => VIEW,
            _ => return false,
        };
        app.command(id);
        return true;
    }
    if m.message != WM_KEYDOWN || GetKeyState(VK_MENU as i32) < 0 {
        return false;
    }
    // In the box for renaming a tab, Enter renames and Escape leaves it.
    if !m.hwnd.is_null() && m.hwnd == app.rename_box.get() {
        match m.wParam as u16 {
            VK_RETURN => app.commit_rename(),
            VK_ESCAPE => app.close_rename(),
            65 if ctrl => {
                SendMessageW(m.hwnd, EM_SETSEL, 0, -1);
            }
            _ => return false,
        }
        return true;
    }
    if m.wParam == VK_ESCAPE as usize && app.area(m.hwnd).is_some() {
        SetFocus(app.edit.get().0);
        return true;
    }
    let field = m.hwnd == app.search || m.hwnd == app.replace;
    let k = m.wParam as u16;
    if (m.hwnd == app.edit.get().0 || m.hwnd == app.hwnd)
        && !ctrl
        && GetKeyState(VK_SHIFT as i32) >= 0
        && matches!(k, VK_DOWN | VK_UP)
    {
        let editor = app.edit.get();
        if k == VK_DOWN && app.ribbon_snapshot.get().is_none() {
            app.ribbon_snapshot
                .set(Some((editor.format(), editor.para())));
        }
        editor.vertical_arrow(k, m.lParam);
        return true;
    }
    if field && k == VK_TAB {
        SetFocus(if m.hwnd == app.search {
            app.replace
        } else {
            app.search
        });
        return true;
    }
    if field && ctrl && k == 65 {
        SendMessageW(m.hwnd, EM_SETSEL, 0, -1);
        return true;
    }
    let id = match k {
        VK_ESCAPE if app.finding.get() => HIDE,
        VK_RETURN if field => {
            if m.hwnd == app.replace {
                REPLACE
            } else {
                NEXT
            }
        }
        VK_F3 => {
            if app.finding.get() {
                NEXT
            } else {
                FIND
            }
        }
        _ if !ctrl => return false,
        87 => EXIT,
        78 => NEW,
        79 => OPEN,
        83 => {
            if GetKeyState(VK_SHIFT as i32) < 0 {
                AS
            } else {
                SAVE
            }
        }
        80 if GetKeyState(VK_SHIFT as i32) < 0 => PREVIEW,
        80 => PRINT,
        70 => FIND,
        72 => REPLACE_OPEN,
        VK_F1 => FOLD,
        // Ctrl+Page Down and Ctrl+Page Up move between OneNote pages.
        VK_NEXT if app.in_notebook() || app.pdf().is_some() => NEXT_PAGE,
        VK_PRIOR if app.in_notebook() || app.pdf().is_some() => PREVIOUS_PAGE,
        _ if field => return false,
        75 => LINK,
        // OneNote's shortcuts for its tags.
        49..=51 if app.in_notebook() => TAG_TO_DO + (k - 49),
        49 => SINGLE,
        50 => DOUBLE,
        53 => LINE_150,
        68 if GetKeyState(VK_SHIFT as i32) < 0 => DATE,
        VK_OEM_4 => SHRINK,
        VK_OEM_6 => GROW,
        86 if GetKeyState(VK_SHIFT as i32) < 0 => PASTE_TEXT,
        66 => BOLD,
        73 => ITALIC,
        85 => UNDER,
        76 => LEFT,
        69 => CENTER,
        82 => RIGHT,
        74 => JUSTIFY,
        65 => ALL,
        89 => REDO,
        90 => UNDO,
        68 => DIALOG,
        VK_OEM_PLUS | VK_ADD => PLUS,
        VK_OEM_MINUS | VK_SUBTRACT => MINUS,
        48 => RESET,
        _ => return false,
    };
    app.command(id);
    true
}

// Match the Letter sheet used in page preview at 96 logical pixels/inch.
const LETTER_WIDTH: i32 = 96 * 17 / 2;
const LETTER_HEIGHT: i32 = 96 * 11;
const MIN_WIDTH: i32 = 700;
const MIN_HEIGHT: i32 = 430;
const CHROME_HEIGHT: i32 = RIBBON_BOTTOM;

fn size_file() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    dir.is_absolute()
        .then(|| dir.join("Wordpad++").join("window-size.txt"))
}

fn save_size(path: &std::path::Path, w: i32, h: i32, dpi: i32) {
    let logical = |v: i32| (v * 96 + dpi / 2) / dpi;
    if let Some(folder) = path.parent() {
        if std::fs::create_dir_all(folder).is_ok() {
            let _ = std::fs::write(path, format!("{} {}", logical(w), logical(h)));
        }
    }
}
fn read_size(path: &std::path::Path) -> Option<(i32, i32)> {
    let data = std::fs::read_to_string(path).ok()?;
    let (w, h) = data.trim().split_once(' ')?;
    let size = (w.parse().ok()?, h.parse().ok()?);
    matches!(size, (MIN_WIDTH..=32768, MIN_HEIGHT..=32768)).then_some(size)
}
fn opening_bounds(work: RECT, dpi: i32, saved: Option<(i32, i32)>) -> RECT {
    let px = |v: i32| (v * dpi + 48) / 96;
    let dimension = |requested: i32, available: i32, min: i32| {
        let margin = if saved.is_some() { 0 } else { px(32) };
        px(requested)
            .min((available - margin).max(px(min)))
            .min(available)
    };
    let (w, h) = saved.unwrap_or((LETTER_WIDTH, LETTER_HEIGHT + CHROME_HEIGHT));
    let width = dimension(w, work.right - work.left, MIN_WIDTH);
    let height = dimension(h, work.bottom - work.top, MIN_HEIGHT);
    let left = work.left + (work.right - work.left - width) / 2;
    let top = work.top + (work.bottom - work.top - height) / 2;
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

unsafe fn run() -> files::Result<()> {
    SetProcessDPIAware();
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    if LoadLibraryW(w!("Msftedit.dll")).is_null() {
        return Err("Windows Rich Edit is unavailable.".into());
    }
    let inst = GetModuleHandleW(null());
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: inst,
        lpszClassName: w!("WordpadPlusPlusWindow"),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hIcon: LoadIconW(inst, 1usize as _),
        ..zeroed()
    };
    RegisterClassW(&class);
    let d = GetDpiForSystem() as i32;
    let mut work: RECT = zeroed();
    if SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0) == 0 {
        work.right = GetSystemMetrics(SM_CXSCREEN);
        work.bottom = GetSystemMetrics(SM_CYSCREEN);
    }
    let bounds = opening_bounds(work, d, size_file().as_deref().and_then(read_size));
    let h = CreateWindowExW(
        0,
        class.lpszClassName,
        w!("Wordpad++"),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        bounds.left,
        bounds.top,
        bounds.right - bounds.left,
        bounds.bottom - bounds.top,
        null_mut(),
        null_mut(),
        inst,
        null(),
    );
    if h.is_null() {
        return Err("Could not create a window.".into());
    }
    let app = App::create(h)?;
    SetWindowLongPtrW(h, GWLP_USERDATA, ptr(&*app));
    SetWindowPos(
        h,
        null_mut(),
        0,
        0,
        0,
        0,
        SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED,
    );
    // Dialogs follow a dark mode remembered from last time.
    if app.dark.get() {
        ui::dialogs::set_mode(true);
    }
    let _dialogs = ui::dialogs::watch(app.hwnd, app.dark.get());
    SetTimer(h, WATCH_TIMER, crate::watch::EVERY, None);
    DragAcceptFiles(h, 1);
    app.layout();
    app.update();
    ShowWindow(h, SW_SHOW);
    SetFocus(app.edit.get().0);
    if let Some(path) = path {
        app.request(Action::Open(path));
    } else {
        app.resume_draft(None);
    }
    // A code from before that still works.
    sync::resume();
    app.watch_sync();
    let mut msg: MSG = zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        if !shortcut(&app, &msg) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    DeleteObject(app.small_font);
    Ok(())
}
fn main() {
    unsafe {
        let ole = OleInitialize(null());
        if let Err(e) = run() {
            MessageBoxW(null_mut(), wide(&e).as_ptr(), w!("Wordpad++"), MB_ICONERROR);
        }
        if ole >= 0 {
            OleUninitialize();
        }
    }
}
