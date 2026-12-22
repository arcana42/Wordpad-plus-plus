// Windows crate root, included from main.rs. Uses Rich Edit, GDI and GDI+.
// The document modules shared with Linux are declared in main.rs.
mod autosave;
mod edit;
mod frame;
mod layout;
#[cfg(test)]
mod layout_tests;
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
    Read,
    /// Reading a version of the document at `doc`.
    ReadVersion { doc: PathBuf, version: history::Version },
    Write(Option<Action>),
    Pdf,
}
enum Outcome {
    Open(Content, Option<Vec<u8>>),
    Notebook(Vec<onenote::Section>),
    Vault(obsidian::Opened),
    Saved { preserved: bool },
    ConfirmRebuild(Content),
}
struct Job {
    path: PathBuf,
    task: Task,
    worker: JoinHandle<files::Result<Outcome>>,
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
    recent: RefCell<recent::Recent>,
    folded: Cell<bool>,
    status: Cell<bool>,
    scrollbar: Cell<bool>,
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
            recent: RefCell::new(recent::Recent::load()),
            folded: Cell::new(false),
            status: Cell::new(prefs.status),
            scrollbar: Cell::new(prefs.scrollbar),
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
            section: Cell::new(0),
            tabs: Cell::new(true),
            page_scroll: Cell::new(0),
            sidebar_shown: Cell::new(false),
            show_pages: Cell::new(true),
            toc_open: Cell::new(false),
            toc_folders: RefCell::default(),
            renamed: Cell::new(false),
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
        if let Some(p) = self.autosave.recovered.borrow().as_ref() {
            return format!(
                "Recovered copy of {}",
                p.file_name().unwrap_or_default().to_string_lossy()
            );
        }
        let name = self
            .path
            .borrow()
            .as_deref()
            .and_then(onenote::display_name)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into());
        match self.version.borrow().as_ref() {
            Some(date) => format!("{name} (version from {date})"),
            None => name,
        }
    }
    unsafe fn title(&self) -> String {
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
        // Any document can also be saved as OneNote files or an Obsidian
        // vault (filters 5 to 8).
        let notebook = save && !pdf && self.in_notebook();
        let filter = wide(&if pdf {
            "PDF document (*.pdf)\0*.pdf\0".to_string()
        } else if save {
            let mut f = filters.to_string();
            for (ext, name) in onenote_write::NOTEBOOK_FORMATS {
                let pattern = if ext == "vault" { "*.*".to_string() } else { format!("*.{ext}") };
                f += &format!("{name}\0{pattern}\0");
            }
            f += "Markdown (*.md)\0*.md\0";
            f
        } else {
            format!(
                "Documents\0*.docx;*.odt;*.rtf;*.txt;*.one;*.onetoc2;*.onepkg;*.md\0{filters}OneNote (*.one, *.onetoc2, *.onepkg)\0*.one;*.onetoc2;*.onepkg\0Markdown and Obsidian notes (*.md)\0*.md\0All files, opened as UTF-8 text (*.*)\0*.*\0"
            )
        });
        ofn.lpstrFilter = filter.as_ptr();
        // A notebook not yet saved (a recovered one) is saved as OneNote.
        ofn.nFilterIndex = if notebook { 5 } else if save && !pdf { 2 } else { 1 };
        if save {
            // A recovered copy suggests the name of the file it came from.
            let recovered = self.path.borrow().is_none().then(|| self.autosave.recovered.borrow().clone()).flatten();
            if let Some(p) = self.path.borrow().as_ref().or(recovered.as_ref()) {
                if !pdf && recovered.is_none() {
                    ofn.nFilterIndex = match extension(p).as_str() {
                        _ if notebook && self.vault.borrow().is_some() => 8,
                        "one" => 5,
                        "onetoc2" => 6,
                        "onepkg" => 7,
                        "odt" => 2,
                        "rtf" => 3,
                        "txt" => 4,
                        "md" => 9,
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
                8 => null(),
                9 => w!("md"),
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
        if save && !pdf && ofn.nFilterIndex == 8 {
            // A vault is a folder: mark the choice for save_as.
            let mut name = path.into_os_string();
            name.push(".vault");
            return Some(PathBuf::from(name));
        }
        if save && path.extension().is_none() {
            path.set_extension(if pdf {
                "pdf"
            } else {
                ["docx", "odt", "rtf", "txt", "one", "onetoc2", "onepkg", "vault", "md"]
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

        let worker = std::thread::spawn(move || match data {
            None => match onenote::open(&target) {
                Some(notebook) => notebook.map(Outcome::Notebook),
                // A vault folder, or a note inside one, opens the whole vault.
                None => match obsidian::open(&target) {
                    Some(vault) => vault.map(Outcome::Vault),
                    None => files::open(&target).map(|(c, b)| Outcome::Open(c, b)),
                },
            },
            Some(content) => {
                if let (Some(source), Content::Document(doc)) = (source, &content) {
                    if source.ext == extension(&target) {
                        let Some(bytes) = source.save(doc) else {
                            return Ok(Outcome::ConfirmRebuild(content));
                        };
                        files::write_package(&target, &bytes)?;
                        history::record_save(&target);
                        return Ok(Outcome::Saved { preserved: true });
                    }
                }
                files::save(&target, content)?;
                history::record_save(&target);
                Ok(Outcome::Saved { preserved: false })
            }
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
        match worker
            .join()
            .unwrap_or_else(|_| Err("The conversion stopped unexpectedly.".into()))
        {
            Err(err) => {
                self.message(&err, MB_ICONERROR);
            }
            Ok(Outcome::Open(content,bytes))=>match task {
                Task::ReadVersion { doc, version } => self.install_version(doc, version, content, bytes),
                _ => self.install(Some(path),content,bytes),
            },
            Ok(Outcome::Notebook(sections)) => self.install_notebook(Some(path), sections, None, (0, 0)),
            Ok(Outcome::Vault(v)) => {
                let root = v.root.clone();
                self.install_notebook(Some(v.root), v.sections, Some(v.notes), v.focus);
                if self.in_notebook() {
                    self.vault.replace(Some(root));
                }
            }
            Ok(Outcome::ConfirmRebuild(_)) if quiet => {
                // Saving would simplify the document: keep the recovery copy.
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
            Ok(Outcome::Saved{preserved}) => match task {
                Task::Write(action) => {
                    self.recent.borrow_mut().remember(&path);
                    self.reset_draft(Some(&path));
                    self.path.replace(Some(path));
                    self.version.take();
                    if preserved{
                        self.note.replace("Saved with original layout".into());
                        SetTimer(self.hwnd,3,3000,None);
                    }else{self.source.take();}
                    self.set_clean();
                    then = action;
                }
                Task::Pdf => {
                    self.note.replace("PDF exported".into());
                    SetTimer(self.hwnd, 3, 3000, None);
                }
                _ => {}
            },
        }
        SetFocus(self.edit.get().0);
        self.update();
        if let Some(action) = then {
            self.perform(action);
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
        match Editor::create(self.hwnd, data) {
            Err(err) => {
                self.message(&err, MB_ICONERROR);
            }
            Ok(e) => {
                // Pictures in documents are resized by their corners too.
                ui::floats::attach(e);
                self.leave_notebook();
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
                self.path.replace(path);
                self.layout();
                SetFocus(e.0);
                self.update();
            }
        }
    }
    unsafe fn capture(&self, ext: &str) -> files::Result<Content> {
        if self.in_notebook() {
            return self.capture_notebook(ext);
        }
        let mut content = self.edit.get().export_for(ext)?;
        if let Content::Document(doc) = &mut content {
            tools::capture_objects(self.edit.get(), doc)?;
            self.objects.borrow().restore(doc)?;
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
        // OneNote files are read only: saving asks for a new file.
        let read_only = current.as_deref().is_some_and(onenote::is_path);
        let Some(path) = (if as_new || pdf || current.is_none() || read_only {
            self.dialog(true, pdf, format)
        } else {
            current.clone()
        }) else {
            return;
        };
        if !pdf && onenote_write::is_notebook_format(&extension(&path)) {
            return self.save_notebook_to(path, after);
        }
        if extension(&path)=="rtf" && (self.objects.borrow().margins.is_some()||!self.objects.borrow().entries.is_empty())
            && self.message("RTF saves the continuous editing view. Headers, columns and nested table layout can be lost. Continue?",MB_YESNO|MB_ICONWARNING|MB_DEFBUTTON2)!=IDYES{return;}
        // Text files of any kind (.txt, .md, .log, ...) save as plain text.
        // Saving a text file back to itself doesn't ask: it is text already.
        let txt = files::is_text(&extension(&path)) && current.as_deref() != Some(path.as_path());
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
        let document = !self.in_notebook();
        let written = self.capture_sections().and_then(|sections| {
            let target = if ext == "vault" { path.with_extension("") } else { path.clone() };
            onenote_write::save_as(&target, &ext, &sections)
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
            self.start(opened, Task::Read, None);
            return;
        }
        self.reset_draft(Some(&opened));
        self.path.replace(Some(opened));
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
    /// question (untitled, read only, an earlier version, or RTF that would
    /// lose layout) keeps its recovery copy, which opens again next time.
    unsafe fn keep_changes(&self, action: Action) {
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
        !onenote::is_path(&path)
            && self.version.borrow().is_none()
            && !(extension(&path) == "rtf" && (objects.margins.is_some() || !objects.entries.is_empty()))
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
                if !self.resume_draft(Some(&path)) {
                    self.start(path, Task::Read, None);
                }
            }
            Action::OpenVersion(doc, version) => {
                self.start(version.file.clone(), Task::ReadVersion { doc, version }, None);
            }
            Action::Close => {
                if !self.dirty() {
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
                SetFocus(e.0);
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
            GROW | SHRINK | SUB | SUPER | PASTE_TEXT | SINGLE..=AFTER | LIST_NONE..=LIST_LAST => {
                e.format_command(id)
            }
            AUTO_COLOR | CLEAR_MARK => self.set_color(id == CLEAR_MARK, None),
            AUTO_SAVE => self.toggle_autosave(),
            SHOW_SCROLL => {
                self.scrollbar.set(!self.scrollbar.get());
                prefs::update(|p| p.scrollbar = self.scrollbar.get());
                self.position_areas(true);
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
            SetFocus(self.typing_editor().0);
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
            SetFocus(app.edit.get().0);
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
                && app.scrollbar.get()
            {
                app.redraw();
            }
            if l as HWND == app.edit.get().0 && (w >> 16) as u32 == EN_CHANGE {
                app.text_changed();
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
            if app.dirty() && !app.keep_on_close() {
                return 0;
            }
            return 1;
        }
        WM_CLOSE => app.request(Action::Close),
        WM_DESTROY => PostQuitMessage(0),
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
        VK_NEXT if app.in_notebook() => NEXT_PAGE,
        VK_PRIOR if app.in_notebook() => PREVIOUS_PAGE,
        _ if field => return false,
        75 => LINK,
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

#[test]
fn window_size_and_dpi() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("window-size.txt");
    let screen = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    let first = opening_bounds(screen, 96, read_size(&path));
    assert_eq!(first.right - first.left, 816);
    assert!(first.top >= 0 && first.bottom <= 1040);
    let tall = opening_bounds(
        RECT {
            bottom: 1600,
            ..screen
        },
        96,
        None,
    );
    assert_eq!(tall.bottom - tall.top - CHROME_HEIGHT, 1056);
    save_size(&path, 1350, 900, 144);
    let next = opening_bounds(screen, 96, read_size(&path));
    assert_eq!((next.right - next.left, next.bottom - next.top), (900, 600));
    std::fs::write(&path, "bad size").unwrap();
    assert!(read_size(&path).is_none());
    let small = opening_bounds(
        RECT {
            left: 40,
            right: 900,
            bottom: 660,
            ..screen
        },
        144,
        Some((1500, 1200)),
    );
    assert_eq!(
        (small.left, small.top, small.right, small.bottom),
        (40, 0, 900, 660)
    );
}

unsafe fn run() -> files::Result<()> {
    SetProcessDPIAware();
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
    let _dialogs = ui::dialogs::watch(&app);
    DragAcceptFiles(h, 1);
    app.layout();
    app.update();
    ShowWindow(h, SW_SHOW);
    SetFocus(app.edit.get().0);
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    if let Some(path) = path {
        app.request(Action::Open(path));
    } else {
        app.resume_draft(None);
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]

    fn edit_save_reopen() {
        let _desktop = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            OleInitialize(null());
            assert!(!LoadLibraryW(w!("Msftedit.dll")).is_null());
            let h = CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                1000,
                700,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            let e = Editor::create(
                h,
                Content::Plain("Café Phoenix 東京\r\nParagraph two".into()),
            )
            .unwrap();
            assert!(e.find("Phoenix", None));
            e.toggle(edit::BOLD);
            e.size(18);
            e.paragraph(CENTER);
            assert!(e.format().active(edit::BOLD));
            assert!(e.dirty());
            let dir = tempfile::TempDir::new().unwrap();
            for ext in ["rtf", "docx", "odt"] {
                let path = dir.path().join(format!("test.{ext}"));
                files::save(&path, e.export_for(ext).unwrap()).unwrap();
                let loaded = Editor::create(h, files::load(&path).unwrap()).unwrap();
                let text = window_text(loaded.0);
                println!("{ext}: {text:?}");
                assert!(text.contains("Café Phoenix 東京") && text.contains("Paragraph two"));
                assert!(loaded.find("Phoenix", None));
                assert!(loaded.format().active(edit::BOLD), "{ext}");
                assert_eq!(loaded.format().height, 360);
                assert_eq!(loaded.para().align, 3);
                loaded.find("Phoenix", Some("New"));
                assert!(window_text(loaded.0).contains("Café New"));
                DestroyWindow(loaded.0);
            }
            DestroyWindow(h);
            OleUninitialize();
        }
    }
}

#[cfg(test)]
/// In a OneNote notebook a picture is dragged out of the text and placed on
/// the page, drawn there, moved, deleted and undone, and keeps its place
/// when the notebook is saved in each OneNote format and opened again.
#[test]
fn native_placed_pictures() {
    let _desktop = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let drafts = tempfile::tempdir().unwrap();
        let (h, app) = test_window(w!("WordpadPlusPlusPlacedTest"), 760, Some(drafts.path()));
        ShowWindow(h, SW_SHOW);
        app.layout();
        let png = |r: u8, g: u8, b: u8| {
            let mut pixmap = tiny_skia::Pixmap::new(120, 80).unwrap();
            pixmap.fill(tiny_skia::Color::from_rgba8(r, g, b, 255));
            pixmap.encode_png().unwrap()
        };
        let (red, blue) = (png(220, 30, 30), png(30, 90, 200));
        let picture = |data: &[u8], at: Option<(i32, i32)>| {
            let mut p = pages::picture(data.to_vec(), false).unwrap();
            p.width = 1800;
            p.height = 1200;
            p.at = at;
            p
        };
        let para = |text: &str| {
            let mut p = odt::Paragraph::default();
            p.runs.push((odt::Font::default(), text.to_owned()));
            p
        };
        let mut inline = odt::Paragraph::default();
        inline.extra.images.push(picture(&red, None));
        let mut end = para("End");
        end.extra.images.push(picture(&blue, Some((5760, 2880))));
        let blocks = vec![odt::Block::Para(para("Intro")), odt::Block::Para(inline), odt::Block::Para(para("Caption")), odt::Block::Para(end)];
        let sections = vec![onenote::Section {
            name: "Pictures".into(),
            color: None,
            pages: vec![
                onenote::Page { title: "Placed".into(), level: 1, blocks },
                onenote::Page { title: "Other".into(), level: 1, blocks: vec![odt::Block::Para(para("Other page"))] },
            ],
        }];
        app.install_notebook(Some(PathBuf::from(r"C:\Notes\Pictures.one")), sections, None, (0, 0));
        let e = app.edit.get();
        let floats = |app: &App| app.notebook.borrow()[0].pages[0].floats.clone();
        let objects = |e: Editor| e.raw_text().unwrap().iter().filter(|v| **v == 0xfffc).count();
        // The placed picture is over the page; the other is in the text.
        assert_eq!(floats(&app).len(), 1);
        assert_eq!(objects(e), 1);
        let k = GetDpiForWindow(e.0).max(1) as f64 / 1440. * app.zoom.get() as f64 / 100.;
        // Where the page's top left is, from the first line.
        let mut origin = POINTL { x: 0, y: 0 };
        e.msg(0xD6, mut_ptr(&mut origin) as _, 0);
        let spot = |at: (i32, i32)| (origin.x + (at.0 as f64 * k) as i32 + 20, origin.y + (at.1 as f64 * k) as i32 + 20);
        let lparam = |x: i32, y: i32| ((y as isize & 0xffff) << 16) | (x as isize & 0xffff);
        let drag = |e: Editor, from: (i32, i32), by: (i32, i32)| {
            SendMessageW(e.0, WM_LBUTTONDOWN, 1usize, lparam(from.0, from.1));
            for step in 1..=4 {
                let (x, y) = (from.0 + by.0 * step / 4, from.1 + by.1 * step / 4);
                SendMessageW(e.0, WM_MOUSEMOVE, 1usize, lparam(x, y));
            }
            SendMessageW(e.0, WM_LBUTTONUP, 0, lparam(from.0 + by.0, from.1 + by.1));
        };
        // Choosing the placed picture and dragging its corner resizes it,
        // keeping its shape; it can be copied, and undo puts the size back.
        let inside_blue = spot((5760, 2880));
        SendMessageW(e.0, WM_LBUTTONDOWN, 1usize, lparam(inside_blue.0, inside_blue.1));
        SendMessageW(e.0, WM_LBUTTONUP, 0, lparam(inside_blue.0, inside_blue.1));
        assert_eq!(app.float_selected.get(), Some(0));
        let px = |t: i32| (t as f64 * k).round() as i32;
        drag(e, (origin.x + px(5760 + 1800) - 2, origin.y + px(2880 + 1200) - 2), (px(900), 0));
        let big = floats(&app)[0].clone();
        assert!(big.width > 2500 && (big.height * 3 - big.width * 2).abs() < 30, "{}x{}", big.width, big.height);
        assert_eq!(big.at, Some((5760, 2880)), "resizing keeps it in place");
        assert!(app.copy_float(e, false));
        assert!(app.picture_history(false));
        assert_eq!(floats(&app)[0].width, 1800);
        app.float_selected.set(None);
        // A picture in the text is resized by its corner too.
        let raw = e.raw_text().unwrap();
        let at = raw.iter().position(|v| *v == 0xfffc).unwrap();
        let mut top = POINTL { x: 0, y: 0 };
        e.msg(0xD6, mut_ptr(&mut top) as _, at as isize);
        drag(e, (top.x + px(1800) - 2, top.y + px(1200) - 2), (px(600), px(400)));
        e.msg(EM_SETSEL, at, at as isize);
        let resized = app.objects.borrow().get(e.slot()).unwrap().images[0].clone();
        assert!(resized.width > 2200 && (resized.height * 3 - resized.width * 2).abs() < 30, "{}x{}", resized.width, resized.height);
        assert_eq!(objects(e), 1);
        assert_eq!(floats(&app).len(), 1, "it stays in the text");
        let width_there = || {
            let e = app.edit.get();
            e.msg(EM_SETSEL, at, at as isize);
            app.objects.borrow().get(e.slot()).unwrap().images[0].width
        };
        app.command(UNDO);
        assert_eq!((width_there(), objects(e)), (1800, 1), "one undo puts the size back");
        app.command(REDO);
        assert_eq!((width_there(), objects(e)), (resized.width, 1));
        // Draw draws right on the page: each stroke joins one transparent
        // picture placed where it was drawn, and can be undone.
        // Draw offers the pen colors, which are the highlighter's, with neon
        // orange; closing them without choosing leaves the pen ready.
        let pens = crate::ui::flyout::palette_colors(&app, DRAW);
        assert_eq!(pens.iter().map(|p| p.0).collect::<Vec<_>>(), crate::shared::MARKERS);
        assert!(pens.contains(&(0xff5f1f, false)) && !pens.iter().any(|p| p.0 == 0x808000));
        PostMessageW(app.hwnd, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        app.command(DRAW);
        assert!(app.inking());
        app.draw_with(0xff5f1f);
        assert!(app.inking());
        assert!(crate::ui::flyout::palette_colors(&app, DRAW).contains(&(0xff5f1f, true)));
        let ink_spot = spot((7200, 7200));
        drag(e, ink_spot, (120, 40));
        let drawn = floats(&app);
        assert_eq!(drawn.len(), 2);
        let ink = drawn[1].at.unwrap();
        // spot() is 20 pixels (300 twips) past the point it is given.
        let expected = 7200 + (20. / k) as i32 - crate::ink::PEN;
        assert!((ink.0 - expected).abs() < 60 && (ink.1 - expected).abs() < 60, "{ink:?}");
        let png = tiny_skia::Pixmap::decode_png(&drawn[1].data).unwrap();
        assert!(
            png.pixels().iter().any(|p| p.alpha() == 255 && p.red() > 200 && p.green() < 140 && p.blue() < 80),
            "drawn in neon orange"
        );
        // Another pen color carries on the same drawing.
        app.draw_with(crate::ink::COLOR);
        assert!(app.inking());
        drag(e, (ink_spot.0, ink_spot.1 + 60), (80, 0));
        let grown = floats(&app);
        assert_eq!(grown.len(), 2, "the second stroke joins the drawing");
        assert!(grown[1].height > drawn[1].height);
        assert!(app.picture_history(false));
        assert_eq!(floats(&app)[1].data, drawn[1].data, "undo takes the last stroke away");
        app.command(DRAW);
        assert!(!app.inking(), "Draw while drawing stops");
        app.draw_with(0xff5f1f);
        SendMessageW(e.0, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        assert!(!app.inking(), "Esc stops drawing");
        assert!(app.picture_history(false));
        assert_eq!(floats(&app).len(), 1);
        // Typing stops it too, and the typing goes into the text.
        app.toggle_ink();
        SendMessageW(e.0, WM_KEYDOWN, VK_SHIFT as usize, 0);
        assert!(app.inking(), "a modifier alone doesn't");
        let before = e.raw_text().unwrap().len();
        e.msg(EM_SETSEL, before, before as isize);
        SendMessageW(e.0, WM_CHAR, 'q' as usize, 0);
        assert!(!app.inking(), "typing stops drawing");
        assert_eq!(e.raw_text().unwrap().len(), before + 1);
        e.msg(EM_UNDO, 0, 0);
        app.float_selected.set(None);
        // It is drawn where it is placed.
        UpdateWindow(e.0);
        InvalidateRect(e.0, null(), 0);
        UpdateWindow(e.0);
        let dc = GetDC(e.0);
        let (x, y) = spot((5760, 2880));
        assert_eq!(GetPixel(dc, x, y), 0xC85A1E, "the placed picture is drawn");
        ReleaseDC(e.0, dc);
        // Drag the picture out of the text.
        let raw = e.raw_text().unwrap();
        let c = raw.iter().position(|v| *v == 0xfffc).unwrap();
        let mut top = POINTL { x: 0, y: 0 };
        e.msg(0xD6, mut_ptr(&mut top) as _, c as _);
        drag(e, (top.x + 10, top.y + 10), (300, 300));
        let placed = floats(&app);
        assert_eq!(placed.len(), 2, "dragged out of the text");
        assert_eq!(objects(e), 0, "no longer in the text");
        let moved = placed[1].at.unwrap();
        let expected = (((top.x - origin.x + 300) as f64 / k) as i32, ((top.y - origin.y + 300) as f64 / k) as i32);
        assert!((moved.0 - expected.0).abs() <= 30 && (moved.1 - expected.1).abs() <= 30, "{moved:?} {expected:?}");
        assert!(e.dirty());
        // Undo puts it back in the text; drag it out again.
        app.command(UNDO);
        assert_eq!((floats(&app).len(), objects(e)), (1, 1), "undone");
        drag(e, (top.x + 10, top.y + 10), (300, 300));
        assert_eq!((floats(&app).len(), objects(e)), (2, 0));
        // Move the other placed picture.
        drag(e, spot((5760, 2880)), (-60, 90));
        let at = floats(&app)[0].at.unwrap();
        assert!((at.0 - (5760 - (60. / k) as i32)).abs() <= 20 && (at.1 - (2880 + (90. / k) as i32)).abs() <= 20, "{at:?}");
        // Select it and delete it; undo brings it back.
        let (x, y) = spot(at);
        drag(e, (x, y), (0, 0));
        assert_eq!(app.float_selected.get(), Some(0));
        // Another key lets it go without deleting it; select it again.
        SendMessageW(e.0, WM_KEYDOWN, VK_RIGHT as _, 0);
        assert_eq!(app.float_selected.get(), None);
        SendMessageW(e.0, WM_KEYDOWN, VK_BACK as _, 0);
        assert_eq!(floats(&app).len(), 2, "Backspace works on the text once the picture is let go");
        drag(e, (x, y), (0, 0));
        assert_eq!(app.float_selected.get(), Some(0));
        SendMessageW(e.0, WM_KEYDOWN, VK_DELETE as _, 0);
        assert_eq!(floats(&app).len(), 1, "deleted");
        app.command(UNDO);
        assert_eq!(floats(&app).len(), 2, "back again");
        // Reading every page for saving leaves the hidden page hidden.
        app.show_page(0, 1);
        let other = app.edit.get();
        app.show_page(0, 0);
        assert_eq!(IsWindowVisible(other.0), 0);
        // Saved and opened again, both keep their places.
        let sections = app.capture_sections().unwrap();
        assert_eq!(IsWindowVisible(other.0), 0, "a hidden page stays hidden");
        assert_ne!(IsWindowVisible(app.edit.get().0), 0, "the shown page stays shown");
        let placed_in = |sections: &[onenote::Section]| -> Vec<(i32, i32)> {
            let mut v: Vec<(i32, i32)> = sections[0].pages[0]
                .blocks
                .iter()
                .filter_map(|b| match b {
                    odt::Block::Para(p) => Some(&p.extra.images),
                    _ => None,
                })
                .flatten()
                .filter_map(|p| p.at)
                .collect();
            v.sort();
            v
        };
        let now = placed_in(&sections);
        assert_eq!(now.len(), 2);
        let dir = tempfile::tempdir().unwrap();
        for ext in ["one", "onetoc2", "onepkg"] {
            let path = onenote_write::save_as(&dir.path().join(format!("Placed {ext}.{ext}")), ext, &sections).unwrap();
            let back = onenote::open(&path).unwrap().unwrap();
            assert_eq!(placed_in(&back), now, "{ext}");
            app.install_notebook(Some(path), back, None, (0, 0));
            assert_eq!(floats(&app).len(), 2, "{ext}: placed again");
            assert_eq!(objects(app.edit.get()), 0, "{ext}: not in the text");
        }
        app.set_clean();
        DestroyWindow(h);
    }
}

#[test]
fn native_onenote_notebook() {
    use ui::notebook::SIDEBAR;
    let _desktop = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let drafts = tempfile::tempdir().unwrap();
        let (h, app) = test_window(w!("WordpadPlusPlusNotebookTest"), 700, Some(drafts.path()));
        app.layout();
        let para = |text: &str| {
            let mut p = odt::Paragraph::default();
            p.runs.push((odt::Font::default(), text.to_owned()));
            odt::Block::Para(p)
        };
        let page = |title: &str, text: &str| onenote::Page {
            title: title.into(),
            level: 1,
            blocks: vec![para(title), para(text)],
        };
        let sections = vec![
            onenote::Section {
                name: "Alpha".into(),
                color: Some(0x8aa8e4),
                pages: vec![page("One", "first"), page("Two", "second"), page("Three", "third")],
            },
            onenote::Section {
                name: "Beta".into(),
                color: None,
                pages: vec![page("Only", "beta text")],
            },
        ];
        let width = |h| {
            let mut r: RECT = zeroed();
            GetWindowRect(h, &mut r);
            r.right - r.left
        };
        let before = width(h);
        app.install_notebook(Some(PathBuf::from(r"C:\Notes\Field notes\Open Notebook.onetoc2")), sections, None, (0, 0));
        assert!(app.in_notebook());
        assert_eq!(app.name(), "Field notes");
        // Section tabs replace the ruler; the first section has three pages.
        assert_eq!(app.bars(), (true, true));
        assert!(!app.ruler_shown());
        assert!(width(h) > before && width(h) <= before + app.px(SIDEBAR));
        let shown = |app: &App| app.edit.get().visible_text().unwrap();
        assert!(shown(&app).contains("first"));
        app.command(PAGE_FIRST + 2);
        assert!(shown(&app).contains("third"));
        app.command(NEXT_PAGE);
        assert!(shown(&app).contains("first"));
        app.command(PREVIOUS_PAGE);
        assert!(shown(&app).contains("third"));
        app.edit.get().msg(EM_REPLACESEL, 1, wide("Edited ").as_ptr() as _);
        assert!(app.dirty());
        // A section with one page keeps its sidebar, and the window its width.
        let widened = width(h);
        app.command(SECTION_FIRST + 1);
        assert!(shown(&app).contains("beta text"));
        assert_eq!(app.bars(), (true, true));
        assert_eq!(width(h), widened);
        assert!(app.dirty(), "changes on other pages count");
        // Sections remember their page.
        app.command(SECTION_FIRST);
        assert!(shown(&app).contains("Edited"));
        // View → Tabs hides and shows the tabs; the sidebar stays.
        app.command(RULER);
        assert_eq!(app.bars(), (false, true));
        app.command(RULER);
        assert_eq!(app.bars(), (true, true));
        // View → Sidebar hides the sidebar, and the window narrows again.
        app.command(SHOW_SIDEBAR);
        assert_eq!(app.bars(), (true, false));
        assert_eq!(width(h), before);
        app.command(SHOW_SIDEBAR);
        assert_eq!(app.bars(), (true, true));
        // The Table of Contents: Alpha is open at its pages; Beta opens, and
        // its page opens from the tree. A click in the document closes it.
        app.command(TOC_TAB);
        assert!(app.toc_open.get());
        assert_eq!(app.tab_name(TOC_FIRST + 4).as_deref(), Some("Beta"));
        app.command(TOC_FIRST + 4);
        assert_eq!(app.tab_name(TOC_FIRST + 5).as_deref(), Some("Only"));
        app.command(TOC_FIRST + 5);
        assert!(shown(&app).contains("beta text"));
        assert!(app.toc_open.get(), "the tree stays open while browsing it");
        app.edit.get().msg(WM_LBUTTONDOWN, 1, 0);
        app.edit.get().msg(WM_LBUTTONUP, 0, 0);
        assert!(!app.toc_open.get());
        app.command(SECTION_FIRST);
        // Renaming: a section keeps its color, a page not yet opened has its
        // title line changed, and the open page's title line changes too.
        assert_eq!(app.rename_target(SECTION_FIRST + 1, true), Some(ui::notebook::Renaming::Section(1)));
        app.apply_rename(ui::notebook::Renaming::Section(1), "  Gamma  ");
        app.apply_rename(ui::notebook::Renaming::Page(0, 1), "Second page");
        app.apply_rename(ui::notebook::Renaming::Page(0, 0), "First page");
        {
            let sections = app.notebook.borrow();
            assert_eq!(sections[1].name, "Gamma");
            assert_eq!(sections[0].pages[1].title, "Second page");
            assert!(sections[0].pages[1].retitled);
            assert!(tabs::shows_title(&sections[0].pages[1].blocks, "Second page"));
        }
        assert!(shown(&app).contains("Edited"));
        app.command(PAGE_FIRST);
        assert!(shown(&app).starts_with("First page\r"), "{:?}", shown(&app));
        app.command(PAGE_FIRST + 2);
        assert!(app.dirty());
        // Saving writes every page, each starting on a new page.
        let Content::Document(doc) = app.capture("odt").unwrap() else {
            panic!("expected a document");
        };
        let text: Vec<String> = doc
            .iter()
            .filter_map(|b| match b {
                odt::Block::Para(p) => Some(p.runs.iter().map(|r| r.1.as_str()).collect()),
                _ => None,
            })
            .collect();
        for word in ["first", "second", "Edited", "third", "beta text"] {
            assert!(text.iter().any(|t| t.contains(word)), "{word} missing from {text:?}");
        }
        let breaks = doc
            .iter()
            .filter(|b| matches!(b, odt::Block::Para(p) if p.extra.page_before))
            .count();
        assert_eq!(breaks, 3);
        assert!(matches!(app.capture("rtf").unwrap(), Content::Rich(_)));
        // The edited notebook saves as OneNote files and a vault, and opens again
        // with its sections, pages and edit.
        let dir = tempfile::tempdir().unwrap();
        for ext in ["one", "onetoc2", "onepkg", "vault"] {
            let sections = app.capture_sections().unwrap();
            assert_eq!(sections.len(), 2);
            let target = dir.path().join(format!("Saved {ext}"));
            let opened = onenote_write::save_as(&target.with_extension(ext).with_extension(if ext == "vault" { "" } else { ext }), ext, &sections).unwrap();
            let back = match ext {
                "vault" => obsidian::open(&opened).unwrap().unwrap().sections,
                _ => onenote::open(&opened).unwrap().unwrap(),
            };
            let all: String = back
                .iter()
                .flat_map(|s| &s.pages)
                .map(|p| format!("{} {}", p.title, onenote::combine(&[p.blocks.clone()]).iter().filter_map(|b| match b {
                    odt::Block::Para(p) => Some(p.runs.iter().map(|r| r.1.as_str()).collect::<String>()),
                    _ => None,
                }).collect::<Vec<_>>().join(" ")))
                .collect::<Vec<_>>()
                .join(" ");
            for word in ["first", "second", "Edited", "third", "beta text"] {
                assert!(all.contains(word), "{ext}: {word} missing from {all:?}");
            }
        }
        // OneNote files are read only.
        assert!(onenote::is_path(app.path.borrow().as_deref().unwrap()));
        // The sidebar adds pages: a subpage right under page One, opened, with
        // its name asked for; then a page at the end of the section.
        app.set_clean();
        app.add_page(0, Some(0), true);
        {
            let sections = app.notebook.borrow();
            let p = &sections[0].pages[1];
            assert_eq!((p.title.as_str(), p.level, sections[0].current), ("Untitled page", 2, 1));
        }
        assert!(!app.rename_box.get().is_null(), "its name is asked for");
        assert!(shown(&app).starts_with("Untitled page"), "{:?}", shown(&app));
        assert!(app.dirty());
        app.close_rename();
        app.add_page(0, None, false);
        {
            let sections = app.notebook.borrow();
            let titles: Vec<&str> = sections[0].pages.iter().map(|p| p.title.as_str()).collect();
            assert_eq!(titles.last(), Some(&"Untitled page 2"));
            assert_eq!(sections[0].pages.last().unwrap().level, 1);
        }
        app.close_rename();
        let saved = app.capture_sections().unwrap();
        assert_eq!(saved[0].pages.len(), 5);
        // A new document leaves the notebook and brings the ruler setting back.
        app.set_clean();
        app.perform(Action::New);
        assert!(!app.in_notebook());
        assert_eq!(app.bars(), (false, false));
        DestroyWindow(h);
        DeleteObject(app.small_font);
        OleUninitialize();
    }
}

#[cfg(test)]
#[test]
fn native_window_workflow() {
    let _desktop = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let drafts = tempfile::tempdir().unwrap();
        let (h, app) = test_window(w!("WordpadPlusPlusTest"), 700, Some(drafts.path()));
        app.layout();
        app.update();
        let e = app.edit.get();
        e.msg(EM_REPLACESEL, 1, wide("One two three").as_ptr() as _);
        app.command(ALL);
        app.command(BOLD);
        app.command(ITALIC);
        app.command(UNDER);
        assert!(e.format().active(edit::BOLD));
        app.command(BULLET);
        assert_eq!(e.para().numbering, 1);
        app.command(BULLET);
        assert_eq!(e.para().numbering, 0);
        app.command(INDENT);
        assert_eq!(e.para().left, 360);
        app.command(OUTDENT);
        assert_eq!(e.para().left, 0);
        app.command(FIND);
        SetWindowTextW(app.search, wide("two").as_ptr());
        app.command(NEXT);
        SetWindowTextW(app.replace, wide("2").as_ptr());
        app.command(REPLACE);
        app.command(HIDE);
        app.command(PLUS);
        assert_eq!(app.zoom.get(), 110);
        assert_eq!(window_text(e.0), "One 2 three");
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("example.odt");
        assert!(!app.dark.get());
        app.command(DARK);
        assert!(app.dark.get());
        app.command(DARK);
        app.path.replace(Some(path.clone()));
        SendMessageW(h, WM_TIMER, autosave::TIMER, 0);
        app.command(SAVE);
        let wait = || {
            for _ in 0..500 {
                app.finish();
                if app.job.borrow().is_none() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("worker did not complete");
        };
        wait();
        assert!(!e.dirty());
        assert!(path.exists());
        assert!(!drafts
            .path()
            .read_dir()
            .unwrap()
            .flatten()
            .any(|p| extension(&p.path()) == "draft"));
        app.command(NEW);
        assert_eq!(window_text(app.edit.get().0), "");
        app.request(Action::Open(path.clone()));
        wait();
        assert_eq!(window_text(app.edit.get().0), "One 2 three");
        let loaded = app.edit.get();
        assert!(loaded.find("three", None));
        assert!(loaded.format().active(edit::BOLD));
        // Version history: each save keeps a version, and the File menu's
        // Versions pane opens one as unsaved changes to the document.
        loaded.msg(EM_SETSEL, 0, 0);
        loaded.msg(EM_REPLACESEL, 1, wide("Changed ").as_ptr() as _);
        app.command(SAVE);
        wait();
        let versions = history::list(&path);
        assert!(versions.len() >= 2 && versions.iter().all(|v| v.ext == "odt"), "{versions:?}");
        crate::prefs::update(|p| p.versions = true);
        let rows = ui::flyout::file_rows(&app);
        assert_eq!(rows.len(), versions.len().min(7), "{rows:?}");
        assert!(rows[0].0.starts_with("Today, ") && rows[0].1.starts_with("Saved · "), "{rows:?}");
        crate::prefs::update(|p| p.versions = false);
        assert!(ui::flyout::file_rows(&app).is_empty());
        app.request(Action::OpenVersion(path.clone(), versions.last().unwrap().clone()));
        wait();
        assert_eq!(window_text(app.edit.get().0), "One 2 three");
        assert!(app.edit.get().dirty());
        assert!(app.title().contains("example.odt (version from "), "{}", app.title());
        assert_eq!(app.path.borrow().as_deref(), Some(path.as_path()));
        app.edit.get().msg(EM_SETMODIFY, 0, 0);
        app.command(NEW);
        assert!(!app.title().contains("version from"));
        assert_eq!(window_text(app.edit.get().0), "");
        app.edit
            .get()
            .msg(EM_REPLACESEL, 1, wide("At close").as_ptr() as _);
        // Exercise the actual EN_CHANGE timer without a formatting command.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(7);
        loop {
            let mut message = zeroed();
            if PeekMessageW(&mut message, h, WM_TIMER, WM_TIMER, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
            if drafts
                .path()
                .read_dir()
                .unwrap()
                .flatten()
                .any(|p| extension(&p.path()) == "draft")
            {
                break;
            }
            assert!(
                std::time::Instant::now() < until,
                "typing did not create an automatic draft"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.edit
            .get()
            .msg(EM_REPLACESEL, 1, wide("!").as_ptr() as _);
        let has_draft = || {
            drafts
                .path()
                .read_dir()
                .unwrap()
                .flatten()
                .any(|p| extension(&p.path()) == "draft")
        };
        // Signing out of Windows keeps the latest changes as a draft.
        assert_eq!(SendMessageW(h, WM_QUERYENDSESSION, 0, 0), 1);
        assert!(has_draft());
        // With Auto save on, closing doesn't ask: untitled work keeps its
        // draft, which opens again at the next start.
        SendMessageW(h, WM_CLOSE, 0, 0);
        assert_eq!(IsWindow(h), 0);
        assert!(has_draft());
        DeleteObject(app.small_font);
        OleUninitialize();
    }
}

/// A real application window for tests, with Rich Edit loaded and drafts
/// kept in `drafts` (auto save off without one). Callers hold DESKTOP_TEST.
#[cfg(test)]
unsafe fn test_window(name: *const u16, height: i32, drafts: Option<&std::path::Path>) -> (HWND, Box<App>) {
    OleInitialize(null());
    LoadLibraryW(w!("Msftedit.dll"));
    let instance = GetModuleHandleW(null());
    let class = WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: name, ..zeroed() };
    RegisterClassW(&class);
    let h = CreateWindowExW(0, name, null(), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, 0, 0, 1000, height, null_mut(), null_mut(), instance, null());
    let mut app = App::create(h).unwrap();
    if let Some(dir) = drafts {
        app.autosave = autosave::AutoSave::at(Some(dir.to_path_buf()));
    }
    SetWindowLongPtrW(h, GWLP_USERDATA, ptr(&*app));
    (h, app)
}

// The application owns one Rich Edit UI thread. Keep the native tests from
// competing for process-wide Windows control initialization and focus.
#[cfg(test)]
static DESKTOP_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
#[test]
fn native_odt_rich_text() {
    let _desktop = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let parent = crate::scroll::test_host(800, 600);
        let font = odt::Font {
            link: None,
            attachment: None,
            face: "Georgia".into(),
            size: 320,
            effects: 15,
            color: Some(0x123abc),
            back: Some(0xf5ecaa),
        };
        let line = "  Title 😀  &  <test>\tLine\u{b}two";
        let doc = vec![
            odt::Paragraph {
                extra: Default::default(),
                layout: odt::Layout {
                    align: 3,
                    left: 360,
                    list: 1,
                    rule: 0,
                    ..Default::default()
                },
                runs: vec![
                    (font.clone(), line.into()),
                    (odt::Font::default(), " regular".into()),
                ],
            },
            odt::Paragraph {
                extra: Default::default(),
                layout: odt::Layout {
                    align: 1,
                    left: 0,
                    list: 0,
                    rule: 0,
                    ..Default::default()
                },
                runs: vec![(odt::Font::default(), "Japanese 東京".into())],
            },
        ];
        let e = Editor::create(
            parent,
            Content::Document(doc.into_iter().map(odt::Block::Para).collect()),
        )
        .unwrap();
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("Text 📘.odt");
        assert!(e.find("Title", None));
        files::save(&path, e.export_for("odt").unwrap()).unwrap();
        assert!(!e.dirty());
        assert!(e.format().active(edit::BOLD));
        let Content::Document(result) = files::load(&path).unwrap() else {
            panic!()
        };
        let result: Vec<_> = result
            .into_iter()
            .map(|b| match b {
                odt::Block::Para(p) => p,
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            result[0].layout,
            odt::Layout {
                align: 3,
                left: 360,
                list: 1,
                rule: 0,
                ..Default::default()
            }
        );
        assert_eq!(result[0].runs[0].0, font);
        assert_eq!(
            result[0]
                .runs
                .iter()
                .map(|r| r.1.as_str())
                .collect::<String>(),
            format!("{line} regular")
        );
        assert_eq!(
            result[1]
                .runs
                .iter()
                .map(|r| r.1.as_str())
                .collect::<String>(),
            "Japanese 東京"
        );
        DestroyWindow(parent);
        OleUninitialize();
    }
}

/// The ruler, status bar, scroll bar, dark mode and the chosen font come back
/// in the next window, and new documents start in that font.
#[cfg(test)]
#[test]
fn remembered_settings() {
    let _desktop = DESKTOP_TEST.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let window = || {
            let (_, app) = test_window(w!("WordpadPlusPlusSettingsTest"), 700, None);
            app.layout();
            app.update();
            app
        };
        let face = |e: Editor| {
            let f = e.format();
            let end = f.face.iter().position(|&c| c == 0).unwrap_or(32);
            (String::from_utf16_lossy(&f.face[..end]), f.height)
        };
        prefs::update(|p| *p = prefs::Prefs::default());
        let a = window();
        assert!(!a.dark.get() && !a.status.get() && !a.scrollbar.get() && !a.ruler.get());
        assert_eq!(face(a.edit.get()), ("Calibri".into(), 240));
        for id in [DARK, STATUS, SHOW_SCROLL, RULER] {
            a.command(id);
        }
        let georgia = FONTS.iter().position(|f| *f == "Georgia").unwrap() as u16;
        let eighteen = SIZES.iter().position(|s| *s == 18).unwrap() as u16;
        a.command(100 + georgia);
        a.command(200 + eighteen);
        let p = prefs::get();
        assert!(p.dark && p.status && p.scrollbar && p.ruler, "{p:?}");
        assert_eq!((p.face.as_str(), p.size), ("Georgia", 360));
        DestroyWindow(a.hwnd);
        drop(a);

        let b = window();
        assert!(b.dark.get() && b.status.get() && b.scrollbar.get() && b.ruler.get());
        assert_eq!(face(b.edit.get()), ("Georgia".into(), 360));
        b.install(None, Content::Plain(String::new()), None);
        let e = b.edit.get();
        e.msg(EM_REPLACESEL, 1, wide("Typed").as_ptr() as _);
        e.msg(EM_SETSEL, 0, -1);
        assert_eq!(face(e), ("Georgia".into(), 360));
        // Documents keep their own fonts.
        let doc = Editor::create(b.hwnd, Content::Rich(br"{\rtf1{\fonttbl{\f0 Arial;}}\f0\fs20 Doc}".to_vec())).unwrap();
        doc.msg(EM_SETSEL, 0, -1);
        assert_eq!(face(doc), ("Arial".into(), 200));
        DestroyWindow(doc.0);
        // Clear formatting still returns to Calibri 12.
        b.command(CLEAR_FORMAT);
        e.msg(EM_SETSEL, 0, -1);
        assert_eq!(face(e), ("Calibri".into(), 240));
        // A new notebook, and a page added to it, start on a line in the
        // remembered font; the page title keeps its own style.
        e.msg(EM_SETMODIFY, 0, 0);
        b.command(NEW_NOTEBOOK);
        assert!(b.in_notebook());
        let at_end = |b: &App| {
            let e = b.edit.get();
            e.msg(EM_SETSEL, -1isize as usize, -1);
            face(e)
        };
        assert_eq!(at_end(&b), ("Georgia".into(), 360));
        let typed = b.edit.get();
        typed.msg(EM_REPLACESEL, 1, wide("Note").as_ptr() as _);
        // The typed word itself is in the remembered font.
        let mut range = edit::Range::default();
        typed.msg(WM_USER + 52, 0, mut_ptr(&mut range));
        typed.msg(EM_SETSEL, (range.start - 4) as usize, range.start as isize);
        assert_eq!(face(typed), ("Georgia".into(), 360));
        b.add_page(0, Some(0), false);
        assert_eq!(b.notebook.borrow()[0].pages.len(), 2);
        assert_eq!(at_end(&b), ("Georgia".into(), 360));
        b.set_clean();
        // Turning a setting off is remembered too.
        b.command(DARK);
        assert!(!prefs::get().dark);
        DestroyWindow(b.hwnd);
        prefs::update(|p| *p = prefs::Prefs::default());
        OleUninitialize();
    }
}
