//! The Wordpad++ window: one document per window, with the File and View
//! flyouts, the ribbon, the ruler, find and replace, the page and the status
//! bar, laid out and colored like the Windows version.
use super::{autosave, dialogs, menus, preview, ribbon, style};
use crate::onenote_write::NotSaved;
use crate::pdf::view::{Cmd, Tool, View, PENS, RIBBON};
use crate::{
    crypt::{self, Password},
    edit::{Editor, BOLD, ITALIC, STRIKE, SUBSCRIPT, SUPERSCRIPT, UNDERLINE},
    files::{self, extension, Content, Result},
    odt::Leading,
    preserve, recent,
};
use gtk::{gdk, gio, glib, pango, prelude::*};
use menus::{checked, item, with_heading, Entry, Flyout, Icon};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
};

use crate::shared::{FONTS, SIZES};
const FORMATS: [(&str, &str); 5] = [
    ("odt", "OpenDocument Text (*.odt)"),
    ("docx", "Word Document (*.docx)"),
    ("rtf", "Rich Text Format (*.rtf)"),
    ("txt", "Plain text (*.txt)"),
    ("md", "Markdown (*.md)"),
];
const MIN_WIDTH: i32 = 700;
const MIN_HEIGHT: i32 = 430;

pub enum Action {
    New,
    /// A new notebook, in notebook mode with its tabs.
    NewNotebook,
    Open(PathBuf),
    /// An earlier version of a document, opened as unsaved changes to it.
    OpenVersion(PathBuf, crate::history::Version),
    Close,
}
/// The stroke goes into the drawing on the page, as one placed picture
/// that grows with each stroke; each step can be undone.
fn finish_stroke(e: &Editor, ink: &RefCell<crate::ink::Ink>) {
    let placed = ink.borrow_mut().finish(|d| e.placed_offset(d).is_some());
    if let Some(p) = placed {
        match p.replaces.and_then(|d| e.placed_offset(&d)) {
            Some(at) => e.replace_picture(at, Some(p.picture)),
            None => {
                e.insert_picture(p.picture);
            }
        }
        e.sync_floats();
    }
}

/// Drawing on a notebook page: the page's view, the layer over it that
/// takes the strokes, and the strokes.
fn close_colors(colors: &RefCell<Option<gtk::Popover>>) {
    let open = colors.borrow_mut().take();
    if let Some(p) = open {
        p.popdown();
    }
}
struct Drawing {
    view: super::widgets::View,
    area: gtk::DrawingArea,
    /// The pen colors, while they are open.
    colors: Rc<RefCell<Option<gtk::Popover>>>,
    keys: gtk::EventControllerKey,
    press: gtk::GestureClick,
    ink: Rc<RefCell<crate::ink::Ink>>,
}
enum Task {
    /// Reading a document, with its password once it has been asked for.
    Read(Option<Password>),
    /// Reading a version of the document at `doc`.
    ReadVersion { doc: PathBuf, version: crate::history::Version, password: Option<Password> },
    Write(Option<Action>),
    Pdf,
}
use crate::book::{self, Renamed, Renaming};
type NoteSection = book::NoteSection<Editor, ()>;
impl book::PageEditor for Editor {
    fn changed(&self) -> bool {
        self.dirty()
    }
    fn set_unchanged(&self) {
        self.set_dirty(false);
    }
}
/// Width of the page tabs on the left.
const SIDEBAR: i32 = 210;
/// The tags the list menu puts on paragraphs of a notebook; Ctrl+1 to 3, as
/// in OneNote.
const TAGS: [(char, &str); 3] =
    [(crate::note_tags::TO_DO, "\u{2610}   To Do tag"), ('\u{2605}', "\u{2605}   Important tag"), ('\u{2753}', "\u{2753}   Question tag")];
enum Outcome {
    Open(Content, Option<Vec<u8>>, String),
    Notebook(Vec<crate::onenote::Section>),
    Vault(crate::obsidian::Opened),
    /// `kept`: the version history has what the file held before.
    Saved { preserved: bool, saved: crate::files::Saved },
    ConfirmRebuild(Content),
    /// Another program has written the file since it was opened: nothing was
    /// saved yet.
    Changed(Content, Option<Arc<preserve::Source>>),
}

#[derive(Clone, Copy, PartialEq)]
enum Units {
    Inches,
    Centimeters,
    Points,
    Picas,
}

pub struct App {
    pub window: gtk::ApplicationWindow,
    title: gtk::Label,
    file_button: gtk::Button,
    view_button: gtk::Button,
    fold_button: gtk::Button,
    holder: gtk::ScrolledWindow,
    /// Holds that, or an open PDF.
    stage: gtk::Overlay,
    pdf: RefCell<Option<Rc<super::pdf_view::Pane>>>,
    header_summary: gtk::Label,
    editor: RefCell<Editor>,
    path: RefCell<Option<PathBuf>>,
    /// Format of the open file, detected from its content.
    kind: RefCell<String>,
    source: RefCell<Option<Arc<preserve::Source>>>,
    busy: Cell<Option<&'static str>>,
    closing: Cell<bool>,
    recent: RefCell<recent::Recent>,
    autosave: autosave::AutoSave,
    /// Notices changes that others make to the open document.
    watch: crate::watch::Watch<super::open::Opened>,
    /// Sync is being watched for news.
    sync_watch: Cell<bool>,
    /// The open document's password. File → Encryption is on while it has one.
    password: RefCell<Option<Password>>,
    timer: RefCell<Option<glib::SourceId>>,
    ribbon: ribbon::Ribbon,
    ruler: gtk::DrawingArea,
    status_bar: gtk::Box,
    line_label: gtk::Label,
    stats: gtk::Label,
    status: gtk::Label,
    zoom_label: gtk::Label,
    preview_button: gtk::Button,
    hover: RefCell<&'static str>,
    note: RefCell<String>,
    /// The date of the version open in place of the document, for the title.
    version: RefCell<Option<String>>,
    /// Drawing on a notebook page with the Draw button.
    drawing: RefCell<Option<Drawing>>,
    /// The pen color for drawing on notebook pages, 0xRRGGBB.
    pen: Cell<u32>,
    /// Auto save is saving the document before New, Open or Close: no
    /// questions, and anything that would need one keeps the recovery copy.
    quiet: Cell<bool>,
    note_timer: RefCell<Option<glib::SourceId>>,
    find_bar: gtk::Revealer,
    search: gtk::Entry,
    replace: gtk::Entry,
    /// What a PDF, where nothing can be replaced, has no use for.
    replace_tools: [gtk::Widget; 4],
    printing: RefCell<(Option<gtk::PrintSettings>, Option<gtk::PageSetup>)>,
    me: RefCell<Weak<App>>,
    toast: gtk::Revealer,
    toast_label: gtk::Label,
    ink: Cell<Option<u32>>,
    marker: Cell<Option<u32>>,
    show_status: Cell<bool>,
    show_ribbon: Cell<bool>,
    show_ruler: Cell<bool>,
    /// Sections of an open OneNote notebook, shown as tabs in place of the
    /// ruler. Pages of the current section are tabs on the left.
    notebook: RefCell<Vec<NoteSection>>,
    section: Cell<usize>,
    show_tabs: Cell<bool>,
    tabs: gtk::Box,
    tab_row: gtk::Box,
    /// The empty space above the page tabs, holding the Table of Contents
    /// tab, which shows when the pointer is over it.
    toc_slot: gtk::Box,
    toc_button: gtk::Button,
    sidebar: gtk::ScrolledWindow,
    page_list: gtk::Box,
    /// The page tabs on the left, in notebook mode (View, Sidebar).
    show_pages: Cell<bool>,
    /// The sidebar shows the Table of Contents in place of the page tabs,
    /// until the document is clicked; and which of its folders are open.
    toc_open: Cell<bool>,
    toc_folders: RefCell<std::collections::HashSet<String>>,
    /// Sections or pages were renamed since the notebook was saved.
    renamed: Cell<bool>,
    /// The password was set or taken off since the notebook was saved.
    rekeyed: Cell<bool>,
    /// The folder of an open Obsidian vault.
    vault: RefCell<Option<PathBuf>>,
    /// Some of the vault isn't shown, which its copies then lack.
    partial: Cell<bool>,
    /// What this text file doesn't have since it was last saved, as the user
    /// agreed. What is new since then is asked about.
    text_only: RefCell<Vec<u64>>,
    /// How far the window was widened to make room for the page tabs.
    widened: Cell<i32>,
    show_scroll: Cell<bool>,
    dark: Cell<bool>,
    wrap: Cell<u8>,
    units: Cell<Units>,
}

fn weak_action<F: Fn(&Rc<App>, Option<&glib::Variant>) + 'static>(
    app: &Rc<App>,
    f: F,
) -> impl Fn(&gio::SimpleAction, Option<&glib::Variant>) {
    let w = Rc::downgrade(app);
    move |_, v| {
        if let Some(app) = w.upgrade() {
            f(&app, v)
        }
    }
}
fn hbox(spacing: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, spacing)
}
fn divider() -> gtk::Box {
    let d = gtk::Box::new(gtk::Orientation::Vertical, 0);
    d.add_css_class("divider");
    d
}

impl App {
    pub fn new(application: &gtk::Application) -> Rc<Self> {
        let prefs = crate::prefs::get();
        let window = gtk::ApplicationWindow::new(application);
        window.add_css_class("wordpad");
        window.set_title(Some("Wordpad++"));
        window.set_icon_name(Some(super::APP_ID));
        window.set_size_request(MIN_WIDTH, MIN_HEIGHT);
        let (w, h) = read_size().unwrap_or_else(|| {
            // First launch: US Letter width, fitted to the screen height.
            let height = gdk::Display::default()
                .and_then(|d| d.monitors().item(0))
                .and_then(|m| m.downcast::<gdk::Monitor>().ok())
                .map(|m| m.geometry().height() - 80)
                .unwrap_or(1056);
            (816, height.clamp(MIN_HEIGHT, 1056))
        });
        window.set_default_size(w, h);

        // Title bar: File and View on the left, the title, the ribbon toggle
        // and the window buttons.
        let header = gtk::HeaderBar::new();
        header.add_css_class("wordpad-titlebar");
        header.set_decoration_layout(Some(":minimize,maximize,close"));
        let title = gtk::Label::new(Some("Untitled  —  Wordpad++"));
        title.add_css_class("title");
        title.set_ellipsize(pango::EllipsizeMode::Middle);
        header.set_title_widget(Some(&title));
        let file_button = gtk::Button::with_mnemonic("_File");
        let view_button = gtk::Button::with_mnemonic("_View");
        for b in [&file_button, &view_button] {
            b.add_css_class("wordpad-menu-title");
            b.set_focus_on_click(false);
            header.pack_start(b);
        }
        let fold_button = super::icons::button("pan-up-symbolic", 16);
        fold_button.set_focus_on_click(false);
        fold_button.set_action_name(Some("win.ribbon"));
        header.pack_end(&fold_button);
        window.set_titlebar(Some(&header));

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let hover_cell: Rc<RefCell<Weak<App>>> = Rc::default();
        let command: ribbon::Command = {
            let me = hover_cell.clone();
            Rc::new(move |id, w| {
                if let Some(app) = me.borrow().upgrade() {
                    app.command(id, w);
                }
            })
        };
        let hover: ribbon::Hover = {
            let me = hover_cell.clone();
            Rc::new(move |text| {
                if let Some(app) = me.borrow().upgrade() {
                    app.hover.replace(text);
                    app.update_status();
                }
            })
        };
        let ribbon = ribbon::build(command, hover.clone());
        root.append(&ribbon.root);

        // Find and replace on one row, as on Windows.
        let find_bar = gtk::Revealer::new();
        let find_row = hbox(6);
        find_row.add_css_class("wordpad-findbar");
        let search = gtk::Entry::new();
        search.set_placeholder_text(Some("Find text"));
        search.set_size_request(182, -1);
        let replace = gtk::Entry::new();
        replace.set_placeholder_text(Some("Replace with"));
        replace.set_size_request(182, -1);
        let next = gtk::Button::with_label("Find next");
        next.set_action_name(Some("win.find-next"));
        let one = gtk::Button::with_label("Replace");
        one.set_action_name(Some("win.replace-one"));
        let all = gtk::Button::with_label("Replace all");
        all.set_action_name(Some("win.replace-all"));
        let close_find = super::icons::button("window-close-symbolic", 16);
        close_find.add_css_class("close");
        close_find.set_action_name(Some("win.find-close"));
        find_row.append(&search);
        find_row.append(&next);
        let gap = hbox(0);
        gap.set_size_request(68, -1);
        find_row.append(&gap);
        find_row.append(&replace);
        find_row.append(&one);
        find_row.append(&all);
        let spring = hbox(0);
        spring.set_hexpand(true);
        find_row.append(&spring);
        find_row.append(&close_find);
        let replace_tools = [replace.clone().upcast(), one.clone().upcast(), all.clone().upcast(), gap.clone().upcast()];
        find_bar.set_child(Some(&find_row));
        root.append(&find_bar);

        let ruler = gtk::DrawingArea::new();
        ruler.add_css_class("wordpad-ruler");
        ruler.set_content_height(28);
        ruler.set_visible(false);
        root.append(&ruler);
        // OneNote section tabs take the ruler's place.
        let tab_row = hbox(0);
        tab_row.add_css_class("wordpad-tabs");
        let tab_scroll = gtk::ScrolledWindow::new();
        tab_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        tab_scroll.set_child(Some(&tab_row));
        tab_scroll.set_hexpand(true);
        // Above the page tabs, a tab for the Table of Contents, which shows
        // only when the pointer is over it.
        let toc_button = gtk::Button::with_label("Table of Contents");
        // The tab spans the sidebar's width.
        toc_button.set_hexpand(true);
        toc_button.add_css_class("wordpad-tab");
        toc_button.add_css_class("wordpad-toc-tab");
        toc_button.set_focus_on_click(false);
        let toc_slot = hbox(0);
        toc_slot.add_css_class("wordpad-toc-slot");
        toc_slot.set_size_request(SIDEBAR, -1);
        // It stays the sidebar's width while its tab fills it.
        toc_slot.set_hexpand(false);
        toc_slot.append(&toc_button);
        toc_slot.set_visible(false);
        let tabs = hbox(0);
        tabs.add_css_class("wordpad-tab-strip");
        tabs.append(&toc_slot);
        tabs.append(&tab_scroll);
        tabs.set_visible(false);
        root.append(&tabs);

        // The page.
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.add_css_class("wordpad-page-area");
        page.set_vexpand(true);
        let header_summary = gtk::Label::new(None);
        header_summary.add_css_class("wordpad-header-summary");
        header_summary.set_visible(false);
        header_summary.set_ellipsize(pango::EllipsizeMode::End);
        page.append(&header_summary);
        let holder = gtk::ScrolledWindow::new();
        holder.add_css_class("wordpad-scroll");
        holder.set_vexpand(true);
        holder.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::External);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&holder));
        overlay.set_vexpand(true);
        let toast = gtk::Revealer::new();
        toast.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        toast.set_halign(gtk::Align::Center);
        toast.set_valign(gtk::Align::End);
        toast.set_margin_bottom(18);
        toast.set_can_target(false);
        let toast_label = gtk::Label::new(None);
        toast_label.add_css_class("wordpad-toast");
        toast.set_child(Some(&toast_label));
        overlay.add_overlay(&toast);
        page.append(&overlay);
        page.set_hexpand(true);
        // OneNote page tabs, on the left of the page.
        let page_list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        page_list.add_css_class("wordpad-page-tabs");
        let sidebar = gtk::ScrolledWindow::new();
        sidebar.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        sidebar.add_css_class("wordpad-page-strip");
        sidebar.set_size_request(SIDEBAR, -1);
        // Keep the sidebar its own width, whatever its rows hold.
        sidebar.set_hexpand(false);
        sidebar.set_child(Some(&page_list));
        sidebar.set_visible(false);
        let body = hbox(0);
        body.set_vexpand(true);
        body.append(&sidebar);
        body.append(&page);
        root.append(&body);

        // Status bar: line, counts, help or file type, page preview, zoom.
        let status_bar = hbox(0);
        status_bar.add_css_class("wordpad-status");
        let line_label = gtk::Label::new(Some("Ln 1"));
        line_label.set_xalign(0.);
        line_label.set_size_request(80, -1);
        let stats = gtk::Label::new(None);
        stats.set_xalign(0.);
        stats.set_margin_start(18);
        let status = gtk::Label::new(None);
        status.set_xalign(1.);
        status.set_hexpand(true);
        status.set_ellipsize(pango::EllipsizeMode::Start);
        status.set_margin_end(12);
        let preview_button = gtk::Button::new();
        let pv = hbox(5);
        let pi = super::icons::new("document-print-preview-symbolic", 16);
        pv.append(&pi);
        pv.append(&gtk::Label::new(Some("Page preview")));
        preview_button.set_child(Some(&pv));
        preview_button.set_action_name(Some("win.preview"));
        preview_button.set_margin_end(6);
        let zoom_out = gtk::Button::with_label("−");
        zoom_out.set_action_name(Some("win.zoom-out"));
        let zoom_label = gtk::Label::new(Some("100%"));
        zoom_label.add_css_class("zoom");
        let zoom_reset = gtk::Button::new();
        zoom_reset.set_child(Some(&zoom_label));
        zoom_reset.set_size_request(48, -1);
        zoom_reset.set_action_name(Some("win.zoom-reset"));
        let zoom_in = gtk::Button::with_label("+");
        zoom_in.set_action_name(Some("win.zoom-in"));
        zoom_in.set_margin_end(12);
        status_bar.append(&line_label);
        status_bar.append(&divider());
        status_bar.append(&stats);
        status_bar.append(&status);
        status_bar.append(&preview_button);
        status_bar.append(&divider());
        status_bar.append(&zoom_out);
        status_bar.append(&zoom_reset);
        status_bar.append(&zoom_in);
        status_bar.set_visible(false);
        root.append(&status_bar);
        window.set_child(Some(&root));

        let editor = Editor::new(Content::Plain(String::new())).expect("empty document");
        let app = Rc::new(App {
            window,
            title,
            file_button,
            view_button,
            fold_button,
            holder,
            stage: overlay,
            pdf: RefCell::default(),
            header_summary,
            editor: RefCell::new(editor.clone()),
            path: RefCell::default(),
            kind: RefCell::new("txt".into()),
            source: RefCell::default(),
            busy: Cell::new(None),
            closing: Cell::new(false),
            recent: RefCell::new(recent::Recent::load()),
            autosave: autosave::AutoSave::new(),
            watch: Default::default(),
            sync_watch: Cell::new(false),
            password: RefCell::default(),
            timer: RefCell::default(),
            ribbon,
            ruler,
            status_bar,
            line_label,
            stats,
            status,
            zoom_label,
            preview_button,
            hover: RefCell::new(""),
            note: RefCell::default(),
            version: RefCell::default(),
            drawing: RefCell::default(),
            pen: Cell::new(crate::ink::COLOR),
            quiet: Cell::new(false),
            note_timer: RefCell::default(),
            find_bar,
            search,
            replace,
            replace_tools,
            printing: RefCell::default(),
            me: RefCell::default(),
            toast,
            toast_label,
            ink: Cell::new(Some(0)),
            marker: Cell::new(Some(0)),
            show_status: Cell::new(prefs.status),
            show_ribbon: Cell::new(true),
            show_ruler: Cell::new(prefs.ruler),
            notebook: RefCell::default(),
            section: Cell::new(0),
            show_tabs: Cell::new(true),
            tabs,
            tab_row,
            toc_slot,
            toc_button,
            sidebar,
            page_list,
            show_pages: Cell::new(true),
            toc_open: Cell::new(false),
            toc_folders: RefCell::default(),
            renamed: Cell::new(false),
            rekeyed: Cell::new(false),
            vault: RefCell::default(),
            partial: Cell::default(),
            text_only: RefCell::default(),
            widened: Cell::new(0),
            show_scroll: Cell::new(prefs.scrollbar),
            dark: Cell::new(prefs.dark),
            wrap: Cell::new(1),
            units: Cell::new(Units::Inches),
        });
        app.me.replace(Rc::downgrade(&app));
        hover_cell.replace(Rc::downgrade(&app));
        // Bring back the ruler, status bar, scroll bar and theme from last time.
        app.apply_dark();
        app.apply_status();
        app.apply_scroll();
        app.actions();
        app.connect_window(hover);
        app.attach(editor);
        app.update();
        app
    }

    // ----- ribbon -----------------------------------------------------------

    fn command(self: &Rc<Self>, id: &'static str, w: &gtk::Widget) {
        let act = |name: &str| {
            let _ = WidgetExt::activate_action(&self.window, name, None);
        };
        if let Some(p) = self.pdf() {
            return self.pdf_tool(&p, id, w);
        }
        match id {
            "paste" => act("win.paste"),
            "cut" => act("win.cut"),
            "copy" => act("win.copy"),
            "bold" | "italic" | "underline" | "strike" | "sub" | "super" => {
                act(&format!("win.{id}"))
            }
            "outdent" => act("win.outdent"),
            "indent" => act("win.indent"),
            "undo" => act("win.undo"),
            "redo" => act("win.redo"),
            "clear" => act("win.clear-format"),
            "picture" => act("win.insert-image"),
            // In a notebook the Draw button draws at once and offers the pen
            // colors.
            "draw" if self.in_notebook() && !self.inking() => {
                self.toggle_ink();
                self.palette(menus::Colors::Pen, w);
            }
            "draw" => act("win.draw"),
            "link" => act("win.insert-link"),
            "find" => {
                if self.find_bar.reveals_child() {
                    act("win.find-close")
                } else {
                    act("win.find")
                }
            }
            "replace" => act("win.replace"),
            "all" => act("win.select-all"),
            "color" => self.palette(menus::Colors::Text, w),
            "mark" => self.palette(menus::Colors::Highlight, w),
            "table" => self.table_menu(w),
            _ => {
                let rows = self.menu_rows(id);
                if !rows.is_empty() {
                    menus::popup(w, rows, None, id == "object");
                }
            }
        }
    }
    /// Rows of the ribbon's popup lists, with the current choice checked.
    fn menu_rows(self: &Rc<Self>, id: &str) -> Vec<Entry> {
        let me = self.weak();
        let run = |f: Box<dyn Fn(&Rc<App>)>| {
            let me = me.clone();
            move || {
                if let Some(a) = me.upgrade() {
                    f(&a);
                    a.focus();
                    a.update_ribbon();
                }
            }
        };
        let e = self.active();
        let (font, same) = e.format();
        let (layout, same_layout) = e.layout();
        let mut rows = vec![];
        match id {
            "paste-menu" => {
                rows.push(item(
                    "Paste",
                    Icon::Named("edit-paste-symbolic"),
                    run(Box::new(|a| a.active().paste(false))),
                ));
                rows.push(item(
                    "Text only",
                    Icon::Named("edit-paste-symbolic"),
                    run(Box::new(|a| a.active().paste(true))),
                ));
            }
            "font" | "size" if self.pdf().is_some() => {
                let Some(p) = self.pdf() else { return rows };
                let v = p.view.borrow();
                let all: Vec<(String, Cmd)> = if id == "font" { FONTS.iter().map(|f| (f.to_string(), Cmd::Font(f))).collect() } else { SIZES.iter().map(|s| (s.to_string(), Cmd::Size(*s as u8))).collect() };
                for (name, cmd) in all {
                    rows.push(checked(item(&name, Icon::None, run(Box::new(move |a| a.pdf_run(cmd)))), v.is_on(cmd)));
                }
            }
            "font" => {
                for name in FONTS {
                    rows.push(checked(
                        item(
                            name,
                            Icon::None,
                            run(Box::new(move |a| {
                                a.active().set_face(name);
                                crate::prefs::remember_font(Some(name), None);
                            })),
                        ),
                        same && font.face == name,
                    ));
                }
                rows.push(Entry::Line);
                rows.push(item(
                    "All fonts…",
                    Icon::Named("font-select-symbolic"),
                    run(Box::new(|a| a.font_dialog())),
                ));
            }
            "size" => {
                for s in SIZES {
                    rows.push(checked(
                        item(
                            &s.to_string(),
                            Icon::None,
                            run(Box::new(move |a| {
                                a.active().set_size(s as f64);
                                crate::prefs::remember_font(None, Some(s * 20));
                            })),
                        ),
                        same && font.size == s * 20,
                    ));
                }
                rows.push(Entry::Line);
                rows.push(item(
                    "Custom…",
                    Icon::Named("font-select-symbolic"),
                    run(Box::new(|a| a.font_dialog())),
                ));
            }
            "heading" => {
                for level in 0..=6usize {
                    let label = if level == 0 {
                        "Normal text".to_string()
                    } else {
                        format!("Heading {level}")
                    };
                    rows.push(with_heading(
                        item(
                            &label,
                            Icon::None,
                            run(Box::new(move |a| a.active().heading(level))),
                        ),
                        level as u8,
                    ));
                }
            }
            "list" => {
                for (n, name) in [
                    "No list",
                    "•   Bullets",
                    "1.   Numbers",
                    "a.   Lowercase",
                    "A.   Uppercase",
                    "i.   Lower Roman",
                    "I.   Upper Roman",
                ]
                .into_iter()
                .enumerate()
                {
                    rows.push(checked(
                        item(
                            name,
                            Icon::None,
                            run(Box::new(move |a| a.active().list(n as u16))),
                        ),
                        same_layout && layout.list == n as u16,
                    ));
                }
                if self.in_notebook() {
                    rows.push(Entry::Line);
                    for (symbol, name) in TAGS {
                        rows.push(item(name, Icon::None, run(Box::new(move |a| a.active().press_tag(symbol)))));
                    }
                }
            }
            "align" => {
                for (v, name, icon) in [
                    (1, "Align left", "format-justify-left-symbolic"),
                    (3, "Center", "format-justify-center-symbolic"),
                    (2, "Align right", "format-justify-right-symbolic"),
                    (4, "Justify", "format-justify-fill-symbolic"),
                ] {
                    let current = if layout.align == 0 { 1 } else { layout.align };
                    rows.push(checked(
                        item(
                            name,
                            Icon::Named(icon),
                            run(Box::new(move |a| a.active().align(v))),
                        ),
                        same_layout && current == v,
                    ));
                }
            }
            "spacing" => {
                for (v, name, lead) in [
                    (1.0, "1.0", Leading::Single),
                    (1.15, "1.15", Leading::Multiple(276)),
                    (1.5, "1.5", Leading::Multiple(360)),
                    (2.0, "2.0", Leading::Multiple(480)),
                ] {
                    rows.push(checked(
                        item(
                            name,
                            Icon::None,
                            run(Box::new(move |a| a.active().spacing(v))),
                        ),
                        same_layout && layout.leading == lead,
                    ));
                }
                rows.push(Entry::Line);
                rows.push(checked(
                    item(
                        "10 pt after paragraph",
                        Icon::Named("format-line-spacing-symbolic"),
                        run(Box::new(|a| a.active().toggle_space_after())),
                    ),
                    layout.after == 200,
                ));
                rows.push(item(
                    "Paragraph and tabs…",
                    Icon::Named("format-justify-left-symbolic"),
                    run(Box::new(|a| a.paragraph_dialog())),
                ));
            }
            "date" => {
                for d in crate::tools::dates()
                    .into_iter()
                    .filter(|d| !d.trim().is_empty())
                {
                    rows.push(item(
                        &d.clone(),
                        Icon::Named("x-office-calendar-symbolic"),
                        run(Box::new(move |a| a.active().insert_text(&d))),
                    ));
                }
            }
            "object" => {
                rows.push(item(
                    "Browse for file…",
                    Icon::Named("document-open-symbolic"),
                    run(Box::new(|a| a.browse_object())),
                ));
                // Moved here in 0.7, when right-click became the emoji picker.
                rows.push(item(
                    "Horizontal line",
                    Icon::Glyph("―"),
                    run(Box::new(|a| {
                        let _ = WidgetExt::activate_action(&a.window, "win.insert-rule", None);
                    })),
                ));
                rows.push(Entry::Line);
                let objects = self.editor.borrow().objects();
                let stored = self.package_objects();
                if objects.is_empty() && stored.is_empty() {
                    rows.push(Entry::Note("No embedded objects".into()));
                }
                for (owner, at, label) in objects {
                    let text = label.clone();
                    rows.push(item(
                        &text,
                        Icon::Named("package-x-generic-symbolic"),
                        move || {
                            owner.view.grab_focus();
                            owner.select(at, at + label.chars().count() as i32);
                        },
                    ));
                }
                for (name, details) in stored {
                    let me = me.clone();
                    rows.push(item(
                        &name.clone(),
                        Icon::Named("package-x-generic-symbolic"),
                        move || {
                            if let Some(a) = me.upgrade() {
                                dialogs::message(a.window.upcast_ref(), &name, Some(&details));
                            }
                        },
                    ));
                }
                if !e.pictures_here().is_empty() {
                    rows.push(Entry::Line);
                    for (cmd, name, icon) in [
                        (
                            "side",
                            "Switch picture side",
                            "object-flip-horizontal-symbolic",
                        ),
                        ("smaller", "Smaller picture", "zoom-out-symbolic"),
                        ("larger", "Larger picture", "zoom-in-symbolic"),
                        ("remove", "Remove picture", "edit-delete-symbolic"),
                    ] {
                        rows.push(item(
                            name,
                            Icon::Named(icon),
                            run(Box::new(move |a| a.picture_action(cmd))),
                        ));
                    }
                }
            }
            _ => {}
        }
        rows
    }
    fn palette(self: &Rc<Self>, kind: menus::Colors, anchor: &gtk::Widget) {
        let highlight = kind == menus::Colors::Highlight;
        let me = self.weak();
        let pick: Rc<dyn Fn(Option<u32>)> = Rc::new(move |c| {
            let Some(a) = me.upgrade() else { return };
            if a.pdf().is_some() {
                let c = c.unwrap_or(0);
                return a.pdf_run(match kind {
                    menus::Colors::Pen => Cmd::Ink(c),
                    menus::Colors::Highlight => Cmd::Marker(c),
                    menus::Colors::Text => Cmd::Color(c),
                });
            }
            if kind == menus::Colors::Pen {
                return a.draw_with(c.unwrap_or(crate::ink::COLOR));
            }
            if highlight {
                a.marker.set(c);
                a.active().set_highlight(c);
                ribbon::Ribbon::set_swatch(&a.ribbon.marker.borrow(), c);
            } else {
                a.ink.set(c);
                a.active().set_color(c);
                ribbon::Ribbon::set_swatch(&a.ribbon.ink, c.or(Some(0)));
            }
            a.active().view.grab_focus();
        });
        let pdf = self.pdf();
        let colors = pdf.as_ref().map(|p| p.view.borrow().colors());
        let current = match kind {
            menus::Colors::Text if pdf.is_some() => colors.map(|c| c.0),
            menus::Colors::Highlight if pdf.is_some() => colors.map(|c| c.1),
            menus::Colors::Pen if pdf.is_some() => colors.map(|c| c.2),
            menus::Colors::Pen => Some(self.pen.get()),
            menus::Colors::Highlight => self.marker.get(),
            menus::Colors::Text => self.ink.get(),
        };
        let me = self.weak();
        let custom_pick = pick.clone();
        let custom: menus::Run = Rc::new(move || {
            let Some(a) = me.upgrade() else { return };
            let d = gtk::ColorChooserDialog::new(Some("Choose a color"), Some(&a.window));
            dialogs::themed(d.upcast_ref());
            d.set_modal(true);
            d.set_use_alpha(false);
            let pick = custom_pick.clone();
            d.connect_response(move |d, r| {
                if r == gtk::ResponseType::Ok {
                    let c = d.rgba();
                    let v = ((c.red() * 255.).round() as u32) << 16
                        | ((c.green() * 255.).round() as u32) << 8
                        | (c.blue() * 255.).round() as u32;
                    pick(Some(v));
                }
                d.close();
            });
            d.present();
        });
        let widths = pdf.as_ref().map(|p| {
            let v = p.view.borrow();
            let pens = PENS.iter().filter(|_| kind == menus::Colors::Pen);
            pens.map(|(width, name)| {
                let (cmd, me) = (Cmd::Pen(*width), self.weak());
                menus::row(name, Icon::None, &format!("{width} pt"), v.is_on(cmd), Rc::new(move || {
                    if let Some(a) = me.upgrade() {
                        a.pdf_run(cmd);
                    }
                }))
            }).collect()
        });
        let shown = menus::palette(anchor, kind, current, pick, custom, widths);
        if let Some(p) = pdf {
            return p.keep_flyout(shown);
        }
        if kind == menus::Colors::Pen {
            if let Some(d) = self.drawing.borrow().as_ref() {
                d.colors.replace(Some(shown));
                d.area.grab_focus();
            }
        }
    }
    /// The table button: a size picker, or table commands inside a table.
    fn table_menu(self: &Rc<Self>, anchor: &gtk::Widget) {
        if !self.editor.borrow().inside_table() {
            return self.table_picker(anchor, false);
        }
        let me = self.weak();
        let cmd = |name: &'static str| {
            let me = me.clone();
            move || {
                if let Some(a) = me.upgrade() {
                    if let Err(e) = a.editor.borrow().table_action(name) {
                        a.flash(&e);
                    }
                    a.update_ribbon();
                }
            }
        };
        let anchor2 = anchor.clone();
        let me2 = self.weak();
        let mut rows = vec![item(
            "Nested table…",
            Icon::Named("list-add-symbolic"),
            move || {
                if let Some(a) = me2.upgrade() {
                    a.table_picker(&anchor2, true);
                }
            },
        )];
        rows.push(Entry::Line);
        for (c, name, icon) in [
            ("row-above", "Insert row above", "list-add-symbolic"),
            ("row-below", "Insert row below", "list-add-symbolic"),
            ("col-left", "Insert column left", "list-add-symbolic"),
            ("col-right", "Insert column right", "list-add-symbolic"),
        ] {
            rows.push(item(name, Icon::Named(icon), cmd(c)));
        }
        rows.push(Entry::Line);
        rows.push(item(
            "Select cell",
            Icon::Named("edit-select-all-symbolic"),
            cmd("select-cell"),
        ));
        rows.push(item(
            "Select table",
            Icon::Named("edit-select-all-symbolic"),
            cmd("select-table"),
        ));
        rows.push(item(
            "Fit columns to window",
            Icon::Named("zoom-fit-best-symbolic"),
            cmd("fit"),
        ));
        rows.push(Entry::Line);
        for (c, name) in [
            ("delete-row", "Delete row"),
            ("delete-col", "Delete column"),
            ("delete-table", "Delete table"),
        ] {
            rows.push(item(name, Icon::Named("edit-delete-symbolic"), cmd(c)));
        }
        menus::popup(anchor, rows, None, false);
    }
    fn table_picker(self: &Rc<Self>, anchor: &gtk::Widget, nested: bool) {
        let me = self.weak();
        let picker = dialogs::table_picker(move |c, r| {
            if let Some(a) = me.upgrade() {
                a.active().insert_table(c, r);
                a.active().view.grab_focus();
            }
        });
        if nested {
            if let Some(l) = picker
                .first_child()
                .and_then(|c| c.downcast::<gtk::Label>().ok())
            {
                l.set_text("Nested table");
            }
        }
        let p = menus::shell(anchor, &picker);
        p.set_halign(gtk::Align::Start);
        p.popup();
    }

    // ----- File and View ----------------------------------------------------

    fn file_flyout(self: &Rc<Self>) {
        let f = Rc::new(Flyout::new(242));
        let me = self.weak();
        let run = |f: Box<dyn Fn(&Rc<App>)>| -> menus::Run {
            let me = me.clone();
            Rc::new(move || {
                if let Some(a) = me.upgrade() {
                    f(&a);
                }
            })
        };
        let pane: Rc<dyn Fn(&str)> = {
            let f = f.clone();
            let me = self.weak();
            Rc::new(move |which: &str| {
                if let Some(a) = me.upgrade() {
                    a.file_pane(&f.right, which);
                }
            })
        };
        let left = &f.left;
        left.set_margin_top(4);
        // New makes a document; its pane also offers a notebook.
        let p = pane.clone();
        Flyout::row(
            left,
            menus::row(
                "New",
                Icon::Named("document-new-symbolic"),
                "",
                false,
                run(Box::new(|a| a.request(Action::New))),
            ),
            35,
            Some(Rc::new(move || p("new"))),
        );
        Flyout::row(
            left,
            menus::row(
                "Open",
                Icon::Named("document-open-symbolic"),
                "",
                false,
                run(Box::new(|a| a.open_dialog())),
            ),
            35,
            None,
        );
        Flyout::row(
            left,
            menus::row(
                "Save",
                Icon::Named("document-save-symbolic"),
                "",
                false,
                run(Box::new(|a| a.save_as(false, false, None, None))),
            ),
            35,
            None,
        );
        let p = pane.clone();
        Flyout::row(
            left,
            menus::row(
                "Save as",
                Icon::Named("document-save-as-symbolic"),
                "",
                false,
                run(Box::new(|a| a.save_as(true, false, None, None))),
            ),
            35,
            Some(Rc::new(move || p("save"))),
        );
        Flyout::line(left);
        let p = pane.clone();
        Flyout::row(
            left,
            menus::row(
                "Print",
                Icon::Named("document-print-symbolic"),
                "",
                false,
                run(Box::new(|a| a.print())),
            ),
            35,
            Some(Rc::new(move || p("print"))),
        );
        Flyout::line(left);
        Flyout::row(
            left,
            menus::row(
                "Auto save",
                Icon::Named("document-revert-symbolic"),
                "",
                self.autosave.enabled.get(),
                run(Box::new(|a| a.toggle_autosave())),
            ),
            35,
            None,
        );
        let lock = menus::row(
            "Encryption",
            Icon::Named("changes-prevent-symbolic"),
            "",
            self.pdf().map_or(self.password.borrow().is_some(), |p| p.view.borrow().locked()),
            run(Box::new(|a| a.toggle_encryption())),
        );
        Flyout::row(left, lock, 35, None);
        // Sync can take a moment to answer, so its row can change once more.
        let sync = gtk::Box::new(gtk::Orientation::Vertical, 0);
        left.append(&sync);
        crate::sync::refresh();
        let shown = crate::sync::status();
        self.sync_row(&sync, &pane, shown.clone());
        if shown.is_none() || matches!(shown, Some(crate::sync::Status::Unavailable("not running", _) | crate::sync::Status::Stopped)) {
            let (me, pane, weak) = (self.weak(), pane.clone(), sync.downgrade());
            glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
                let (Some(app), Some(row)) = (me.upgrade(), weak.upgrade()) else { return glib::ControlFlow::Break };
                if !row.is_mapped() && row.parent().is_none() {
                    return glib::ControlFlow::Break;
                }
                let now = crate::sync::status();
                if now == shown {
                    return glib::ControlFlow::Continue;
                }
                app.sync_row(&row, &pane, now);
                glib::ControlFlow::Break
            });
        }
        Flyout::row(
            left,
            menus::row(
                "About Wordpad++",
                Icon::Named("help-about-symbolic"),
                "",
                false,
                run(Box::new(|a| a.about())),
            ),
            35,
            None,
        );
        Flyout::row(
            left,
            menus::row(
                "Exit",
                Icon::Named("window-close-symbolic"),
                "",
                false,
                run(Box::new(|a| a.request(Action::Close))),
            ),
            35,
            None,
        );
        self.file_pane(&f.right, "recent");
        let popover = menus::shell(&self.file_button, &f.root);
        popover.add_css_class("notebook-menu");
        popover.set_halign(gtk::Align::Start);
        // Number keys choose a recent document.
        let keys = gtk::EventControllerKey::new();
        let me = self.weak();
        let pw = popover.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            let Some(a) = me.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let n = match key.to_unicode() {
                Some(c @ '1'..='7') => c as usize - '1' as usize,
                _ => return glib::Propagation::Proceed,
            };
            if crate::prefs::get().versions {
                if let Some(h) = a.page_history() {
                    let Some(v) = h.versions.get(n) else { return glib::Propagation::Proceed };
                    pw.popdown();
                    a.show_page_version(&h, v);
                    return glib::Propagation::Stop;
                }
                let doc = a.path.borrow().clone();
                if let (Some(doc), Some(v)) = (doc, a.versions().get(n).cloned()) {
                    pw.popdown();
                    a.request(Action::OpenVersion(doc, v));
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }
            let path = a.recent.borrow().paths.get(n).cloned();
            if let Some(p) = path {
                pw.popdown();
                a.request(Action::Open(p));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        popover.add_controller(keys);
        popover.popup();
        if let Some(first) = f.left.first_child().and_then(|r| r.first_child()) {
            first.grab_focus();
        }
    }
    /// Sync in the File menu: grayed without Syncthing, and with a pane of
    /// its own when it is on.
    fn sync_row(self: &Rc<Self>, target: &gtk::Box, pane: &Rc<dyn Fn(&str)>, status: Option<crate::sync::Status>) {
        use crate::sync::Status;
        Flyout::clear(target);
        let me = self.weak();
        let run: menus::Run = Rc::new(move || {
            if let Some(a) = me.upgrade() {
                a.toggle_sync();
            }
        });
        let on = status == Some(Status::On);
        let (detail, why) = match &status {
            Some(Status::Unavailable(short, why)) => (*short, why.as_str()),
            Some(Status::Stopped) => ("start…", ""),
            Some(Status::On) => (crate::sync::idle(), ""),
            _ => ("", ""),
        };
        let mut row = menus::row("Sync", Icon::Named("emblem-synchronizing-symbolic"), detail, on, run);
        // One that can say why can be chosen.
        row.enabled = status.is_some() && (why.is_empty() || detail.ends_with('?'));
        let p = pane.clone();
        let b = Flyout::row(target, row, 35, on.then(|| -> menus::Run { Rc::new(move || p("sync")) }));
        if let (false, Some(line)) = (why.is_empty(), b.parent()) {
            line.set_tooltip_text(Some(why));
        }
    }
    fn file_pane(self: &Rc<Self>, right: &gtk::Box, which: &str) {
        Flyout::clear(right);
        right.set_size_request(242, 372);
        let me = self.weak();
        let run = |f: Box<dyn Fn(&Rc<App>)>| -> menus::Run {
            let me = me.clone();
            Rc::new(move || {
                if let Some(a) = me.upgrade() {
                    f(&a);
                }
            })
        };
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.set_vexpand(true);
        match which {
            "new" | "save" | "print" | "sync" => {
                let pdf = self.pdf().is_some();
                Flyout::heading(
                    &body,
                    match which {
                        "new" => "New",
                        "save" => "Save as",
                        "sync" => "Sync",
                        _ => "Print",
                    },
                );
                let rows: Vec<(&str, &str, &str, menus::Run)> = if which == "new" {
                    vec![
                        (
                            "Document",
                            "",
                            "document-new-symbolic",
                            run(Box::new(|a| a.request(Action::New))),
                        ),
                        (
                            "Notebook",
                            "OneNote",
                            "view-tabs",
                            run(Box::new(|a| a.request(Action::NewNotebook))),
                        ),
                    ]
                } else if which == "save" && pdf {
                    vec![("PDF document", "PDF", "x-office-document-symbolic", run(Box::new(|a| a.pdf_run(Cmd::SaveAs))))]
                } else if which == "print" && pdf {
                    vec![("Print…", "", "document-print-symbolic", run(Box::new(|a| a.print())))]
                } else if which == "save" {
                    vec![
                        (
                            "Word document",
                            "DOCX",
                            "x-office-document-symbolic",
                            run(Box::new(|a| {
                                a.save_as(true, false, None, Some("docx".into()))
                            })),
                        ),
                        (
                            "OpenDocument text",
                            "ODT",
                            "x-office-document-symbolic",
                            run(Box::new(|a| {
                                a.save_as(true, false, None, Some("odt".into()))
                            })),
                        ),
                        (
                            "Rich text",
                            "RTF",
                            "format-text-rich-symbolic",
                            run(Box::new(|a| {
                                a.save_as(true, false, None, Some("rtf".into()))
                            })),
                        ),
                        (
                            "Plain text",
                            "TXT",
                            "text-x-generic-symbolic",
                            run(Box::new(|a| {
                                a.save_as(true, false, None, Some("txt".into()))
                            })),
                        ),
                        (
                            "OneNote notebook",
                            "ONETOC2",
                            "view-tabs",
                            run(Box::new(|a| {
                                a.save_as(true, false, None, Some("onetoc2".into()))
                            })),
                        ),
                        (
                            "OneNote package",
                            "ONEPKG",
                            "view-tabs",
                            run(Box::new(|a| {
                                a.save_as(true, false, None, Some("onepkg".into()))
                            })),
                        ),
                        (
                            "Export PDF",
                            "PDF",
                            "x-office-document-symbolic",
                            run(Box::new(|a| {
                                a.save_as(true, true, None, Some("pdf".into()))
                            })),
                        ),
                    ]
                } else if which == "sync" {
                    vec![
                        ("Connect a device…", "", "list-add-symbolic", run(Box::new(|a| a.sync_window()))),
                        ("Open the synced folder", "", "document-open-symbolic", run(Box::new(|a| a.open_ditto()))),
                    ]
                } else {
                    vec![
                        (
                            "Print…",
                            "",
                            "document-print-symbolic",
                            run(Box::new(|a| a.print())),
                        ),
                        (
                            "Page preview",
                            "",
                            "document-print-preview-symbolic",
                            run(Box::new(|a| a.preview())),
                        ),
                        (
                            "Page setup…",
                            "",
                            "document-page-setup-symbolic",
                            run(Box::new(|a| a.page_setup())),
                        ),
                    ]
                };
                for (name, detail, icon, f) in rows {
                    let b = Flyout::row(
                        &body,
                        menus::row(name, Icon::Named(icon), detail, false, f),
                        42,
                        None,
                    );
                    b.set_size_request(228, 42);
                }
                right.append(&body);
                let back = {
                    let me = self.weak();
                    let right = right.clone();
                    move || {
                        if let Some(a) = me.upgrade() {
                            a.file_pane(&right, "recent");
                        }
                    }
                };
                let b = gtk::Button::new();
                let row = hbox(6);
                let i = super::icons::new("document-open-recent-symbolic", 16);
                i.set_size_request(26, -1);
                row.append(&i);
                let l = gtk::Label::new(Some("Recent documents"));
                l.add_css_class("menu-row");
                row.append(&l);
                b.set_child(Some(&row));
                b.set_size_request(228, 32);
                b.connect_clicked(move |_| back());
                right.append(&b);
                if let Some(first) = body
                    .first_child()
                    .and_then(|c| c.next_sibling())
                    .and_then(|c| c.next_sibling())
                {
                    first.grab_focus();
                }
            }
            _ => {
                // A toggle between recent documents and the version history.
                let versions = crate::prefs::get().versions;
                let toggle = hbox(4);
                toggle.set_margin_start(6);
                toggle.set_margin_end(6);
                toggle.set_margin_top(4);
                toggle.set_homogeneous(true);
                for (label, on) in [("Recent", false), ("Versions", true)] {
                    let b = gtk::ToggleButton::with_label(label);
                    b.add_css_class("pane-switch");
                    b.set_active(on == versions);
                    let me = self.weak();
                    let right2 = right.clone();
                    b.connect_clicked(move |_| {
                        if let Some(a) = me.upgrade() {
                            crate::prefs::update(|p| p.versions = on);
                            a.file_pane(&right2, "recent");
                        }
                    });
                    toggle.append(&b);
                }
                body.append(&toggle);
                Flyout::line(&body);
                if versions {
                    self.version_rows(&body);
                    right.append(&body);
                    return;
                }
                let paths = self.recent.borrow().paths.clone();
                if paths.is_empty() {
                    let l = gtk::Label::new(Some("No recent documents"));
                    l.add_css_class("detail");
                    l.set_xalign(0.);
                    l.set_margin_start(10);
                    l.set_margin_top(10);
                    body.append(&l);
                }
                for (i, path) in paths.iter().enumerate() {
                    let name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let folder = path
                        .parent()
                        .map(|d| d.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let p = path.clone();
                    Flyout::recent(
                        &body,
                        i,
                        &name,
                        &folder,
                        run(Box::new(move |a| a.request(Action::Open(p.clone())))),
                    );
                }
                right.append(&body);
                if !paths.is_empty() {
                    let me = self.weak();
                    let right2 = right.clone();
                    let clear: menus::Run = Rc::new(move || {
                        if let Some(a) = me.upgrade() {
                            a.recent.borrow_mut().clear();
                            a.file_pane(&right2, "recent");
                        }
                    });
                    let b = gtk::Button::new();
                    let row = hbox(6);
                    let i = super::icons::new("edit-clear-all-symbolic", 16);
                    i.set_size_request(26, -1);
                    row.append(&i);
                    let l = gtk::Label::new(Some("Clear recent list"));
                    l.add_css_class("menu-row");
                    row.append(&l);
                    b.set_child(Some(&row));
                    b.set_size_request(228, 32);
                    b.connect_clicked(move |_| clear());
                    right.append(&b);
                }
            }
        }
    }
    /// The versions the File menu lists: the open document's, newest first.
    fn versions(&self) -> Vec<crate::history::Version> {
        match self.path.borrow().as_deref() {
            Some(p) if !self.in_notebook() && crate::history::applies(p) => crate::history::list(p),
            _ => vec![],
        }
    }
    /// The versions of the page shown that its OneNote file holds.
    fn page_history(&self) -> Option<crate::onenote_write::History> {
        let path = self.path.borrow().clone().filter(|_| self.vault.borrow().is_none());
        book::history(&self.notebook.borrow(), self.section.get(), path.as_deref(), self.password.borrow().as_ref())
    }
    /// Puts an older version of the page in its place, not yet saved. Changes
    /// to the page are saved first, so they become a version too.
    fn show_page_version(self: &Rc<Self>, history: &crate::onenote_write::History, version: &crate::onenote_write::merge::PageVersion) {
        let shown = self.editor.borrow().clone();
        if shown.dirty() {
            let Some(path) = self.path.borrow().clone() else { return };
            if let Err(err) = self.save_notebook_here(&path, false) {
                return self.message(&format!("{err}\n\nSave the notebook first."));
            }
            self.set_clean();
            self.autosave.stamp.set(autosave::stamp(Some(&path)));
        }
        let page = match history.page(version) {
            Ok(p) => p,
            Err(err) => return self.message(&err),
        };
        let at = self.section.get();
        let mut captured = match self.capture_sections() {
            Ok(s) => s,
            Err(err) => return self.message(&err),
        };
        let current = {
            let mut sections = self.notebook.borrow_mut();
            let Some(s) = sections.get_mut(at) else { return };
            let i = s.current;
            s.pages[i].show_version(page, captured[at].pages.swap_remove(i));
            i
        };
        let Some(e) = self.page_editor(at, current) else { return };
        self.attach(e);
        self.build_pages();
        self.flash(&format!("Page from {}. Save to keep it.", crate::history::page_row(version).0));
        self.update();
    }
    /// The open document's version history, for the File menu.
    fn version_rows(self: &Rc<Self>, body: &gtk::Box) {
        // Each version: when, what else to say, and what opens it.
        type Open = Rc<dyn Fn(&Rc<App>)>;
        let mut rows: Vec<(String, String, Open)> = vec![];
        if let Some(h) = self.page_history().map(Rc::new) {
            for v in h.versions.clone() {
                let (when, by) = crate::history::page_row(&v);
                let h = h.clone();
                rows.push((when, by, Rc::new(move |a: &Rc<App>| a.show_page_version(&h, &v))));
            }
        }
        let doc = self.path.borrow().clone().unwrap_or_default();
        for v in self.versions() {
            let doc = doc.clone();
            let (when, detail) = (crate::history::when(&v), crate::history::detail(&v));
            rows.push((when, detail, Rc::new(move |a: &Rc<App>| a.request(Action::OpenVersion(doc.clone(), v.clone())))));
        }
        let empty = if self.vault.borrow().is_some() {
            Some("Vaults have no version history.")
        } else if self.in_notebook() && self.path.borrow().is_none() {
            Some("Save the notebook to start its pages' version history.")
        } else if self.in_notebook() && rows.is_empty() {
            Some("No versions of this page yet. Saving a changed page keeps the one before.")
        } else if self.pdf().is_some() {
            Some("PDF files have no version history: it would keep what you delete.")
        } else if self.path.borrow().is_none() {
            Some("Save the document to start its version history.")
        } else if rows.is_empty() {
            Some("No versions yet. Each save and auto save adds one.")
        } else {
            None
        };
        if let Some(text) = empty {
            let l = gtk::Label::new(Some(text));
            l.add_css_class("detail");
            l.set_xalign(0.);
            l.set_wrap(true);
            l.set_max_width_chars(28);
            l.set_margin_start(10);
            l.set_margin_end(10);
            l.set_margin_top(10);
            body.append(&l);
            return;
        }
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for (i, (when, detail, open)) in rows.into_iter().enumerate() {
            let me = self.weak();
            Flyout::recent(
                &list,
                i,
                &when,
                &detail,
                Rc::new(move || {
                    if let Some(a) = me.upgrade() {
                        open(&a);
                    }
                }),
            );
        }
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_vexpand(true);
        scroll.set_min_content_height(300);
        scroll.set_child(Some(&list));
        body.append(&scroll);
    }
    fn view_flyout(self: &Rc<Self>) {
        let f = Rc::new(Flyout::new(196));
        f.right.set_visible(false);
        let me = self.weak();
        let run = |f: Box<dyn Fn(&Rc<App>)>| -> menus::Run {
            let me = me.clone();
            Rc::new(move || {
                if let Some(a) = me.upgrade() {
                    f(&a);
                }
            })
        };
        let left = &f.left;
        left.set_margin_top(4);
        let pdf = self.pdf();
        let zoom = format!("{}%", pdf.as_ref().map_or_else(|| (self.editor.borrow().zoom() * 100.).round() as i32, |p| p.view.borrow().percent()));
        Flyout::row(
            left,
            menus::row(
                "Zoom in",
                Icon::Named("zoom-in-symbolic"),
                "",
                false,
                run(Box::new(|a| a.zoom(1.1))),
            ),
            32,
            None,
        );
        Flyout::row(
            left,
            menus::row(
                "Zoom out",
                Icon::Named("zoom-out-symbolic"),
                "",
                false,
                run(Box::new(|a| a.zoom(1. / 1.1))),
            ),
            32,
            None,
        );
        Flyout::row(
            left,
            menus::row(
                if pdf.is_some() { "Fit width" } else { "Reset zoom" },
                Icon::Named("zoom-original-symbolic"),
                &zoom,
                false,
                run(Box::new(|a| a.zoom(0.))),
            ),
            32,
            None,
        );
        Flyout::line(left);
        // With a OneNote section open, the ruler's place holds the page tabs.
        let (bar, bar_icon, bar_on) = if self.notebook.borrow().is_empty() {
            ("Ruler", "view-paged-symbolic", self.show_ruler.get())
        } else {
            ("Tabs", "view-tabs-symbolic", self.show_tabs.get())
        };
        let sidebar = (!self.notebook.borrow().is_empty() || pdf.is_some())
            .then(|| ("Sidebar", "view-sidebar-symbolic", self.show_pages.get(), "win.sidebar"));
        for (name, icon, on, action) in [
            pdf.is_none().then_some((bar, bar_icon, bar_on, "win.ruler")),
            sidebar,
            Some((
                "Status bar",
                "dialog-information-symbolic",
                self.show_status.get(),
                "win.status-bar",
            )),
            Some((
                "Scroll bar",
                "view-reveal-symbolic",
                self.show_scroll.get(),
                "win.scrollbar",
            )),
            Some((
                "Ribbon",
                "view-continuous-symbolic",
                self.show_ribbon.get(),
                "win.ribbon",
            )),
            Some((
                "Dark mode",
                "weather-clear-night-symbolic",
                self.dark.get(),
                "win.dark",
            )),
        ].into_iter().flatten() {
            let mut r = menus::row(
                name,
                Icon::Named(icon),
                "",
                false,
                run(Box::new(move |a| {
                    let _ = WidgetExt::activate_action(&a.window, action, None);
                })),
            );
            r.detail = if on { "✓".into() } else { String::new() };
            Flyout::row(left, r, 32, None);
        }
        if pdf.is_none() {
        Flyout::line(left);
        Flyout::row(
            left,
            menus::row(
                "Paragraph and tabs",
                Icon::Named("format-justify-left-symbolic"),
                "",
                false,
                run(Box::new(|a| a.paragraph_dialog())),
            ),
            32,
            None,
        );
        for (name, icon, which) in [
            ("Word wrap", "format-justify-fill-symbolic", "wrap"),
            ("Measurement units", "view-paged-symbolic", "units"),
            ("Columns", "view-dual-symbolic", "columns"),
        ] {
            let f2 = f.clone();
            let me = self.weak();
            let open: menus::Run = Rc::new(move || {
                if let Some(a) = me.upgrade() {
                    a.view_pane(&f2.right, which);
                }
            });
            let mut r = menus::row(name, Icon::Named(icon), "›", false, open.clone());
            r.run = open;
            // Expanding rows keep the menu open.
            let line = hbox(0);
            let b = gtk::Button::new();
            let content = hbox(6);
            let i = super::icons::new(icon, 16);
            i.set_size_request(26, -1);
            content.append(&i);
            let l = gtk::Label::new(Some(name));
            l.add_css_class("menu-row");
            l.set_hexpand(true);
            l.set_xalign(0.);
            content.append(&l);
            let arrow = gtk::Label::new(Some("›"));
            arrow.add_css_class("icon");
            content.append(&arrow);
            b.set_child(Some(&content));
            b.set_size_request(194, 32);
            let open = r.run.clone();
            b.connect_clicked(move |_| open());
            line.append(&b);
            left.append(&line);
        }
        }
        let popover = menus::shell(&self.view_button, &f.root);
        popover.add_css_class("notebook-menu");
        popover.set_halign(gtk::Align::Start);
        popover.popup();
        if let Some(first) = f.left.first_child().and_then(|r| r.first_child()) {
            first.grab_focus();
        }
    }
    fn view_pane(self: &Rc<Self>, right: &gtk::Box, which: &str) {
        Flyout::clear(right);
        right.set_visible(true);
        let me = self.weak();
        let wrap = self.wrap.get();
        let units = self.units.get();
        let columns = self
            .editor
            .borrow()
            .meta
            .borrow()
            .columns
            .map_or(1, |c| c.count);
        let choices: Vec<(&str, bool, menus::Run)> = match which {
            "wrap" => ["No wrap", "Wrap to window", "Wrap to page"]
                .into_iter()
                .enumerate()
                .map(|(n, name)| {
                    let me = me.clone();
                    (
                        name,
                        wrap == n as u8,
                        Rc::new(move || {
                            if let Some(a) = me.upgrade() {
                                a.wrap.set(n as u8);
                                a.apply_wrap();
                            }
                        }) as menus::Run,
                    )
                })
                .collect(),
            "units" => [
                (Units::Inches, "Inches"),
                (Units::Centimeters, "Centimeters"),
                (Units::Points, "Points"),
                (Units::Picas, "Picas"),
            ]
            .into_iter()
            .map(|(u, name)| {
                let me = me.clone();
                (
                    name,
                    units == u,
                    Rc::new(move || {
                        if let Some(a) = me.upgrade() {
                            a.units.set(u);
                            a.ruler.queue_draw();
                        }
                    }) as menus::Run,
                )
            })
            .collect(),
            _ => ["One column", "Two columns", "Three columns"]
                .into_iter()
                .enumerate()
                .map(|(n, name)| {
                    let me = me.clone();
                    (
                        name,
                        columns == n + 1,
                        Rc::new(move || {
                            if let Some(a) = me.upgrade() {
                                let _ = WidgetExt::activate_action(
                                    &a.window,
                                    "win.columns",
                                    Some(&((n + 1) as i32).to_variant()),
                                );
                            }
                        }) as menus::Run,
                    )
                })
                .collect(),
        };
        let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        right.append(&spacer);
        let mut first = None;
        for (name, on, run) in choices {
            let b = Flyout::row(right, menus::row(name, Icon::None, "", on, run), 34, None);
            b.set_size_request(192, 34);
            first.get_or_insert(b);
        }
        if let Some(b) = first {
            b.grab_focus();
        }
    }

    // ----- actions ----------------------------------------------------------

    fn actions(self: &Rc<Self>) {
        let w = &self.window;
        let add = |name: &str,
                   param: Option<&glib::VariantTy>,
                   f: Box<dyn Fn(&Rc<App>, Option<&glib::Variant>)>| {
            let a = gio::SimpleAction::new(name, param);
            let own = name.to_owned();
            a.connect_activate(weak_action(self, move |a, v| {
                if !a.pdf_action(&own, v) {
                    f(a, v);
                }
            }));
            w.add_action(&a);
        };
        let s = Some(glib::VariantTy::STRING);
        let i = Some(glib::VariantTy::INT32);
        add("new", None, Box::new(|a, _| a.request(Action::New)));
        add("open", None, Box::new(|a, _| a.open_dialog()));
        add(
            "save",
            None,
            Box::new(|a, _| a.save_as(false, false, None, None)),
        );
        add(
            "save-as",
            s,
            Box::new(|a, v| {
                let f = v.and_then(|v| v.str()).unwrap_or("").to_string();
                a.save_as(true, false, None, (!f.is_empty()).then_some(f));
            }),
        );
        add(
            "export-pdf",
            None,
            Box::new(|a, _| a.save_as(true, true, None, Some("pdf".into()))),
        );
        add("print", None, Box::new(|a, _| a.print()));
        add("preview", None, Box::new(|a, _| a.preview()));
        add("page-setup", None, Box::new(|a, _| a.page_setup()));
        add("autosave", None, Box::new(|a, _| a.toggle_autosave()));
        add("encryption", None, Box::new(|a, _| a.toggle_encryption()));
        add("sync", None, Box::new(|a, _| a.toggle_sync()));
        add("close", None, Box::new(|a, _| a.request(Action::Close)));
        add("about", None, Box::new(|a, _| a.about()));
        add("file-menu", None, Box::new(|a, _| a.file_flyout()));
        add("view-menu", None, Box::new(|a, _| a.view_flyout()));

        add(
            "tag",
            i,
            Box::new(|a, v| {
                let tag = v.and_then(|v| v.get::<i32>()).and_then(|n| TAGS.get(n as usize));
                if let (true, Some((symbol, _))) = (a.in_notebook(), tag) {
                    a.active().press_tag(*symbol);
                }
            }),
        );
        add(
            "undo",
            None,
            Box::new(|a, _| {
                a.active().undo();
                a.update_ribbon();
            }),
        );
        add(
            "redo",
            None,
            Box::new(|a, _| {
                a.active().redo();
                a.update_ribbon();
            }),
        );
        add(
            "cut",
            None,
            Box::new(|a, _| a.active().view.emit_cut_clipboard()),
        );
        add(
            "copy",
            None,
            Box::new(|a, _| a.active().view.emit_copy_clipboard()),
        );
        add("paste", None, Box::new(|a, _| a.active().paste(false)));
        add("paste-text", None, Box::new(|a, _| a.active().paste(true)));
        add(
            "select-all",
            None,
            Box::new(|a, _| {
                let e = a.active();
                e.select(0, e.buffer.char_count());
                e.view.grab_focus();
            }),
        );
        add("find", None, Box::new(|a, _| a.show_find(false)));
        add("replace", None, Box::new(|a, _| a.show_find(true)));
        add("find-next", None, Box::new(|a, _| a.find_next(false)));
        add("replace-one", None, Box::new(|a, _| a.find_next(true)));
        add(
            "replace-all",
            None,
            Box::new(|a, _| {
                let n = a
                    .editor
                    .borrow()
                    .replace_all(&a.search.text(), &a.replace.text());
                a.flash(&format!("{n} replacement{}", if n == 1 { "" } else { "s" }));
            }),
        );
        add(
            "find-close",
            None,
            Box::new(|a, _| {
                a.find_bar.set_reveal_child(false);
                a.update_ribbon();
                a.focus();
            }),
        );
        for (name, bit) in [
            ("bold", BOLD),
            ("italic", ITALIC),
            ("underline", UNDERLINE),
            ("strike", STRIKE),
            ("sub", SUBSCRIPT),
            ("super", SUPERSCRIPT),
        ] {
            add(
                name,
                None,
                Box::new(move |a, _| {
                    a.active().toggle(bit);
                    a.update_ribbon();
                }),
            );
        }
        add(
            "clear-format",
            None,
            Box::new(|a, _| {
                a.active().clear_format();
                a.update_ribbon();
            }),
        );
        add("grow", None, Box::new(|a, _| a.step_size(true)));
        add("shrink", None, Box::new(|a, _| a.step_size(false)));
        add(
            "heading",
            i,
            Box::new(|a, v| {
                let n = v.and_then(|v| v.get::<i32>()).unwrap_or(0).clamp(0, 6) as usize;
                a.active().heading(n);
                a.update_ribbon();
            }),
        );
        add(
            "align",
            s,
            Box::new(|a, v| {
                a.active()
                    .align(match v.and_then(|v| v.str()).unwrap_or("left") {
                        "center" => 3,
                        "right" => 2,
                        "justify" => 4,
                        _ => 1,
                    });
                a.update_ribbon();
            }),
        );
        add(
            "bullets",
            None,
            Box::new(|a, _| {
                a.active().toggle_bullets();
                a.update_ribbon();
            }),
        );
        add(
            "list",
            i,
            Box::new(|a, v| {
                let n = v.and_then(|v| v.get::<i32>()).unwrap_or(0).clamp(0, 6) as u16;
                a.active().list(n);
                a.update_ribbon();
            }),
        );
        add(
            "indent",
            None,
            Box::new(|a, _| {
                a.active().indent(360);
                a.ruler.queue_draw();
            }),
        );
        add(
            "outdent",
            None,
            Box::new(|a, _| {
                a.active().indent(-360);
                a.ruler.queue_draw();
            }),
        );
        add(
            "spacing",
            s,
            Box::new(|a, v| {
                let v: f64 = v
                    .and_then(|v| v.str())
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1.);
                a.active().spacing(v);
                a.update_ribbon();
            }),
        );
        add(
            "space-after",
            None,
            Box::new(|a, _| a.active().toggle_space_after()),
        );
        add(
            "paragraph-dialog",
            None,
            Box::new(|a, _| a.paragraph_dialog()),
        );
        add("insert-image", None, Box::new(|a, _| a.insert_image()));
        add(
            "draw",
            None,
            Box::new(|a, _| {
                // In a notebook, Draw draws right on the page.
                if a.in_notebook() {
                    return a.toggle_ink();
                }
                if a.active().is_cell() {
                    return a.flash("Place the cursor outside a table to anchor a drawing.");
                }
                let me = Rc::downgrade(a);
                dialogs::draw(a.window.upcast_ref(), move |png| {
                    let Some(app) = me.upgrade() else { return };
                    match crate::pages::picture(png, false) {
                        Ok(p) => {
                            app.active().insert_picture(p);
                        }
                        Err(e) => app.message(&e),
                    }
                });
            }),
        );
        add("font-dialog", None, Box::new(|a, _| a.font_dialog()));
        add(
            "insert-date",
            None,
            Box::new(|a, _| {
                let d = crate::tools::dates()[0].clone();
                a.active().insert_text(&d);
            }),
        );
        add("insert-link", None, Box::new(|a, _| a.link_dialog()));
        add(
            "insert-rule",
            None,
            Box::new(|a, _| {
                if !a.active().insert_rule() {
                    a.flash("Insert horizontal lines outside tables.");
                }
            }),
        );
        add(
            "table",
            s,
            Box::new(|a, v| {
                let cmd = v.and_then(|v| v.str()).unwrap_or("").to_string();
                if let Err(e) = a.editor.borrow().table_action(&cmd) {
                    a.flash(&e);
                }
            }),
        );
        add(
            "picture",
            s,
            Box::new(|a, v| {
                let cmd = v.and_then(|v| v.str()).unwrap_or("").to_string();
                a.picture_action(&cmd);
            }),
        );
        add("object", None, Box::new(|a, _| a.browse_object()));
        add("zoom-in", None, Box::new(|a, _| a.zoom(1.1)));
        add("zoom-out", None, Box::new(|a, _| a.zoom(1. / 1.1)));
        add("zoom-reset", None, Box::new(|a, _| a.zoom(0.)));
        add(
            "status-bar",
            None,
            Box::new(|a, _| {
                a.show_status.set(!a.show_status.get());
                a.apply_status();
                crate::prefs::update(|p| p.status = a.show_status.get());
                a.update();
            }),
        );
        add(
            "ribbon",
            None,
            Box::new(|a, _| {
                a.show_ribbon.set(!a.show_ribbon.get());
                a.ribbon.root.set_visible(a.show_ribbon.get());
                if let Some(c) = a.fold_button.child() {
                    super::icons::set(
                        &c,
                        if a.show_ribbon.get() {
                            "pan-up-symbolic"
                        } else {
                            "pan-down-symbolic"
                        },
                    );
                }
            }),
        );
        add(
            "ruler",
            None,
            Box::new(|a, _| {
                if a.notebook.borrow().is_empty() {
                    a.show_ruler.set(!a.show_ruler.get());
                    crate::prefs::update(|p| p.ruler = a.show_ruler.get());
                } else {
                    a.show_tabs.set(!a.show_tabs.get());
                }
                a.show_bars();
            }),
        );
        add(
            "sidebar",
            None,
            Box::new(|a, _| {
                let show = !a.show_pages.get();
                if !show {
                    a.set_toc(false);
                }
                a.show_pages.set(show);
                a.show_bars();
            }),
        );
        add("page-next", None, Box::new(|a, _| a.step_page(true)));
        add("page-previous", None, Box::new(|a, _| a.step_page(false)));
        self.show_bars();
        add(
            "scrollbar",
            None,
            Box::new(|a, _| {
                a.show_scroll.set(!a.show_scroll.get());
                a.apply_scroll();
                crate::prefs::update(|p| p.scrollbar = a.show_scroll.get());
            }),
        );
        add(
            "dark",
            None,
            Box::new(|a, _| {
                let on = !a.dark.get();
                a.dark.set(on);
                a.apply_dark();
                crate::prefs::update(|p| p.dark = on);
                a.editor.borrow().set_dark(on);
                if let Some(p) = a.pdf() {
                    p.refresh();
                }
                a.ribbon.root.queue_draw();
                let mut c = a.ribbon.root.first_child();
                while let Some(w) = c {
                    if let Some(x) = w.first_child() {
                        x.queue_draw();
                        let mut y = x.first_child();
                        while let Some(z) = y {
                            z.queue_draw();
                            y = z.next_sibling();
                        }
                    }
                    c = w.next_sibling();
                }
                a.ruler.queue_draw();
            }),
        );
        add(
            "wrap",
            s,
            Box::new(|a, v| {
                a.wrap
                    .set(match v.and_then(|v| v.str()).unwrap_or("window") {
                        "none" => 0,
                        "page" => 2,
                        _ => 1,
                    });
                a.apply_wrap();
            }),
        );
        add(
            "columns",
            i,
            Box::new(|a, v| {
                let n = v.and_then(|v| v.get::<i32>()).unwrap_or(1).clamp(1, 3) as usize;
                {
                    let e = a.editor.borrow();
                    e.meta.borrow_mut().columns = Some(crate::layout::Columns::new(n, 360));
                    e.set_dirty(true);
                }
                a.preview();
            }),
        );
        add(
            "context-menu",
            None,
            Box::new(|a, _| {
                let e = a.active();
                let rect = e
                    .view
                    .iter_location(&e.buffer.iter_at_mark(&e.buffer.get_insert()));
                let (x, y) = e.view.buffer_to_window_coords(
                    gtk::TextWindowType::Widget,
                    rect.x(),
                    rect.y() + rect.height(),
                );
                a.context_menu(&e, x as f64, y as f64);
            }),
        );

        let app = self.window.application().unwrap();
        for (action, keys) in [
            ("win.new", &["<Primary>n"][..]),
            ("win.open", &["<Primary>o"]),
            ("win.save", &["<Primary>s"]),
            ("win.save-as::", &["<Primary><Shift>s"]),
            ("win.print", &["<Primary>p"]),
            ("win.preview", &["<Primary><Shift>p"]),
            ("win.close", &["<Primary>w"]),
            ("win.undo", &["<Primary>z"]),
            ("win.redo", &["<Primary>y", "<Primary><Shift>z"]),
            ("win.paste-text", &["<Primary><Shift>v"]),
            ("win.find", &["<Primary>f"]),
            ("win.replace", &["<Primary>h"]),
            ("win.tag(0)", &["<Primary>1"]),
            ("win.tag(1)", &["<Primary>2"]),
            ("win.tag(2)", &["<Primary>3"]),
            ("win.bold", &["<Primary>b"]),
            ("win.italic", &["<Primary>i"]),
            ("win.underline", &["<Primary>u"]),
            ("win.font-dialog", &["<Primary>d"]),
            ("win.align::left", &["<Primary>l"]),
            ("win.align::center", &["<Primary>e"]),
            ("win.align::right", &["<Primary>r"]),
            ("win.align::justify", &["<Primary>j"]),
            ("win.spacing::1.0", &["<Primary>1"]),
            ("win.spacing::1.5", &["<Primary>5"]),
            ("win.spacing::2.0", &["<Primary>2"]),
            ("win.grow", &["<Primary>bracketright"]),
            ("win.shrink", &["<Primary>bracketleft"]),
            ("win.insert-link", &["<Primary>k"]),
            ("win.insert-date", &["<Primary><Shift>d"]),
            ("win.ribbon", &["<Primary>F1"]),
            ("win.context-menu", &["<Shift>F10", "Menu"]),
            (
                "win.zoom-in",
                &["<Primary>plus", "<Primary>equal", "<Primary>KP_Add"],
            ),
            ("win.zoom-out", &["<Primary>minus", "<Primary>KP_Subtract"]),
            ("win.zoom-reset", &["<Primary>0", "<Primary>KP_0"]),
            ("win.page-next", &["<Primary>Page_Down"]),
            ("win.page-previous", &["<Primary>Page_Up"]),
        ] {
            app.set_accels_for_action(action, keys);
        }
    }

    fn connect_window(self: &Rc<Self>, hover: ribbon::Hover) {
        let me = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(crate::watch::EVERY.into()), move || match me.upgrade() {
            Some(app) => {
                app.look_at_disk();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        let me = Rc::downgrade(self);
        self.toc_button.connect_clicked(move |_| {
            if let Some(a) = me.upgrade() {
                a.set_toc(!a.toc_open.get());
            }
        });
        // A right click in the sidebar offers new pages, and renaming.
        let menu_click = gtk::GestureClick::new();
        menu_click.set_button(3);
        menu_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = Rc::downgrade(self);
        menu_click.connect_pressed(move |g, _, x, y| {
            if let Some(a) = me.upgrade() {
                g.set_state(gtk::EventSequenceState::Claimed);
                if let Some(p) = a.pdf() {
                    return p.page_menu(a.sidebar.upcast_ref(), (x, y));
                }
                a.sidebar_menu(x, y);
            }
        });
        self.sidebar.add_controller(menu_click);
        // The colors for a PDF's tools stay open until something else is used.
        let press = gtk::GestureClick::new();
        press.set_button(0);
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = Rc::downgrade(self);
        press.connect_pressed(move |g, _, _, _| {
            if let Some(p) = me.upgrade().and_then(|a| a.pdf()) {
                p.leave_flyout(g.current_event().and_then(|e| e.surface()));
            }
        });
        self.window.add_controller(press);
        // Clicking the document puts the page tabs back in the sidebar.
        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = Rc::downgrade(self);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(a) = me.upgrade() {
                if a.toc_open.get() {
                    a.set_toc(false);
                }
            }
        });
        self.holder.add_controller(click);
        let me = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            let Some(app) = me.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if app.closing.get() {
                return glib::Propagation::Proceed;
            }
            app.request(Action::Close);
            // GTK ignores closing the window from in here, so it goes on
            // closing if nothing had to be asked or saved first.
            if app.closing.get() { glib::Propagation::Proceed } else { glib::Propagation::Stop }
        });
        let me = Rc::downgrade(self);
        self.file_button.connect_clicked(move |_| {
            if let Some(a) = me.upgrade() {
                a.file_flyout();
            }
        });
        let me = Rc::downgrade(self);
        self.view_button.connect_clicked(move |_| {
            if let Some(a) = me.upgrade() {
                a.view_flyout();
            }
        });
        for (w, id) in [
            (self.file_button.clone().upcast::<gtk::Widget>(), "file"),
            (self.view_button.clone().upcast(), "view"),
            (self.fold_button.clone().upcast(), "fold"),
            (self.preview_button.clone().upcast(), "preview"),
        ] {
            let motion = gtk::EventControllerMotion::new();
            let h = hover.clone();
            motion.connect_enter(move |_, _, _| h(ribbon::help(id)));
            let h = hover.clone();
            motion.connect_leave(move |_| h(""));
            w.add_controller(motion);
        }
        // Find bar keys: Enter finds or replaces, Tab switches fields, Esc closes.
        let me = Rc::downgrade(self);
        self.search.connect_activate(move |_| {
            if let Some(app) = me.upgrade() {
                app.find_next(false);
            }
        });
        let me = Rc::downgrade(self);
        self.replace.connect_activate(move |_| {
            if let Some(app) = me.upgrade() {
                app.find_next(true);
            }
        });
        for entry in [&self.search, &self.replace] {
            let keys = gtk::EventControllerKey::new();
            let me = Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    if let Some(app) = me.upgrade() {
                        let _ = WidgetExt::activate_action(&app.window, "win.find-close", None);
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            entry.add_controller(keys);
        }
        // Drop one file onto the window to open it.
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let me = Rc::downgrade(self);
        drop.connect_drop(move |_, value, _, _| {
            let Some(app) = me.upgrade() else {
                return false;
            };
            let Ok(list) = value.get::<gdk::FileList>() else {
                return false;
            };
            let Some(file) = list.files().first().cloned() else { return false };
            match file.path() {
                Some(path) => app.request(Action::Open(path)),
                None => app.message("Wordpad++ opens files on this computer and on mounted drives. Copy the file to a local folder first."),
            }
            true
        });
        self.window.add_controller(drop);
        // Ctrl+wheel zooms.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = Rc::downgrade(self);
        scroll.connect_scroll(move |c, _, dy| {
            if !c.current_event_state().contains(crate::linux::PRIMARY) {
                return glib::Propagation::Proceed;
            }
            if let Some(app) = me.upgrade() {
                app.zoom(if dy < 0. { 1.1 } else { 1. / 1.1 });
            }
            glib::Propagation::Stop
        });
        self.holder.add_controller(scroll);
        // The ruler: draw ticks and the indent marker; click to set the indent.
        let me = Rc::downgrade(self);
        self.ruler.set_draw_func(move |area, cr, w, h| {
            if let Some(app) = me.upgrade() {
                app.draw_ruler(area, cr, w, h);
            }
        });
        let click = gtk::GestureClick::new();
        let me = Rc::downgrade(self);
        click.connect_pressed(move |_, _, x, _| {
            if let Some(app) = me.upgrade() {
                app.ruler_click(x);
            }
        });
        self.ruler.add_controller(click);
        // Right-click menus in the document.
        let me = Rc::downgrade(self);
        crate::edit::set_context_menu(move |e, x, y| {
            if let Some(app) = me.upgrade() {
                app.context_menu(e, x, y);
            }
        });
    }

    /// Right-clicking the document opens the emoji picker: every emoji, with
    /// search, categories, skin tones and recently used ones. The chosen
    /// emoji replaces the selection, like typing.
    fn context_menu(self: &Rc<Self>, e: &Editor, x: f64, y: f64) -> gtk::EmojiChooser {
        let chooser = gtk::EmojiChooser::new();
        chooser.set_parent(&e.view);
        chooser.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let editor = e.clone();
        let me = self.weak();
        chooser.connect_emoji_picked(move |_, emoji| {
            editor.insert_text(emoji);
            editor.view.grab_focus();
            if let Some(a) = me.upgrade() {
                a.update();
            }
        });
        chooser.connect_closed(|c| {
            let c = c.clone();
            glib::idle_add_local_once(move || c.unparent());
        });
        // Screen Clipping, at the bottom of the chooser.
        if let Some(column) = chooser.child().and_downcast::<gtk::Box>() {
            let clip = gtk::Button::with_label("Screen Clipping");
            clip.add_css_class("flat");
            clip.add_css_class("screen-clipping");
            clip.set_margin_top(4);
            clip.set_halign(gtk::Align::End);
            let me = self.weak();
            let c = chooser.clone();
            clip.connect_clicked(move |_| {
                c.popdown();
                if let Some(a) = me.upgrade() {
                    a.screen_clipping();
                }
            });
            column.append(&clip);
        }
        chooser.popup();
        chooser
    }
    /// Draws on the notebook page in `color`, carrying on if drawing has
    /// already started.
    fn draw_with(self: &Rc<Self>, color: u32) {
        self.pen.set(color);
        if self.inking() {
            if let Some(d) = self.drawing.borrow().as_ref() {
                d.ink.borrow_mut().color = color;
            }
            return;
        }
        self.toggle_ink();
    }
    /// Whether the Draw button is drawing on the page shown.
    fn inking(&self) -> bool {
        self.drawing.borrow().as_ref().is_some_and(|d| d.view == self.editor.borrow().view)
    }
    /// Starts or stops drawing on the notebook page with the Draw button: a
    /// layer over the page takes the strokes, and each joins one picture
    /// placed on the page (undo takes strokes away).
    fn toggle_ink(self: &Rc<Self>) {
        if self.inking() {
            if let Some(d) = self.drawing.take() {
                close_colors(&d.colors);
                self.window.remove_controller(&d.keys);
                self.window.remove_controller(&d.press);
                d.area.set_visible(false);
            }
            self.editor.borrow().view.grab_focus();
            self.update_ribbon();
            return;
        }
        if let Some(old) = self.drawing.take() {
            close_colors(&old.colors);
            self.window.remove_controller(&old.keys);
            self.window.remove_controller(&old.press);
            old.area.set_visible(false);
        }
        let e = self.editor.borrow().clone();
        let colors: Rc<RefCell<Option<gtk::Popover>>> = Rc::default();
        // The text that has the cursor: typing goes there.
        let typing = self.active().view.clone();
        let area = gtk::DrawingArea::new();
        area.add_css_class("wordpad-ink");
        area.set_cursor_from_name(Some("crosshair"));
        area.set_focusable(true);
        let end = e.buffer.end_iter();
        let (y, h) = e.view.line_yrange(&end);
        area.set_size_request(e.view.width().max(1), (y + h).max(e.view.height()).max(1));
        e.view.add_overlay(&area, 0, 0);
        let ink = Rc::new(RefCell::new(crate::ink::Ink::with_color(self.pen.get())));
        {
            let ink = ink.clone();
            let e = e.clone();
            let me = self.weak();
            area.set_draw_func(move |_, cr, _, _| {
                let ink = ink.borrow();
                if ink.current.is_empty() {
                    return;
                }
                let dark = me.upgrade().is_some_and(|a| a.dark.get());
                let color = if dark { crate::ink::on_dark(ink.color) } else { ink.color };
                let c = |s: u32| ((color >> s) & 255) as f64 / 255.;
                cr.set_source_rgb(c(16), c(8), c(0));
                cr.set_line_width(crate::ink::PEN as f64 / 15. * e.zoom());
                cr.set_line_cap(gtk::cairo::LineCap::Round);
                cr.set_line_join(gtk::cairo::LineJoin::Round);
                for (i, p) in ink.current.iter().enumerate() {
                    let (x, y) = e.float_px(*p);
                    if i == 0 {
                        cr.move_to(x as f64, y as f64);
                    }
                    cr.line_to(x as f64 + if ink.current.len() == 1 { 0.5 } else { 0. }, y as f64);
                }
                let _ = cr.stroke();
            });
        }
        let drag = gtk::GestureDrag::new();
        {
            let (ink, e, a, colors) = (ink.clone(), e.clone(), area.clone(), colors.clone());
            drag.connect_drag_begin(move |_, x, y| {
                close_colors(&colors);
                a.grab_focus();
                ink.borrow_mut().point(e.float_at(x as i32, y as i32));
                a.queue_draw();
            });
        }
        {
            let (ink, e, a) = (ink.clone(), e.clone(), area.clone());
            drag.connect_drag_update(move |g, dx, dy| {
                if let Some((x, y)) = g.start_point() {
                    ink.borrow_mut().point(e.float_at((x + dx) as i32, (y + dy) as i32));
                    a.queue_draw();
                }
            });
        }
        {
            let (ink, e, a) = (ink.clone(), e.clone(), area.clone());
            drag.connect_drag_end(move |_, _, _| {
                finish_stroke(&e, &ink);
                a.queue_draw();
            });
        }
        area.add_controller(drag);
        let keys = gtk::EventControllerKey::new();
        let me = self.weak();
        keys.connect_key_pressed(move |keys, key, _, mods| {
            use gtk::gdk::{Key, ModifierType};
            let Some(a) = me.upgrade() else { return glib::Propagation::Proceed };
            // The search box, for one, keeps its own keys.
            let page = a.editor.borrow().view.clone();
            let on_page = RootExt::focus(&a.window).is_some_and(|w| w == page || w.is_ancestor(&page));
            if !on_page || !a.inking() {
                return glib::Propagation::Proceed;
            }
            if key == Key::Escape {
                a.toggle_ink();
                return glib::Propagation::Stop;
            }
            // Typing puts the pen away and goes into the text.
            let command = mods.intersects(ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::META_MASK);
            let types = key.to_unicode().is_some_and(|c| !c.is_control())
                || key.name().is_some_and(|n| n.starts_with("dead_") || n == "Multi_key")
                || matches!(key, Key::Return | Key::KP_Enter | Key::BackSpace | Key::Delete | Key::Tab);
            if types && !command {
                a.toggle_ink();
                typing.grab_focus();
                keys.forward(&typing);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        // The pen colors don't close by themselves: a press anywhere else in
        // the window closes them, on the page or not.
        let press = gtk::GestureClick::new();
        press.set_button(0);
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let open = colors.clone();
        press.connect_pressed(move |g, _, _, _| {
            let inside = open.borrow().as_ref().and_then(|p| p.surface()) == g.current_event().and_then(|e| e.surface());
            if !inside {
                close_colors(&open);
            }
        });
        self.window.add_controller(press.clone());
        // The page takes the focus back after a stroke, so listen for the window.
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        self.window.add_controller(keys.clone());
        area.grab_focus();
        self.drawing.replace(Some(Drawing { view: e.view.clone(), area, colors, keys, press, ink }));
        self.flash("Drawing on the page. Type, click Draw or press Esc to stop.");
        self.update_ribbon();
    }
    /// Screen Clipping: the desktop lets the user pick an area of the
    /// screen, and it goes in as a picture.
    fn screen_clipping(self: &Rc<Self>) {
        self.window.minimize();
        let me = self.weak();
        // Give the window a moment to get out of the way.
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            super::clip::clip(move |result| {
                let Some(app) = me.upgrade() else { return };
                app.window.unminimize();
                app.window.present();
                match result {
                    Ok(Some(png)) => app.insert_picture_data(png, true),
                    Ok(None) => {}
                    Err(err) => app.message(&err),
                }
            });
        });
    }
    /// Inserts a picture: placed on the page in a notebook, or at the cursor.
    /// A Screen Clipping takes up three quarters of the width.
    fn insert_picture_data(self: &Rc<Self>, data: Vec<u8>, clipping: bool) {
        let page = self.editor.borrow().clone();
        let origin = page.notebook_picture_origin();
        let target = if origin.is_some() { page } else { self.active() };
        match crate::pages::picture(data, false) {
            Ok(mut p) => {
                if clipping {
                    p.fill_three_quarters(target.picture_space());
                }
                p.at = origin;
                if !target.insert_picture(p) {
                    self.message("Cannot decode the picture.");
                } else if origin.is_some() {
                    target.view.grab_focus();
                    target.sync_floats();
                }
            }
            Err(err) => self.message(&err),
        }
    }

    // ----- ruler ------------------------------------------------------------

    /// Ruler origin in ruler coordinates: the start of a paragraph's text.
    fn ruler_origin(&self) -> f64 {
        let e = self.editor.borrow();
        let base = e.base_margin() as f64;
        e.view
            .compute_point(&self.ruler, &gtk::graphene::Point::new(0., 0.))
            .map_or(18. + base, |p| p.x() as f64 + base)
    }
    fn draw_ruler(&self, _area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: i32, _h: i32) {
        let p = style::palette();
        let set = |c: u32| {
            let (r, g, b) = style::rgb(c);
            cr.set_source_rgb(r, g, b);
        };
        let zoom = self.editor.borrow().zoom();
        let step = 96. * zoom;
        let (major, ticks, label) = match self.units.get() {
            Units::Centimeters => (step / 2.54, 5, 1),
            Units::Points => (step / 2., 4, 36),
            Units::Picas => (step / 2., 3, 3),
            Units::Inches => (step, 8, 1),
        };
        let origin = self.ruler_origin();
        let layout = pangocairo::functions::create_layout(cr);
        let mut desc = pango::FontDescription::new();
        desc.set_absolute_size(11. * pango::SCALE as f64);
        layout.set_font_description(Some(&desc));
        let count = (((w as f64 - origin - 18.) * ticks as f64 / major) as i32).max(0);
        for i in 0..=count {
            let x = (origin + i as f64 * major / ticks as f64).round();
            if i % ticks == 0 {
                layout.set_text(&(i / ticks * label).to_string());
                let (lw, lh) = layout.pixel_size();
                set(p.dim);
                cr.move_to(x - lw as f64 / 2., (21 - lh) as f64 / 2.);
                pangocairo::functions::show_layout(cr, &layout);
            } else {
                let k = if i * 2 % ticks == 0 { 8. } else { 4. };
                set(p.line);
                cr.rectangle(x, 21. - k, 1., k);
                let _ = cr.fill();
            }
        }
        // The current paragraph's left indent.
        let (l, _) = self.active().layout();
        let start = (l.left + l.first).max(0) as f64 * step / 1440.;
        set(p.accent);
        let x = origin - 3. + start.min(w as f64 - origin - 18.);
        let r = 2.;
        let (y, wd, ht) = (15., 7., 9.);
        cr.new_sub_path();
        cr.arc(x + wd - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.);
        cr.arc(x + wd - r, y + ht - r, r, 0., std::f64::consts::FRAC_PI_2);
        cr.arc(
            x + r,
            y + ht - r,
            r,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
        );
        cr.arc(
            x + r,
            y + r,
            r,
            std::f64::consts::PI,
            1.5 * std::f64::consts::PI,
        );
        cr.close_path();
        let _ = cr.fill();
    }
    fn ruler_click(&self, x: f64) {
        if self.busy.get().is_some() {
            return;
        }
        let zoom = self.editor.borrow().zoom();
        let step = 96. * zoom;
        let unit = match self.units.get() {
            Units::Centimeters => 1440. / 2.54 / 5.,
            Units::Picas => 240.,
            _ => 180.,
        };
        let twips = (x - self.ruler_origin()).max(0.) * 1440. / step;
        let value = ((twips / unit).round() * unit).round() as i32;
        self.active().set_start_indent(value);
        self.ruler.queue_draw();
    }

    // ----- editor -----------------------------------------------------------

    fn active(&self) -> Editor {
        self.editor.borrow().active()
    }
    fn attach(self: &Rc<Self>, e: Editor) {
        let zoom = self.editor.borrow().zoom();
        e.set_zoom(zoom);
        e.set_dark(self.dark.get());
        let me = Rc::downgrade(self);
        e.on_change(move || {
            if let Some(app) = me.upgrade() {
                app.changed();
            }
        });
        let me = Rc::downgrade(self);
        e.on_cursor(move || {
            if let Some(app) = me.upgrade() {
                app.update_ribbon();
                app.update_line();
                app.ruler.queue_draw();
            }
        });
        self.close_pdf();
        self.holder.set_child(Some(&e.view));
        self.editor.replace(e.clone());
        self.apply_wrap();
        match e.header() {
            Some((text, align)) => {
                self.header_summary.set_text(&text);
                self.header_summary.set_xalign(match align {
                    2 => 1.,
                    3 => 0.5,
                    _ => 0.,
                });
                self.header_summary.set_visible(true);
            }
            None => self.header_summary.set_visible(false),
        }
        e.view.grab_focus();
    }
    fn changed(self: &Rc<Self>) {
        if self.dirty() {
            self.schedule_draft();
        }
        self.update();
    }
    fn apply_wrap(&self) {
        let e = self.editor.borrow();
        let view: &gtk::TextView = e.view.upcast_ref();
        match self.wrap.get() {
            0 => {
                view.set_wrap_mode(gtk::WrapMode::None);
                view.set_size_request(-1, -1);
                view.set_halign(gtk::Align::Fill);
            }
            2 => {
                // Wrap to the printable width of a Letter page at this zoom.
                view.set_wrap_mode(gtk::WrapMode::WordChar);
                let width = (634. * e.zoom()) as i32;
                view.set_size_request(width + 2 * e.base_margin(), -1);
                view.set_halign(gtk::Align::Start);
            }
            _ => {
                view.set_wrap_mode(gtk::WrapMode::WordChar);
                view.set_size_request(-1, -1);
                view.set_halign(gtk::Align::Fill);
            }
        }
    }
    fn zoom(&self, factor: f64) {
        if self.pdf().is_some() {
            return self.pdf_run(if factor == 0. { Cmd::FitWidth } else if factor > 1. { Cmd::Larger } else { Cmd::Smaller });
        }
        let e = self.editor.borrow();
        let z = if factor == 0. {
            1.
        } else {
            (e.zoom() * factor).clamp(0.25, 5.)
        };
        e.set_zoom(z);
        drop(e);
        self.apply_wrap();
        self.ruler.queue_draw();
        self.update();
    }
    fn step_size(&self, grow: bool) {
        let e = self.active();
        e.set_size(crate::shared::next_size(e.format().0.size / 20, grow) as f64);
        self.update_ribbon();
    }

    fn name(&self) -> String {
        book::shown_name(self.path.borrow().as_deref(), self.autosave.recovered.borrow().as_deref(), self.version.borrow().as_deref())
    }
    /// Gives the keys to the document again.
    fn focus(&self) {
        match self.pdf() {
            Some(p) => p.focus(),
            None => drop(self.active().view.grab_focus()),
        }
    }
    pub fn update(&self) {
        if let Some(p) = self.pdf() {
            return self.update_pdf(&p.view.borrow());
        }
        let e = self.editor.borrow().clone();
        let title = format!(
            "{}{}{}  —  Wordpad++",
            if self.dirty() { "*" } else { "" },
            self.name(),
            if self.autosave.failed.get() {
                "  ·  Auto save failed"
            } else {
                ""
            }
        );
        self.title.set_text(&title);
        self.window.set_title(Some(&title));
        if self.status_bar.is_visible() {
            let text = e.visible_text();
            let words = text.split_whitespace().count();
            let chars = text
                .chars()
                .filter(|c| *c != '\u{fffc}' && *c != '\n' && *c != '\r')
                .count();
            self.stats.set_text(&format!(
                "{} word{}      ·      {} character{}",
                words,
                if words == 1 { "" } else { "s" },
                chars,
                if chars == 1 { "" } else { "s" }
            ));
            self.zoom_label
                .set_text(&format!("{}%", (e.zoom() * 100.).round()));
            self.preview_button.set_visible(self.window.width() >= 740);
            self.update_line();
            self.update_status();
        }
        self.update_ribbon();
    }
    fn update_line(&self) {
        if !self.status_bar.is_visible() {
            return;
        }
        let e = self.active();
        let it = e.buffer.iter_at_mark(&e.buffer.get_insert());
        self.line_label.set_text(&format!("Ln {}", it.line() + 1));
    }
    /// The right side of the status bar: progress, a note, help for the tool
    /// under the pointer, or the document type.
    fn update_status(&self) {
        let text = if let Some(task) = self.busy.get() {
            task.to_string()
        } else if !self.note.borrow().is_empty() {
            self.note.borrow().clone()
        } else if !self.hover.borrow().is_empty() {
            self.hover.borrow().to_string()
        } else {
            self.document_type().to_uppercase()
        };
        self.status.set_text(&text);
    }
    /// What the open document is, for the status bar.
    fn document_type(&self) -> String {
        let path = self.path.borrow();
        if self.pdf().is_some() {
            "PDF".into()
        } else if self.vault.borrow().is_some() {
            "Obsidian vault".into()
        } else if self.in_notebook() && path.as_deref().is_none_or(crate::onenote::is_path) {
            "OneNote".into()
        } else {
            path.as_deref().map(extension).unwrap_or_else(|| "New document".into())
        }
    }
    fn update_ribbon(&self) {
        if let Some(p) = self.pdf() {
            return self.pdf_ribbon(&p.view.borrow());
        }
        let e = self.active();
        let r = &self.ribbon;
        let (font, same) = e.format();
        for (name, bit) in [
            ("bold", BOLD),
            ("italic", ITALIC),
            ("underline", UNDERLINE),
            ("strike", STRIKE),
            ("sub", SUBSCRIPT),
            ("super", SUPERSCRIPT),
        ] {
            r.set_active(name, e.active_effect(bit));
        }
        let (layout, same_layout) = e.layout();
        r.set_active("list", same_layout && layout.list != 0);
        r.set_active("find", self.find_bar.reveals_child());
        r.set_active("draw", self.inking());
        r.font.set_text(if same { &font.face } else { "Mixed" });
        let pt = font.size as f64 / 20.;
        r.size.set_text(&if !same {
            "—".to_string()
        } else if pt.fract() == 0. {
            format!("{}", pt as i32)
        } else {
            format!("{pt}")
        });
        let busy = self.busy.get().is_some();
        r.set_enabled("undo", e.can_undo());
        r.set_enabled("redo", e.can_redo());
        for name in ["undo", "redo"] {
            if let Some(a) = self
                .window
                .lookup_action(name)
                .and_then(|a| a.downcast::<gio::SimpleAction>().ok())
            {
                a.set_enabled(if name == "undo" {
                    e.can_undo()
                } else {
                    e.can_redo()
                });
            }
        }
        for name in [
            "save",
            "save-as",
            "export-pdf",
            "print",
            "preview",
            "new",
            "open",
        ] {
            if let Some(a) = self
                .window
                .lookup_action(name)
                .and_then(|a| a.downcast::<gio::SimpleAction>().ok())
            {
                a.set_enabled(!busy);
            }
        }
    }
    /// Show a short note in the status bar, or over the page when the
    /// status bar is hidden.
    fn flash(&self, note: &str) {
        self.flash_for(note, 4);
    }
    fn flash_for(&self, note: &str, seconds: u32) {
        self.note.replace(note.into());
        if !self.status_bar.is_visible() {
            self.toast_label.set_text(note);
            self.toast.set_reveal_child(true);
        }
        if let Some(id) = self.note_timer.take() {
            id.remove();
        }
        let me = self.weak();
        let id = glib::timeout_add_seconds_local_once(seconds, move || {
            if let Some(app) = me.upgrade() {
                app.note_timer.take();
                app.note.borrow_mut().clear();
                app.toast.set_reveal_child(false);
                app.update_status();
            }
        });
        self.note_timer.replace(Some(id));
        self.update_status();
    }
    fn weak(&self) -> Weak<App> {
        self.me.borrow().clone()
    }
    pub fn message(&self, text: &str) {
        dialogs::message(self.window.upcast_ref(), text, None);
    }

    // ----- find -------------------------------------------------------------

    fn show_find(&self, replace: bool) {
        self.find_bar.set_reveal_child(true);
        let e = self.active();
        if let Some((a, b)) = e.buffer.selection_bounds() {
            let t = e.buffer.text(&a, &b, false);
            if !t.contains('\n') && !t.contains('\u{2028}') && t.len() < 200 {
                self.search.set_text(&t);
            }
        }
        if replace && !self.search.text().is_empty() {
            self.replace.grab_focus();
        } else {
            self.search.grab_focus();
        }
        self.update_ribbon();
    }
    fn find_next(&self, replace: bool) {
        if self.pdf().is_some() {
            return self.pdf_run(Cmd::FindNext);
        }
        let needle = self.search.text();
        if needle.is_empty() {
            return;
        }
        let e = self.editor.borrow().clone();
        let value = self.replace.text();
        if !e.find(&needle, replace.then_some(value.as_str())) {
            self.flash("No matches found.");
        }
    }
    // ----- files ------------------------------------------------------------

    fn open_dialog(self: &Rc<Self>) {
        #[allow(deprecated)]
        let d = gtk::FileChooserNative::new(
            Some("Open"),
            Some(&self.window),
            gtk::FileChooserAction::Open,
            Some("_Open"),
            Some("_Cancel"),
        );
        let all = gtk::FileFilter::new();
        all.set_name(Some("Documents (*.docx, *.odt, *.rtf, *.txt, *.pdf, OneNote, Obsidian notes, text files)"));
        for ext in ["docx", "odt", "rtf", "txt", "pdf", "one", "onetoc2", "onepkg", "md"] {
            all.add_suffix(ext);
        }
        for mime in [
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "application/vnd.oasis.opendocument.text",
            "application/rtf",
            "text/rtf",
            "text/plain",
            "application/pdf",
            "application/onenote",
            "application/msonenote",
        ] {
            all.add_mime_type(mime);
        }
        d.add_filter(&all);
        for (ext, name) in [
            ("docx", "Word Document (*.docx)"),
            ("odt", "OpenDocument Text (*.odt)"),
            ("rtf", "Rich Text Format (*.rtf)"),
            ("txt", "Plain text (*.txt)"),
            ("pdf", "PDF document (*.pdf)"),
        ] {
            let f = gtk::FileFilter::new();
            f.set_name(Some(name));
            f.add_suffix(ext);
            d.add_filter(&f);
        }
        let onenote = gtk::FileFilter::new();
        onenote.set_name(Some("OneNote (*.one, *.onetoc2, *.onepkg)"));
        for ext in ["one", "onetoc2", "onepkg"] {
            onenote.add_suffix(ext);
        }
        d.add_filter(&onenote);
        let vault = gtk::FileFilter::new();
        vault.set_name(Some("Obsidian vault note (*.md)"));
        vault.add_suffix("md");
        d.add_filter(&vault);
        let any = gtk::FileFilter::new();
        any.set_name(Some("All files"));
        any.add_pattern("*");
        d.add_filter(&any);
        d.set_filter(&all);
        // Start in the folder of the current or most recent document, or in
        // the Documents folder.
        let folder = self
            .path
            .borrow()
            .as_ref()
            .or(self.recent.borrow().paths.first())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .filter(|p| p.is_dir())
            .or_else(|| glib::user_special_dir(glib::UserDirectory::Documents).filter(|p| p.is_dir()))
            .unwrap_or_else(glib::home_dir);
        let _ = d.set_current_folder(Some(&gio::File::for_path(folder)));
        let me = Rc::downgrade(self);
        show_chooser(d, move |d, r| {
            if r == gtk::ResponseType::Accept {
                if let (Some(app), Some(file)) = (me.upgrade(), d.file()) {
                    match file.path() {
                        Some(path) => app.request(Action::Open(path)),
                        None => app.message(&format!(
                            "Wordpad++ opens files on this computer and on mounted drives. Copy {} to a local folder first.",
                            file.uri()
                        )),
                    }
                }
            }
        });
    }
    fn save_dialog(
        self: &Rc<Self>,
        pdf: bool,
        format: Option<String>,
        done: impl Fn(PathBuf) + 'static,
    ) {
        let done = Rc::new(done);
        let me = Rc::downgrade(self);
        #[allow(deprecated)]
        let d = gtk::FileChooserNative::new(
            Some(if pdf { "Export PDF" } else { "Save as" }),
            Some(&self.window),
            gtk::FileChooserAction::Save,
            Some(if pdf { "_Export" } else { "_Save" }),
            Some("_Cancel"),
        );
        let current = self.path.borrow().clone();
        // A recovered copy suggests the name of the file it came from.
        let named = current.clone().or_else(|| self.autosave.recovered.borrow().clone());
        let stem = self.save_name();
        // Any document can also be saved as OneNote files, a Markdown file as
        // another, and a recovered vault as a vault.
        let open_vault = self.vault.borrow().is_some();
        let own = self.own_format().filter(|_| !open_vault);
        let notebook = !pdf && self.in_notebook();
        let formats: Vec<(&'static str, &'static str)> =
            FORMATS.iter().chain(&crate::onenote_write::NOTEBOOK_FORMATS).copied().filter(|f| crate::obsidian::not_saved_as(f.0, own).is_none()).collect();
        let current_ext = current
            .as_deref()
            .map(|p| {
                if let Some(own) = own {
                    own.into()
                } else if open_vault {
                    "onetoc2".into()
                } else if let Some(kind) = crate::onenote::format(p).filter(|_| notebook) {
                    kind.into()
                } else {
                    self.format_of(p)
                }
            })
            .or_else(|| own.map(str::to_owned))
            .filter(|e| formats.iter().any(|f| f.0 == e));
        // A notebook not yet saved (a recovered one) is saved as OneNote.
        let ext = format
            .clone()
            .or(current_ext)
            .unwrap_or_else(|| if notebook { "one".into() } else { "odt".into() });
        let mut filters = vec![];
        if pdf {
            let f = gtk::FileFilter::new();
            f.set_name(Some("PDF document (*.pdf)"));
            f.add_suffix("pdf");
            d.add_filter(&f);
            filters.push(("pdf", f));
        } else {
            for &(e, name) in &formats {
                let f = gtk::FileFilter::new();
                f.set_name(Some(name));
                if e == "vault" {
                    f.add_pattern("*");
                } else {
                    f.add_suffix(e);
                }
                d.add_filter(&f);
                if e == ext {
                    d.set_filter(&f);
                }
                filters.push((e, f));
            }
        }
        d.set_current_name(&if ext == "vault" {
            stem.clone()
        } else {
            format!("{stem}.{}", if pdf { "pdf" } else { &ext })
        });
        if let Some(dir) = named.as_ref().and_then(|p| p.parent()).filter(|d| d.is_dir()) {
            let _ = d.set_current_folder(Some(&gio::File::for_path(dir)));
        }
        show_chooser(d, move |d, r| {
            if r == gtk::ResponseType::Accept {
                if let Some(mut path) = d.file().and_then(|f| f.path()) {
                    let picked = path.clone();
                    let chosen = d
                        .filter()
                        .and_then(|f| filters.iter().find(|(_, g)| *g == f).map(|v| v.0))
                        .unwrap_or(if pdf { "pdf" } else { "odt" });
                    let known = ["odt", "docx", "rtf", "txt", "md", "pdf", "one", "onetoc2", "onepkg"];
                    // A typed extension wins over the chosen vault.
                    if chosen == "vault" && !known.contains(&extension(&path).as_str()) {
                        // A vault is a folder: mark the choice for save_to.
                        let mut name = path.into_os_string();
                        name.push(".vault");
                        path = PathBuf::from(name);
                    } else if !known.contains(&extension(&path).as_str())
                        || (pdf && extension(&path) != "pdf")
                    {
                        let mut name = path.file_name().unwrap_or_default().to_os_string();
                        name.push(format!(".{chosen}"));
                        path.set_file_name(name);
                    }
                    let Some(app) = me.upgrade() else { return };
                    if let Some(why) = crate::obsidian::not_saved_as(&extension(&path), own) {
                        return app.message(why);
                    }
                    // The chooser asked about the name as it was typed, not
                    // about the file it became here.
                    if path == picked || !path.is_file() {
                        return done(path);
                    }
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let done = done.clone();
                    dialogs::ask(
                        app.window.upcast_ref(),
                        &format!("Replace {name}?"),
                        Some("A file with this name already exists in the folder. Replacing it overwrites what it holds."),
                        &["Replace", "Cancel"],
                        1,
                        move |r| {
                            if r == Some(0) {
                                done(path.clone())
                            }
                        },
                    );
                }
            }
        });
    }

    fn launch(
        self: &Rc<Self>,
        path: PathBuf,
        task: Task,
        data: Option<Content>,
        source: Option<Arc<preserve::Source>>,
    ) {
        self.busy.set(Some(match task {
            Task::Read(_) | Task::ReadVersion { .. } => "Opening…",
            Task::Pdf => "Exporting…",
            Task::Write(_) => "Saving…",
        }));
        self.editor.borrow().view.set_sensitive(false);
        self.update_status();
        self.update_ribbon();
        let target = path.clone();
        let ext = self.format_of(&path);
        let password = match &task {
            Task::Read(password) | Task::ReadVersion { password, .. } => password.clone(),
            _ => self.password.borrow().clone(),
        };
        // The document as it was when it was opened or last saved, when it is
        // saved to its own file.
        let own = matches!(task, Task::Write(_)) && self.path.borrow().as_ref().is_some_and(|p| crate::files::is_same(p, &path));
        let was = own.then(|| self.autosave.stamp.get()).unwrap_or_default();
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let file = path.clone();
            let reads = matches!(task, Task::Read(_));
            let result = gio::spawn_blocking(move || -> Result<(Outcome, autosave::Stamp, Option<u64>)> {
                let files = reads.then(|| crate::watch::survey(&file).0);
                let before = autosave::stamp(Some(&file));
                let work = move || match data {
                    None => super::open::open_any(&target, password.as_ref()).map(|o| match o {
                        super::open::Opened::File(c, b, k) => Outcome::Open(c, b, k),
                        super::open::Opened::Notebook(pages) => Outcome::Notebook(pages),
                        super::open::Opened::Vault(vault) => Outcome::Vault(vault),
                    }),
                    Some(content) => {
                        if autosave::changed_since(&target, was) {
                            return Ok(Outcome::Changed(content, source));
                        }
                        if let (Some(source), Content::Document(doc)) = (source, &content) {
                            if source.ext == ext {
                                let Some(bytes) = source.save(doc) else {
                                    return Ok(Outcome::ConfirmRebuild(content));
                                };
                                let mut saved = crate::files::write_package(&target, &ext, &bytes, password.as_ref(), was)?;
                                if let Some(trouble) = crate::history::record_save(&target, password.as_ref()) {
                                    saved.trouble = Some(trouble);
                                }
                                return Ok(Outcome::Saved { preserved: true, saved });
                            }
                        }
                        let mut saved = crate::files::save_over(&target, &ext, content, password.as_ref(), was)?;
                        if let Some(trouble) = crate::history::record_save(&target, password.as_ref()) {
                            saved.trouble = Some(trouble);
                        }
                        Ok(Outcome::Saved { preserved: false, saved })
                    }
                };
                let done = work()?;
                let now = if let Outcome::Saved { saved, .. } = &done { saved.stamp } else { before };
                Ok((done, now, files))
            })
            .await
            .unwrap_or_else(|_| Err("The conversion stopped unexpectedly.".into()));
            if let Some(app) = me.upgrade() {
                app.finish(path, task, result);
            }
        });
    }
    /// `result` has with it what the document's file was when it was read, or
    /// is now that it is saved, and what stands for its files.
    fn finish(self: &Rc<Self>, path: PathBuf, task: Task, result: Result<(Outcome, autosave::Stamp, Option<u64>)>) {
        let (result, stamp, files) = match result {
            Ok((done, stamp, files)) => (Ok(done), stamp, files),
            Err(err) => (Err(err), Default::default(), None),
        };
        self.busy.set(None);
        let quiet = self.quiet.replace(false);
        self.editor.borrow().view.set_sensitive(true);
        let mut then = None;
        match result {
            Err(err) if err == crypt::LOCKED || err == crypt::WRONG => {
                // Ask for the password and try again, until it is canceled.
                let me = Rc::downgrade(self);
                let name = path.clone();
                let again = move |task: Task| {
                    if let Some(app) = me.upgrade() {
                        app.launch(path, task, None, None);
                    }
                };
                match task {
                    Task::Read(_) => {
                        self.unlock_password(&name, &err, move |p| again(Task::Read(Some(p))));
                    }
                    Task::ReadVersion { doc, version, password } => {
                        // The document's own password was tried first.
                        let first = password == *self.password.borrow();
                        self.unlock_password(&doc.clone(), if first { crypt::LOCKED } else { &err }, move |p| {
                            again(Task::ReadVersion { doc, version, password: Some(p) })
                        });
                    }
                    _ => {}
                }
            }
            Err(err) => self.message(&err),
            Ok(Outcome::Open(content, bytes, kind)) => {
                let before = self.editor.borrow().view.clone();
                let password = match task {
                    Task::ReadVersion { doc, version, password } => {
                        self.install_version(doc, version, content, bytes, kind);
                        password
                    }
                    Task::Read(password) => {
                        self.kind.replace(kind);
                        self.install(Some(path), content, bytes);
                        if self.editor.borrow().view != before {
                            self.autosave.stamp.set(stamp);
                        }
                        password
                    }
                    _ => None,
                };
                if self.editor.borrow().view != before {
                    let unchecked = password.is_some() && self.path.borrow().as_deref().is_some_and(crypt::unchecked);
                    self.password.replace(password);
                    if unchecked {
                        self.message(crypt::UNCHECKED);
                    }
                }
            }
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
                    self.kind.replace("vault".into());
                    self.partial.set(v.left_out.is_some());
                    if let Some(left_out) = v.left_out {
                        self.message(&left_out);
                    }
                }
            }
            Ok(Outcome::ConfirmRebuild(_) | Outcome::Changed(..)) if quiet && matches!(task, Task::Write(Some(_))) => {
                // Saving would simplify the document, or replace what another
                // program wrote: keep the recovery copy.
                if let Task::Write(Some(action)) = task {
                    self.stash_changes(action);
                }
                return;
            }
            Ok(Outcome::ConfirmRebuild(content)) => {
                let me = Rc::downgrade(self);
                let content = RefCell::new(Some(content));
                let task = RefCell::new(Some(task));
                dialogs::ask(
                    self.window.upcast_ref(),
                    "Save a simplified document?",
                    Some("These changes require rebuilding the document. Advanced layout, images, embedded objects, comments, and other unsupported content may be lost. Choose No to cancel and use Save As to keep the original."),
                    &["Yes", "No"],
                    1,
                    move |r| {
                        if let (Some(app), Some(0)) = (me.upgrade(), r) {
                            if let (Some(c), Some(t)) = (content.take(), task.take()) {
                                app.launch(path.clone(), t, Some(c), None);
                            }
                        }
                    },
                );
                self.update();
                return;
            }
            Ok(Outcome::Changed(content, source)) => {
                let (what, ask) = autosave::ask_about(&path);
                let replace = if path.exists() { "Replace" } else { "Save" };
                let me = Rc::downgrade(self);
                let rest = RefCell::new(Some((content, source, task)));
                dialogs::ask(
                    self.window.upcast_ref(),
                    &what,
                    Some(&format!("{ask} To save it elsewhere, choose Cancel and use Save as.").replace('>', "→")),
                    &[replace, "Cancel"],
                    1,
                    move |r| {
                        if let (Some(app), Some(0), Some((content, source, task))) = (me.upgrade(), r, rest.take()) {
                            app.autosave.stamp.set(autosave::stamp(Some(&path)));
                            app.launch(path.clone(), task, Some(content), source);
                        }
                    },
                );
                self.update();
                return;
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
                            self.message(trouble);
                        }
                        return self.launch(path, Task::Read(password), None, None);
                    }
                }
            }
            Ok(Outcome::Saved { preserved, saved }) => match task {
                Task::Write(action) => {
                    self.recent.borrow_mut().remember(&path);
                    self.reset_draft(Some(&path));
                    self.autosave.stamp.set(stamp);
                    let kind = self.format_of(&path);
                    // What it loses now was agreed to, and isn't asked again.
                    self.text_only.replace(if kind == "txt" { self.text_losses() } else { vec![] });
                    self.kind.replace(kind);
                    self.path.replace(Some(path));
                    self.version.take();
                    if preserved {
                        self.flash("Saved with original layout");
                    } else {
                        self.source.take();
                    }
                    if let Some(trouble) = saved.trouble {
                        self.flash(trouble);
                    }
                    self.set_clean();
                    then = action;
                }
                Task::Pdf if self.password.borrow().is_some() => self.flash("PDF exported, encrypted"),
                Task::Pdf => self.flash("PDF exported"),
                Task::Read(_) | Task::ReadVersion { .. } => {}
            },
        }
        self.watch.restart(files);
        self.focus();
        self.update();
        if let Some(action) = then {
            self.perform(action);
        }
    }
    pub fn unlock_password(self: &Rc<Self>, path: &Path, why: &str, open: impl FnOnce(Password) + 'static) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        dialogs::password(self.window.upcast_ref(), false, &format!("{name}\n{why}"), move |p| {
            if let Some(p) = p {
                open(p)
            }
        });
    }
    /// File → Encryption: asks for a password, or takes it off again. The
    /// file changes with the next save.
    fn toggle_encryption(self: &Rc<Self>) {
        if let Some(p) = self.pdf() {
            p.commit();
            return self.toggle_pdf_encryption(&p, crate::pdf::view::OWNER);
        }
        if self.password.take().is_some() {
            return self.encryption_changed("Encryption is off. The next save has no password.");
        }
        if self.own_format().is_some() {
            return self.message("Obsidian vaults and Markdown files can't be encrypted. Use Save as to save it in another format first, such as DOCX, and encrypt that.");
        }
        let kind = self.path.borrow().as_deref().filter(|_| !self.in_notebook()).map(|p| self.format_of(p)).filter(|e| !crypt::supports(e));
        let about = match &kind {
            Some(ext) => format!("{}\n\n{}", crypt::refusal(ext), crypt::FORGET),
            None => crypt::FORGET.into(),
        };
        let me = Rc::downgrade(self);
        dialogs::password(self.window.upcast_ref(), true, &about, move |p| {
            if let (Some(app), Some(p)) = (me.upgrade(), p) {
                app.password.replace(Some(p));
                app.encryption_changed("Encryption is on. Save to encrypt the file.");
            }
        });
    }
    /// The same for a PDF, which can have an owner's password of its own.
    /// `why` is what to say when asking for that.
    fn toggle_pdf_encryption(self: &Rc<Self>, p: &Rc<super::pdf_view::Pane>, why: &str) {
        let (owned, locked, path) = (p.view.borrow().owned(), p.view.borrow().locked(), p.view.borrow().path.clone());
        let me = Rc::downgrade(self);
        let pane = Rc::downgrade(p);
        if !owned {
            return self.unlock_password(&path, why, move |password| {
                let (Some(app), Some(p)) = (me.upgrade(), pane.upgrade()) else { return };
                let done = p.view.borrow_mut().own(&password);
                app.toggle_pdf_encryption(&p, done.err().as_deref().unwrap_or_default());
            });
        }
        if locked {
            return self.lock_pdf(p, None);
        }
        dialogs::password(self.window.upcast_ref(), true, crypt::FORGET, move |password| {
            if let (Some(app), Some(p), Some(password)) = (me.upgrade(), pane.upgrade(), password) {
                app.lock_pdf(&p, Some(password));
            }
        });
    }
    fn lock_pdf(self: &Rc<Self>, p: &Rc<super::pdf_view::Pane>, password: Option<Password>) {
        let done = p.view.borrow_mut().lock(password.as_ref());
        if let Err(e) = done {
            return self.message(&e);
        }
        p.refresh();
        self.flash(if password.is_some() { "Encryption is on. Save to encrypt the file." } else { "Encryption is off. The next save has no password." });
    }
    /// File → Sync: sets it up the first time, and then turns it on and off.
    fn toggle_sync(self: &Rc<Self>) {
        use crate::sync::{self, Status};
        match sync::status() {
            Some(Status::New) => return self.sync_window(),
            Some(Status::On) => sync::turn(false),
            Some(Status::Off) => sync::turn(true),
            Some(Status::Unavailable(_, why)) => self.message(&why),
            Some(Status::Stopped) => {
                let me = self.weak();
                dialogs::ask(self.window.upcast_ref(), sync::START, None, &["Start", "Cancel"], 0, move |r| {
                    if let (Some(app), Some(0)) = (me.upgrade(), r) {
                        sync::start();
                        app.watch_sync();
                    }
                });
            }
            None => {}
        }
        self.watch_sync();
    }
    /// Shows what others changed in the open document, unless the user is in
    /// the middle of something: then the next time.
    fn look_at_disk(self: &Rc<Self>) {
        use super::open::{open_any, Opened};
        use crate::watch::{self, Found};
        let Some(path) = self.path.borrow().clone() else { return };
        let modal = gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Window>().ok())
            .any(|w| w.is_visible() && w.is_modal() && w.transient_for().as_ref() == Some(self.window.upcast_ref()));
        if self.busy.get().is_some() || modal || self.inking() || self.dragging() {
            return;
        }
        let open = watch::Open { path: path.clone(), stamp: self.autosave.stamp.get(), password: self.password.borrow().clone() };
        let Some((found, said)) = self.watch.look(open, open_any) else { return };
        let news = match found {
            Found::Changed(Opened::File(content, bytes, kind), stamp) if !self.in_notebook() => {
                let said = said.join(" ");
                let what = if self.dirty() || self.version.borrow().is_some() {
                    watch::BOTH
                } else {
                    self.refresh_document(path, content, bytes, kind, stamp);
                    watch::UPDATED
                };
                Some(if said.is_empty() { what.into() } else { said })
            }
            Found::Changed(Opened::Notebook(sections), _) if self.in_notebook() && self.vault.borrow().is_none() => {
                let (pages, both) = self.refresh_notebook(sections, None);
                if pages == 0 && both.is_empty() {
                    self.watch.has_all();
                }
                watch::news(pages, &both, &said)
            }
            Found::Changed(Opened::Vault(v), _) if self.vault.borrow().is_some() => {
                self.partial.set(v.left_out.is_some());
                let (pages, both) = self.refresh_notebook(v.sections, Some(v.notes));
                watch::news(pages, &both, &said)
            }
            // Not changed, or another kind of file now.
            found => found.plainly(&said).unwrap_or(Some(watch::BOTH.into())),
        };
        if let Some(news) = news {
            self.flash_for(&news.replace('>', "→"), 8);
        }
    }
    /// Whether a mouse button is held in the window.
    fn dragging(&self) -> bool {
        let Some(surface) = self.window.surface() else { return false };
        let pointer = surface.display().default_seat().and_then(|s| s.pointer());
        pointer.and_then(|p| surface.device_position(&p)).is_some_and(|(_, _, m)| m.contains(gdk::ModifierType::BUTTON1_MASK))
    }
    /// Goes to a place in the text, and scrolls to where it was.
    fn go_back_to(&self, e: &Editor, selection: (i32, i32), scroll: f64) {
        e.select(selection.0, selection.1);
        let holder = self.holder.clone();
        let view = e.view.clone();
        // The new text has no height until it is laid out, and going to the
        // selection scrolls once it has.
        let mut tries = 0;
        glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
            tries += 1;
            if holder.child().as_ref() != Some(view.upcast_ref()) {
                return glib::ControlFlow::Break;
            }
            let v = holder.vadjustment();
            v.set_value(scroll);
            if tries >= 8 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }
    /// Shows the document as its file has it now, at the same place.
    fn refresh_document(self: &Rc<Self>, path: PathBuf, content: Content, bytes: Option<Vec<u8>>, kind: String, stamp: autosave::Stamp) {
        let before = self.editor.borrow().clone();
        let (selection, scroll) = (before.selection(), self.holder.vadjustment().value());
        let (password, finding) = (self.password.borrow().clone(), self.find_bar.reveals_child());
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window).filter(|w| *w != before.view);
        self.kind.replace(kind);
        self.install(Some(path), content, bytes);
        let e = self.editor.borrow().clone();
        if e.view == before.view {
            return;
        }
        self.password.replace(password);
        self.autosave.stamp.set(stamp);
        self.find_bar.set_reveal_child(finding);
        self.go_back_to(&e, selection, scroll);
        if let Some(w) = focus {
            w.grab_focus();
        }
        self.update();
    }
    /// Shows the notebook as its files have it now. What has changes here
    /// stays. Returns how many pages changed, and the titles of those that
    /// have changes here too.
    fn refresh_notebook(self: &Rc<Self>, sections: Vec<crate::onenote::Section>, notes: Option<Vec<Vec<crate::obsidian::Note>>>) -> (usize, Vec<String>) {
        let Some((fresh, _)) = book::open::<Editor, ()>(sections, notes, (0, 0)) else { return (0, vec![]) };
        let before = self.editor.borrow().clone();
        let (selection, scroll) = (before.selection(), self.holder.vadjustment().value());
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window).filter(|w| *w != before.view);
        // The editors tell the window when they change, which looks at the
        // notebook: they are only read while it is changed.
        let done = {
            let mut list = self.notebook.borrow_mut();
            book::refresh(&mut list, fresh, self.section.get())
        };
        self.section.set(done.section);
        let page = self.notebook.borrow().get(done.section).map_or(0, |s| s.current);
        if let Some(e) = self.page_editor(done.section, page) {
            if e.view != before.view {
                self.attach(e.clone());
                self.go_back_to(&e, selection, scroll);
                if let Some(w) = focus {
                    w.grab_focus();
                }
            }
        }
        self.autosave.stamp.set(autosave::stamp(self.path.borrow().as_deref()));
        self.build_tabs();
        self.build_pages();
        self.show_bars();
        self.update();
        (done.changed, done.both)
    }
    fn sync_window(self: &Rc<Self>) {
        let me = self.weak();
        dialogs::sync(self.window.upcast_ref(), move || {
            if let Some(app) = me.upgrade() {
                app.watch_sync();
            }
        });
    }
    fn open_ditto(&self) {
        if let Some(folder) = crate::sync::shown().folder {
            let uri = gio::File::for_path(&folder).uri();
            if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>) {
                self.message(&format!("{}\n\n{}", folder.display(), e.message()));
            }
        }
    }
    /// Tells about a computer that connects while the user works.
    fn watch_sync(self: &Rc<Self>) {
        if !crate::sync::active() || self.sync_watch.replace(true) {
            return;
        }
        let me = self.weak();
        glib::timeout_add_seconds_local(1, move || {
            let Some(app) = me.upgrade() else { return glib::ControlFlow::Break };
            if let Some(news) = crate::sync::news() {
                app.flash(&news);
            }
            if crate::sync::ready() {
                app.sync_window();
            }
            if crate::sync::active() {
                return glib::ControlFlow::Continue;
            }
            app.sync_watch.set(false);
            glib::ControlFlow::Break
        });
    }
    fn encryption_changed(self: &Rc<Self>, note: &str) {
        self.rekeyed.set(true);
        self.editor.borrow().set_dirty(true);
        self.schedule_draft();
        self.flash(note);
        self.update();
    }
    /// Shows an earlier version in place of the document at `doc`, as
    /// unsaved changes: saving puts that version back (and is itself kept as
    /// a version).
    fn install_version(
        self: &Rc<Self>,
        doc: PathBuf,
        version: crate::history::Version,
        data: Content,
        bytes: Option<Vec<u8>>,
        kind: String,
    ) {
        // The document keeps its own format: an auto save version of a .log
        // file may be RTF, but saving writes the .log as text again.
        let ext = extension(&doc);
        let same = version.ext == ext;
        let kind = if same {
            kind
        } else if super::open::known(&ext) {
            ext
        } else {
            "txt".into()
        };
        let before = self.editor.borrow().view.clone();
        self.kind.replace(kind);
        self.install(Some(doc), data, bytes.filter(|_| same));
        if self.editor.borrow().view == before {
            return;
        }
        self.editor.borrow().set_dirty(true);
        self.version.replace(Some(crate::history::title_date(&version)));
        self.update();
    }
    fn install(self: &Rc<Self>, path: Option<PathBuf>, data: Content, bytes: Option<Vec<u8>>) {
        let e = match Editor::new(data) {
            Ok(e) => e,
            Err(err) => return self.message(&err),
        };
        self.version.take();
        self.password.take();
        self.leave_notebook();
        self.attach(e.clone());
        self.find_bar.set_reveal_child(false);
        self.note.borrow_mut().clear();
        if e.has_layout() {
            self.flash("Use File → Print → Page preview to see the page layout.");
        }
        self.source.replace(bytes.map(|bytes| {
            let ext = self.kind.borrow().clone();
            Arc::new(preserve::Source {
                ext,
                bytes,
                baseline: Some(e.document()),
            })
        }));
        if let Some(p) = &path {
            self.recent.borrow_mut().remember(p);
        }
        self.reset_draft(path.as_deref());
        self.text_only.take();
        self.path.replace(path);
        self.update();
    }
    /// The format a file is saved in. The open file keeps the one it was read
    /// as, also where its name says another. A new file gets the one that its
    /// extension says, if the editor knows that, or else plain text.
    fn format_of(&self, path: &Path) -> String {
        let e = extension(path);
        if self.path.borrow().as_deref() == Some(path) && !self.kind.borrow().is_empty() {
            self.kind.borrow().clone()
        } else if super::open::known(&e) || e == "pdf" {
            e
        } else {
            "txt".into()
        }
    }
    /// What the document has that a text file can't have.
    fn text_losses(&self) -> Vec<u64> {
        let e = self.editor.borrow();
        if e.text_loses() { crate::layout::losses(&e.document()) } else { vec![] }
    }
    /// Whether saving it as text loses something that wasn't agreed to.
    fn text_loses_more(&self) -> bool {
        let now = self.text_losses();
        crate::layout::loses_more(&self.text_only.borrow(), &now) || now.is_empty() && self.editor.borrow().text_loses()
    }
    fn capture(&self, ext: &str) -> Result<Content> {
        let sections = self.notebook.borrow();
        if sections.is_empty() {
            return self.editor.borrow().export_for(ext);
        }
        // A OneNote notebook is saved as one document, a page per page.
        let docs: Vec<_> = sections
            .iter()
            .flat_map(|s| &s.pages)
            .map(|p| {
                p.editor
                    .as_ref()
                    .map(Editor::document)
                    .unwrap_or_else(|| p.blocks.clone())
            })
            .collect();
        Ok(crate::edit::content_for(crate::onenote::combine(&docs), ext))
    }
    /// Unsaved changes in the document, or in any OneNote page.
    fn dirty(&self) -> bool {
        self.editor.borrow().dirty()
            || self.renamed.get()
            || self
                .notebook
                .borrow()
                .iter()
                .flat_map(|s| &s.pages)
                .any(book::NotePage::changed)
    }
    /// Whether there is something to keep: unsaved changes, besides earlier
    /// versions of pages that are only looked at.
    fn has_edits(&self) -> bool {
        self.renamed.get() || self.editor.borrow().dirty() || book::has_edits(&self.notebook.borrow())
    }
    /// "vault" or "md" for an Obsidian vault or a Markdown file, or a
    /// recovered copy of one. They can be saved in any format, but nothing
    /// else can be saved as one.
    fn own_format(&self) -> Option<&'static str> {
        if self.vault.borrow().is_some() {
            return Some("vault");
        }
        let path = self.path.borrow().clone().or_else(|| self.autosave.recovered.borrow().clone());
        path.as_deref().and_then(crate::obsidian::own_format)
    }
    fn set_clean(&self) {
        for p in self.notebook.borrow().iter().flat_map(|s| &s.pages) {
            p.set_unchanged();
        }
        self.editor.borrow().set_dirty(false);
        self.renamed.set(false);
        self.rekeyed.set(false);
    }

    // ----- Saving notebooks ---------------------------------------------------

    /// The notebook's sections with each page as it is now.
    /// The name to save the document under, without an extension. A
    /// recovered copy is named after the file it came from.
    fn save_name(&self) -> String {
        book::save_name(self.path.borrow().as_deref(), self.autosave.recovered.borrow().as_deref())
    }
    /// The notebook's sections as they are now. An ordinary document is one
    /// section with one page, both named after the document.
    fn capture_sections(&self) -> Result<Vec<crate::onenote::Section>> {
        if !self.in_notebook() {
            let name = self.save_name();
            return Ok(crate::onenote::one_page(&name, &name, self.editor.borrow().document()));
        }
        book::capture(&self.notebook.borrow(), |_, e| Ok(e.document()))
    }
    /// Writes the vault's changed notes back to their files, then goes on
    /// with `after`. Asks before it replaces a note another program has
    /// changed.
    fn save_vault_notes(self: &Rc<Self>, after: Option<Action>) {
        let changed = book::notes_changed_elsewhere(&self.notebook.borrow());
        if changed.is_empty() {
            if self.write_vault_notes() {
                if let Some(a) = after {
                    self.perform(a);
                }
            }
            return;
        }
        let names: Vec<String> = changed.iter().take(5).map(|p| p.display().to_string()).collect();
        let more = if changed.len() > 5 { format!("\nand {} more", changed.len() - 5) } else { String::new() };
        let me = Rc::downgrade(self);
        let after = RefCell::new(after);
        dialogs::ask(
            self.window.upcast_ref(),
            "Another program has changed, moved or deleted these notes",
            Some(&format!("{}{more}\n\nWrite yours there? A copy of any other version goes to the History folder.", names.join("\n"))),
            &["Replace", "Cancel"],
            1,
            move |r| {
                let (Some(app), Some(0)) = (me.upgrade(), r) else { return };
                if !book::accept_changed_notes(&mut app.notebook.borrow_mut()) {
                    return app.message("The other version could not be copied to the History folder, so nothing was saved.");
                }
                if app.write_vault_notes() {
                    if let Some(a) = after.take() {
                        app.perform(a);
                    }
                }
            },
        );
    }
    fn write_vault_notes(self: &Rc<Self>) -> bool {
        let Some(root) = self.vault.borrow().clone() else { return false };
        let done = book::write_notes(&mut self.notebook.borrow_mut(), &root, |_, e| Ok(e.document()));
        book::notes_written(&self.notebook.borrow());
        let said = match done {
            Ok(said) => said,
            Err(err) => {
                self.message(&err);
                return false;
            }
        };
        self.renamed.set(false);
        self.reset_draft(Some(&root));
        self.flash(&format!("{said}."));
        // A title typed on its page is the tab's name now.
        self.build_pages();
        self.update();
        true
    }
    /// Saves the notebook as OneNote files or an Obsidian vault.
    fn save_notebook_to(self: &Rc<Self>, path: PathBuf, after: Option<Action>) {
        let ext = extension(&path);
        let sections = match self.capture_sections() {
            Ok(s) => s,
            Err(e) => return self.message(&e),
        };
        let left_out = if ext == "vault" { crate::obsidian::objects_left_out(&sections) } else { 0 };
        if left_out > 0 {
            let what = if left_out == 1 { "An embedded object".into() } else { format!("{left_out} embedded objects") };
            let me = Rc::downgrade(self);
            let rest = RefCell::new(Some((path, sections, after)));
            dialogs::ask(
                self.window.upcast_ref(),
                "Save the vault without its embedded objects?",
                Some(&format!("{what} can't be saved in a vault and will be left out: a vault holds files, and these belong to another program.")),
                &["Save", "Cancel"],
                1,
                move |r| {
                    if let (Some(app), Some(0), Some((path, sections, after))) = (me.upgrade(), r, rest.take()) {
                        app.write_notebook_to(path, sections, after);
                    }
                },
            );
            return;
        }
        self.write_notebook_to(path, sections, after);
    }
    fn write_notebook_to(self: &Rc<Self>, path: PathBuf, sections: Vec<crate::onenote::Section>, after: Option<Action>) {
        let ext = extension(&path);
        // One page made into a notebook, or a vault into OneNote files, which
        // its notes don't belong to.
        let document = !self.in_notebook() || self.vault.borrow().is_some();
        let target = if ext == "vault" { path.with_extension("") } else { path.clone() };
        // A recovered copy goes on from the file it was made from.
        let from = self.path.borrow().clone().or_else(|| self.autosave.recovered.borrow().clone()).filter(|_| !document);
        let opened = match crate::onenote_write::save_copy(&target, &ext, &sections, from.as_deref(), self.password.borrow().as_ref()) {
            Ok(opened) => opened,
            Err(e) => return self.message(&e),
        };
        self.vault.replace(None);
        book::saved_as(&mut self.notebook.borrow_mut(), &opened, self.password.borrow().as_ref());
        if (ext == "vault" || document) && after.is_none() {
            // Open the new vault, so its notes save where they now are, or
            // the document's new notebook, with its tabs.
            self.set_clean();
            self.recent.borrow_mut().remember(&opened);
            let password = self.password.borrow().clone();
            return self.launch(opened, Task::Read(password), None, None);
        }
        self.notebook_saved(opened, after);
    }
    fn notebook_saved(self: &Rc<Self>, path: PathBuf, after: Option<Action>) {
        self.set_clean();
        self.recent.borrow_mut().remember(&path);
        self.kind.replace(crate::onenote::format(&path).unwrap_or("one").into());
        self.reset_draft(Some(&path));
        self.path.replace(Some(path));
        self.flash("Saved.");
        self.update();
        if let Some(a) = after {
            self.perform(a);
        }
    }
    /// Saves a OneNote notebook to the files it was opened from: `asked`
    /// when that is what the user chose, which also puts back the earlier
    /// versions of pages that are shown.
    fn save_notebook_here(&self, path: &Path, asked: bool) -> std::result::Result<(), NotSaved> {
        let now = self.capture_sections()?;
        book::save_in_place(&mut self.notebook.borrow_mut(), now, path, self.password.borrow().as_ref(), self.rekeyed.get(), asked)
    }

    /// Saves it, and asks before a page takes the place of what another
    /// window or program wrote.
    fn save_notebook_asking(self: &Rc<Self>, path: PathBuf, after: Option<Action>) {
        let quiet = self.quiet.get();
        match (self.save_notebook_here(&path, !quiet), after) {
            (Ok(()), after) => self.notebook_saved(path, after),
            // Auto save doesn't ask. Its recovery copy has the changes, and
            // the file stays as another window or program left it.
            (Err(_), Some(action)) if quiet => self.stash_changes(action),
            (Err(NotSaved::Changed(pages)), after) => {
                let me = Rc::downgrade(self);
                let why = NotSaved::Changed(pages.clone()).to_string();
                let (title, ask) = crate::onenote_write::ask_about(&pages);
                let rest = RefCell::new(Some((path, after)));
                dialogs::ask(
                    self.window.upcast_ref(),
                    title,
                    Some(&format!("{why} {} To leave the file as it is, choose Cancel. Save as keeps yours in another file.", ask.replace(" > ", " → "))),
                    &["Save", "Cancel"],
                    1,
                    move |r| {
                        if let (Some(app), Some(0), Some((path, after))) = (me.upgrade(), r, rest.take()) {
                            book::accept_changed_pages(&mut app.notebook.borrow_mut(), &pages);
                            app.save_notebook_asking(path, after);
                        }
                    },
                );
            }
            (Err(err), _) => self.message(&err.to_string()),
        }
    }

    // ----- OneNote notebooks -------------------------------------------------

    fn in_notebook(&self) -> bool {
        !self.notebook.borrow().is_empty()
    }
    /// Shows a notebook's sections and pages. `notes` are the vault files of
    /// an Obsidian vault's pages; `focus` is the section and page to show.
    fn install_notebook(
        self: &Rc<Self>,
        path: Option<PathBuf>,
        sections: Vec<crate::onenote::Section>,
        notes: Option<Vec<Vec<crate::obsidian::Note>>>,
        focus: (usize, usize),
    ) {
        self.version.take();
        self.password.take();
        let Some((mut list, focus)) = book::open(sections, notes, focus) else { return };
        let first = &mut list[focus.0].pages[focus.1];
        let e = match Editor::notebook_page(first.blocks.clone()) {
            Ok(e) => e,
            Err(err) => return self.message(&err),
        };
        first.editor = Some(e.clone());
        e.view.set_editable(!list[focus.0].closed);
        self.leave_notebook();
        let (sections, pages) = (list.len(), list.iter().map(|s| s.pages.len()).sum::<usize>());
        let first_name = list[focus.0].name.clone();
        self.notebook.replace(list);
        self.section.set(focus.0);
        self.toc_folders.replace(crate::tabs::path_keys(&first_name).into_iter().collect());
        self.attach(e);
        self.find_bar.set_reveal_child(false);
        self.note.borrow_mut().clear();
        self.source.replace(None);
        self.kind.replace("one".into());
        if let Some(p) = &path {
            self.recent.borrow_mut().remember(p);
        }
        self.reset_draft(path.as_deref());
        self.text_only.take();
        self.path.replace(path);
        self.build_tabs();
        self.build_pages();
        self.show_bars();
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        if sections > 1 || pages > 1 {
            self.flash(&format!(
                "{}, {}. Choose a tab to switch.",
                plural(sections, "section"),
                plural(pages, "page")
            ));
        }
        self.update();
    }
    fn leave_notebook(&self) {
        self.vault.replace(None);
        self.notebook.borrow_mut().clear();
        self.section.set(0);
        self.renamed.set(false);
        self.toc_open.set(false);
        self.toc_button.remove_css_class("active");
        self.toc_folders.borrow_mut().clear();
        for list in [&self.tab_row, &self.page_list] {
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
        }
        self.show_bars();
    }
    /// Shows the ruler, or the section tabs while a OneNote notebook is open,
    /// with the page tabs on the left unless View, Sidebar hides them.
    /// Show or hide the status bar to match View → Status bar.
    fn apply_status(&self) {
        self.status_bar.set_visible(self.show_status.get());
        if self.show_status.get() {
            self.toast.set_reveal_child(false);
        }
    }
    /// A shown scroll bar is always there; otherwise it comes over the page
    /// while that moves or the pointer is near. Where the desktop doesn't have
    /// such ones, it stays away.
    fn apply_scroll(&self) {
        let on = self.show_scroll.get();
        let over = gtk::Settings::default().is_none_or(|s| s.is_gtk_overlay_scrolling());
        let pdf = self.pdf().map(|p| p.scroll.clone());
        for w in [Some(&self.holder), pdf.as_ref()].into_iter().flatten() {
            w.set_overlay_scrolling(!on);
            w.set_policy(
                gtk::PolicyType::Automatic,
                if on {
                    gtk::PolicyType::Always
                } else if over {
                    gtk::PolicyType::Automatic
                } else {
                    gtk::PolicyType::External
                },
            );
        }
    }
    /// Switch the window's colors to match View → Dark mode.
    fn apply_dark(&self) {
        let on = self.dark.get();
        style::set_dark(on);
        if on {
            self.window.add_css_class("wordpad-dark");
        } else {
            self.window.remove_css_class("wordpad-dark");
        }
    }
    fn show_bars(&self) {
        let notebook = !self.notebook.borrow().is_empty();
        let tabs = notebook && self.show_tabs.get();
        let pdf = self.pdf.borrow().is_some();
        self.ruler.set_visible(!notebook && !pdf && self.show_ruler.get());
        self.tabs.set_visible(tabs);
        let side = (notebook || pdf) && self.show_pages.get();
        // With the sidebar shown, the section tabs start where the page does,
        // and the space above the sidebar holds the Table of Contents tab.
        self.toc_slot.set_visible(side && notebook);
        if side != self.sidebar.is_visible() {
            self.sidebar.set_visible(side);
            self.fit_sidebar(side);
        }
        for name in ["page-next", "page-previous"] {
            if let Some(a) = self
                .window
                .lookup_action(name)
                .and_then(|a| a.downcast::<gio::SimpleAction>().ok())
            {
                a.set_enabled(notebook || pdf);
            }
        }
    }
    /// Widens the window for the page tabs, so the page keeps its width, and
    /// narrows it again when they go. A maximized window keeps its size.
    fn fit_sidebar(&self, shown: bool) {
        let w = &self.window;
        if w.is_maximized() || w.is_fullscreen() {
            if !shown {
                self.widened.set(0);
            }
            return;
        }
        // The default size follows the window's size, borders included, so
        // it can be set back without the window creeping.
        let (mut width, mut height) = w.default_size();
        if width <= 0 || height <= 0 {
            (width, height) = (w.width(), w.height());
        }
        if width <= 0 || height <= 0 {
            return;
        }
        if shown {
            let screen = w
                .surface()
                .and_then(|s| gdk::Display::default()?.monitor_at_surface(&s))
                .map_or(i32::MAX, |m| m.geometry().width());
            let extra = SIDEBAR.min(screen.saturating_sub(width)).max(0);
            if extra > 0 {
                self.widened.set(extra);
                w.set_default_size(width + extra, height);
            }
        } else {
            let extra = self.widened.replace(0);
            if extra > 0 {
                w.set_default_size((width - extra).max(400), height);
            }
        }
    }
    /// Show names only. OneNote section colors stay in the document.
    fn build_tabs(self: &Rc<Self>) {
        // A tooltip still showing for a tab that goes would outlive it.
        while let Some(c) = self.tab_row.first_child() {
            c.set_has_tooltip(false);
            self.tab_row.remove(&c);
        }
        for (i, s) in self.notebook.borrow().iter().enumerate() {
            let content = hbox(6);
            // The tab shows the section's own name; its groups or folders
            // show with it when the pointer rests on the tab.
            let label = gtk::Label::new(Some(crate::tabs::short_name(&s.name)));
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_max_width_chars(28);
            content.append(&label);
            let b = gtk::Button::new();
            b.set_child(Some(&content));
            b.add_css_class("wordpad-tab");
            b.set_focus_on_click(false);
            b.set_tooltip_text(Some(&s.name));
            self.on_rename(&b, Renaming::Section(i), true);
            if i == self.section.get() {
                b.add_css_class("active");
            }
            let me = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(a) = me.upgrade() {
                    a.show_section(i);
                }
            });
            self.tab_row.append(&b);
        }
    }
    /// Page tabs on the left, for the current section, or the Table of
    /// Contents while it is open.
    fn build_pages(self: &Rc<Self>) {
        // A tooltip still showing for a tab that goes would outlive it.
        while let Some(c) = self.page_list.first_child() {
            c.set_has_tooltip(false);
            self.page_list.remove(&c);
        }
        if self.toc_open.get() {
            return self.build_toc();
        }
        let shown = self.section.get();
        let sections = self.notebook.borrow();
        let Some(section) = sections.get(shown) else { return };
        for (i, p) in section.pages.iter().enumerate() {
            let label = gtk::Label::new(Some(&p.title));
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_xalign(0.);
            let b = gtk::Button::new();
            b.set_child(Some(&label));
            b.add_css_class("wordpad-page-tab");
            b.set_focus_on_click(false);
            b.set_tooltip_text(Some(&p.title));
            if p.level > 1 {
                b.add_css_class("subpage");
                label.set_margin_start(14 * (p.level - 1).min(2));
            }
            if i == section.current {
                b.add_css_class("active");
            }
            let me = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(a) = me.upgrade() {
                    a.show_page(i);
                }
            });
            b.set_widget_name(&format!("page:{shown}:{i}"));
            self.on_rename(&b, Renaming::Page(shown, i), false);
            self.page_list.append(&b);
        }
    }
    /// The Table of Contents: every section and page as a tree, like a
    /// vault's folders in Obsidian. Folders open and close; a page opens.
    fn build_toc(self: &Rc<Self>) {
        let sections = self.notebook.borrow();
        let shown = (self.section.get(), sections.get(self.section.get()).map_or(0, |s| s.current));
        let input: Vec<(&str, Vec<(&str, i32)>)> = sections
            .iter()
            .map(|s| (s.name.as_str(), s.pages.iter().map(|p| (p.title.as_str(), p.level)).collect()))
            .collect();
        let rows = crate::tabs::rows(&input, &self.toc_folders.borrow());
        drop(input);
        for row in rows {
            let content = hbox(4);
            content.set_margin_start(row.depth as i32 * 14);
            let b = gtk::Button::new();
            b.add_css_class("wordpad-toc-row");
            b.set_focus_on_click(false);
            b.set_tooltip_text(Some(&row.label));
            let me = Rc::downgrade(self);
            match row.kind {
                crate::tabs::RowKind::Folder { key, open, section } => {
                    content.append(&super::icons::new(if open { "pan-down" } else { "pan-end" }, 16));
                    b.connect_clicked(move |_| {
                        if let Some(a) = me.upgrade() {
                            {
                                let mut folders = a.toc_folders.borrow_mut();
                                if !folders.remove(&key) {
                                    folders.insert(key.clone());
                                }
                            }
                            a.build_pages();
                        }
                    });
                    // Its right-click menu renames the folder's section.
                    b.set_widget_name(&section.map_or_else(|| "dir".to_owned(), |i| format!("sec:{i}")));
                }
                crate::tabs::RowKind::Page { section, page } => {
                    // Pages line up with the names of folders beside them.
                    let gap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    gap.set_size_request(16, -1);
                    content.append(&gap);
                    if (section, page) == shown {
                        b.add_css_class("active");
                    }
                    b.set_widget_name(&format!("toc:{section}:{page}"));
                    if sections[section].pages[page].level > 1 {
                        b.add_css_class("subpage");
                    }
                    b.connect_clicked(move |_| {
                        if let Some(a) = me.upgrade() {
                            a.go_to(section, page);
                        }
                    });
                    self.on_rename(&b, Renaming::Page(section, page), false);
                }
            }
            let label = gtk::Label::new(Some(&row.label));
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_xalign(0.);
            content.append(&label);
            b.set_child(Some(&content));
            self.page_list.append(&b);
        }
    }
    /// Moves the Table of Contents' highlight to the page shown.
    fn mark_toc(&self) {
        let shown = {
            let sections = self.notebook.borrow();
            let i = self.section.get();
            format!("toc:{i}:{}", sections.get(i).map_or(0, |s| s.current))
        };
        let mut c = self.page_list.first_child();
        while let Some(w) = c {
            if w.widget_name() == shown {
                w.add_css_class("active");
            } else {
                w.remove_css_class("active");
            }
            c = w.next_sibling();
        }
    }
    /// Shows or hides the Table of Contents in the sidebar.
    fn set_toc(self: &Rc<Self>, open: bool) {
        if open == self.toc_open.get() {
            return;
        }
        self.toc_open.set(open);
        if open {
            // Open the folders down to the page shown.
            if let Some(name) = self.notebook.borrow().get(self.section.get()).map(|s| s.name.clone()) {
                self.toc_folders.borrow_mut().extend(crate::tabs::path_keys(&name));
            }
            self.toc_button.add_css_class("active");
        } else {
            self.toc_button.remove_css_class("active");
        }
        self.build_pages();
    }
    /// Opens page `page` of section `section`.
    fn go_to(self: &Rc<Self>, section: usize, page: usize) {
        if section == self.section.get() {
            self.show_page(page);
        } else {
            if let Some(s) = self.notebook.borrow_mut().get_mut(section) {
                s.current = page;
            }
            self.show_section(section);
        }
    }
    /// A double click on a tab renames it, and so does a right click on a
    /// section tab with `right`; in the sidebar, a right click opens its menu.
    fn on_rename(self: &Rc<Self>, widget: &gtk::Button, what: Renaming, right: bool) {
        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = Rc::downgrade(self);
        let anchor = widget.downgrade();
        click.connect_pressed(move |g, n, _, _| {
            let button = g.current_button();
            if !((right && button == 3) || (button == 1 && n == 2)) {
                return;
            }
            if let (Some(a), Some(anchor)) = (me.upgrade(), anchor.upgrade()) {
                a.rename_prompt(&anchor, what);
            }
        });
        widget.add_controller(click);
    }
    /// The sidebar's menu at (x, y): new pages after the page there, or at
    /// the end of the section, and renaming the page or section there.
    fn sidebar_menu(self: &Rc<Self>, x: f64, y: f64) {
        if !self.in_notebook() {
            return;
        }
        // The page tab or tree row under the pointer, if any.
        let mut hit = self.sidebar.pick(x, y, gtk::PickFlags::DEFAULT);
        let mut row: Option<(gtk::Button, String)> = None;
        while let Some(w) = hit {
            if w == *self.sidebar.upcast_ref::<gtk::Widget>() {
                break;
            }
            let name = w.widget_name().to_string();
            if let (true, Ok(b)) = (name.contains(':') || name == "dir", w.clone().downcast::<gtk::Button>()) {
                row = Some((b, name));
                break;
            }
            hit = w.parent();
        }
        let parse = |v: &str| v.parse::<usize>().ok();
        let shown = self.section.get();
        let me = self.weak();
        let run = move |f: Box<dyn Fn(&Rc<App>)>| {
            let me = me.clone();
            move || {
                if let Some(a) = me.upgrade() {
                    f(&a);
                }
            }
        };
        let new_page = |si: usize, after: Option<usize>, sub: bool| {
            run(Box::new(move |a: &Rc<App>| a.add_page(si, after, sub)))
        };
        let mut rows = vec![];
        match row.as_ref().map(|(b, n)| (b.clone(), n.split(':').map(str::to_owned).collect::<Vec<_>>())) {
            Some((b, parts)) if parts.len() == 3 && (parts[0] == "page" || parts[0] == "toc") => {
                let (Some(si), Some(pi)) = (parse(&parts[1]), parse(&parts[2])) else { return };
                rows.push(item("New page", Icon::Named("document-new-symbolic"), new_page(si, Some(pi), false)));
                rows.push(item("New subpage", Icon::Named("list-add-symbolic"), new_page(si, Some(pi), true)));
                rows.push(Entry::Line);
                let anchor = b.downgrade();
                rows.push(item(
                    "Rename page",
                    Icon::Named("document-edit-symbolic"),
                    run(Box::new(move |a: &Rc<App>| {
                        if let Some(b) = anchor.upgrade() {
                            a.rename_prompt(&b, Renaming::Page(si, pi));
                        }
                    })),
                ));
            }
            Some((b, parts)) if parts.len() == 2 && parts[0] == "sec" => {
                let Some(si) = parse(&parts[1]) else { return };
                rows.push(item("New page", Icon::Named("document-new-symbolic"), new_page(si, None, false)));
                rows.push(Entry::Line);
                let anchor = b.downgrade();
                rows.push(item(
                    "Rename section",
                    Icon::Named("document-edit-symbolic"),
                    run(Box::new(move |a: &Rc<App>| {
                        if let Some(b) = anchor.upgrade() {
                            a.rename_prompt(&b, Renaming::Section(si));
                        }
                    })),
                ));
            }
            // A folder with no notes of its own holds no pages.
            Some(_) => return,
            None => rows.push(item("New page", Icon::Named("document-new-symbolic"), new_page(shown, None, false))),
        }
        menus::popup(&self.sidebar, rows, Some((x, y)), false);
    }
    /// Adds an empty page to section `si`, after page `after` (past its
    /// subpages), or as its subpage with `sub`, or at the end. The page opens
    /// and its name is asked for.
    fn add_page(self: &Rc<Self>, si: usize, after: Option<usize>, sub: bool) {
        let closed = self.notebook.borrow().get(si).is_some_and(|s| s.closed);
        if closed {
            return self.message("This section has a different password and wasn't opened, so it can't take a new page.");
        }
        let root = self.vault.borrow().clone();
        let added = book::add_page(&mut self.notebook.borrow_mut(), si, after, sub, root.as_deref());
        let Some(at) = added else { return };
        self.renamed.set(true);
        self.schedule_draft();
        self.go_to(si, at);
        self.build_pages();
        self.update();
        // Ask for the name once the new tab has its place.
        let me = self.weak();
        glib::idle_add_local_once(move || {
            let Some(a) = me.upgrade() else { return };
            let names = [format!("page:{si}:{at}"), format!("toc:{si}:{at}")];
            let mut c = a.page_list.first_child();
            while let Some(w) = c {
                if names.iter().any(|n| w.widget_name() == n.as_str()) {
                    if let Ok(b) = w.clone().downcast::<gtk::Button>() {
                        a.rename_prompt(&b, Renaming::Page(si, at));
                    }
                    return;
                }
                c = w.next_sibling();
            }
        });
    }
    /// Asks for a new name for a section or page, beside its tab.
    fn rename_prompt(self: &Rc<Self>, anchor: &gtk::Button, what: Renaming) {
        let (heading, current) = {
            let sections = self.notebook.borrow();
            match what {
                Renaming::Section(i) => {
                    let Some(s) = sections.get(i) else { return };
                    ("Rename section", crate::tabs::short_name(&s.name).to_owned())
                }
                Renaming::Page(si, pi) => {
                    let Some(p) = sections.get(si).and_then(|s| s.pages.get(pi)) else { return };
                    ("Rename page", p.title.clone())
                }
            }
        };
        let pop = gtk::Popover::new();
        pop.add_css_class("wordpad-menu");
        pop.set_parent(anchor);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.set_margin_top(6);
        body.set_margin_bottom(6);
        body.set_margin_start(6);
        body.set_margin_end(6);
        let title = gtk::Label::new(Some(heading));
        title.set_xalign(0.);
        body.append(&title);
        let entry = gtk::Entry::new();
        entry.set_text(&current);
        entry.set_width_chars(26);
        body.append(&entry);
        pop.set_child(Some(&body));
        let me = Rc::downgrade(self);
        let popover = pop.downgrade();
        entry.connect_activate(move |e| {
            let typed = e.text().to_string();
            if let Some(p) = popover.upgrade() {
                p.popdown();
            }
            let me = me.clone();
            // The tabs are made again after the popover has gone.
            glib::idle_add_local_once(move || {
                if let Some(a) = me.upgrade() {
                    a.apply_rename(what, &typed);
                }
            });
        });
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        pop.popup();
        entry.grab_focus();
        entry.select_region(0, -1);
    }
    /// Renames a section (keeping its groups) or a page, and the page's title
    /// line with it. The names are saved with the notebook.
    fn apply_rename(self: &Rc<Self>, what: Renaming, typed: &str) {
        let Some(name) = crate::tabs::clean_name(typed) else { return };
        let root = self.vault.borrow().clone();
        let done = book::rename(&mut self.notebook.borrow_mut(), what, &name, root.as_deref(), &mut self.toc_folders.borrow_mut());
        match done {
            Renamed::Nothing => return,
            Renamed::VaultFolder => {
                return self.message("This section is the vault's own folder. Rename the vault's folder in your file manager.");
            }
            Renamed::Section => self.build_tabs(),
            Renamed::Page(old, Some(e)) => {
                e.retitle(&old, &name);
            }
            Renamed::Page(..) => {}
        }
        self.renamed.set(true);
        self.schedule_draft();
        self.build_pages();
        self.update();
        self.active().view.grab_focus();
    }
    fn mark_active(list: &gtk::Box, index: usize) {
        let mut c = list.first_child();
        let mut n = 0;
        while let Some(w) = c {
            if n == index {
                w.add_css_class("active");
            } else {
                w.remove_css_class("active");
            }
            n += 1;
            c = w.next_sibling();
        }
    }
    /// The editor for a page, made the first time the page is shown.
    fn page_editor(&self, section: usize, page: usize) -> Option<Editor> {
        let made = {
            let mut sections = self.notebook.borrow_mut();
            let s = sections.get_mut(section)?;
            let closed = s.closed;
            let p = s.pages.get_mut(page)?;
            if let Some(e) = &p.editor {
                return Some(e.clone());
            }
            Editor::notebook_page(p.blocks.clone()).inspect(|e| {
                // The page that stands in for a section with another
                // password can't be typed in: there is nowhere to save that.
                e.view.set_editable(!closed);
                // A page renamed before it was opened still needs saving.
                if std::mem::take(&mut p.retitled) {
                    e.set_dirty(true);
                }
                p.editor = Some(e.clone());
            })
        };
        match made {
            Ok(e) => Some(e),
            Err(err) => {
                self.message(&err);
                None
            }
        }
    }
    fn show_section(self: &Rc<Self>, i: usize) {
        if i == self.section.get() {
            return;
        }
        let Some(page) = self.notebook.borrow().get(i).map(|s| s.current) else { return };
        let Some(e) = self.page_editor(i, page) else { return };
        self.section.set(i);
        self.attach(e);
        Self::mark_active(&self.tab_row, i);
        // The tree opens down to the section; if it was open already, only
        // the highlight moves, so a double click on a row still renames it.
        let mut opened = false;
        if self.toc_open.get() {
            if let Some(name) = self.notebook.borrow().get(i).map(|s| s.name.clone()) {
                let mut folders = self.toc_folders.borrow_mut();
                for key in crate::tabs::path_keys(&name) {
                    opened |= folders.insert(key);
                }
            }
        }
        if self.toc_open.get() && !opened {
            self.mark_toc();
        } else {
            self.build_pages();
        }
        self.show_bars();
        self.update();
    }
    fn show_page(self: &Rc<Self>, i: usize) {
        let section = self.section.get();
        if self.notebook.borrow().get(section).is_none_or(|s| s.current == i) {
            return;
        }
        let Some(e) = self.page_editor(section, i) else { return };
        if let Some(s) = self.notebook.borrow_mut().get_mut(section) {
            s.current = i;
        }
        self.attach(e);
        if self.toc_open.get() {
            self.mark_toc();
        } else {
            Self::mark_active(&self.page_list, i);
        }
        self.update();
    }
    fn step_page(self: &Rc<Self>, forward: bool) {
        let Some((count, i)) = self
            .notebook
            .borrow()
            .get(self.section.get())
            .map(|s| (s.pages.len(), s.current))
        else {
            return;
        };
        if count > 1 {
            self.show_page(if forward { (i + 1) % count } else { (i + count - 1) % count });
        }
    }
    pub fn save_as(
        self: &Rc<Self>,
        as_new: bool,
        pdf: bool,
        after: Option<Action>,
        format: Option<String>,
    ) {
        if self.busy.get().is_some() {
            return;
        }
        if self.pdf().is_some() {
            return self.pdf_run(if as_new { Cmd::SaveAs } else { Cmd::Save });
        }
        let current = self.path.borrow().clone();
        let after = Rc::new(RefCell::new(after));
        let me = Rc::downgrade(self);
        let pending = after.clone();
        let go = move |path: PathBuf| {
            if let Some(app) = me.upgrade() {
                app.save_to(path, pdf, pending.take());
            }
        };
        match current {
            // A vault saves its changed notes where they are.
            Some(_) if !as_new && !pdf && self.vault.borrow().is_some() => self.save_vault_notes(after.take()),
            // A OneNote notebook saves to its own files.
            Some(path) if !as_new && !pdf && self.in_notebook() => {
                self.save_notebook_asking(path, after.take())
            }
            Some(path) if !as_new && !pdf && super::open::known(&self.format_of(&path)) => {
                go(path)
            }
            _ => self.save_dialog(pdf, format, go),
        }
    }
    fn save_to(self: &Rc<Self>, path: PathBuf, pdf: bool, after: Option<Action>) {
        // Wordpad++ writes PDF files but doesn't open them: with that name
        // typed under Save as, too, it is an export, and the document stays
        // what it was.
        let pdf = pdf || extension(&path) == "pdf";
        // Asked for each copy: one that failed, or another one, says nothing
        // about the next.
        if self.vault.borrow().is_some() && self.partial.get() {
            let (me, after) = (Rc::downgrade(self), RefCell::new(after));
            dialogs::ask(
                self.window.upcast_ref(),
                "Save a copy of a part of this vault?",
                Some("Some of its notes or folders couldn't be shown, as Wordpad++ said when it opened, so the copy won't have them. The vault itself stays as it is."),
                &["Save", "Cancel"],
                1,
                move |r| {
                    if let (Some(app), Some(0)) = (me.upgrade(), r) {
                        app.save_agreed(path.clone(), pdf, after.take());
                    }
                },
            );
            return;
        }
        self.save_agreed(path, pdf, after)
    }
    fn save_agreed(self: &Rc<Self>, path: PathBuf, pdf: bool, after: Option<Action>) {
        if self.password.borrow().is_some() {
            // Never saved readable by mistake.
            let ext = extension(&path);
            let ext = if crate::onenote_write::is_notebook_format(&ext) { ext } else { self.format_of(&path) };
            if !crypt::supports(&ext) {
                return self.message(&crypt::refusal(&ext));
            }
        }
        if !pdf && crate::onenote_write::is_notebook_format(&extension(&path)) {
            return self.save_notebook_to(path, after);
        }
        let ext = if pdf { "pdf".into() } else { self.format_of(&path) };
        let after = Rc::new(RefCell::new(after));
        let proceed = {
            let me = Rc::downgrade(self);
            let path = path.clone();
            let ext = ext.clone();
            Rc::new(move || {
                let Some(app) = me.upgrade() else { return };
                match app.capture(&ext) {
                    Ok(data) => {
                        let source = app.source.borrow().clone();
                        app.launch(
                            path.clone(),
                            if pdf {
                                Task::Pdf
                            } else {
                                Task::Write(after.take())
                            },
                            Some(data),
                            source,
                        )
                    }
                    Err(e) => app.message(&e),
                }
            })
        };
        let warn = |text: &str, detail: &str| {
            let p = proceed.clone();
            dialogs::ask(
                self.window.upcast_ref(),
                text,
                Some(detail),
                &["Continue", "Cancel"],
                1,
                move |r| {
                    if r == Some(0) {
                        p()
                    }
                },
            );
        };
        if ext == "rtf" && self.editor.borrow().rtf_loses() {
            warn("Save as RTF?", "RTF saves the continuous editing view. Headers and nested table layout can be lost.");
        } else if ext == "txt" && self.path.borrow().as_deref() == Some(path.as_path()) && self.text_loses_more() {
            // It is a text file, but has something now that one can't have.
            let me = Rc::downgrade(self);
            let proceed = proceed.clone();
            dialogs::ask(
                self.window.upcast_ref(),
                "Save text only?",
                Some("This is a text file, which can't keep the pictures, tables, links or formatting in it now. Save a copy in another format to keep them."),
                &["Text only", "Save a copy…", "Cancel"],
                1,
                move |r| {
                    let Some(app) = me.upgrade() else { return };
                    match r {
                        Some(0) => proceed(),
                        Some(1) => app.save_as(true, false, None, Some("docx".into())),
                        _ => {}
                    }
                },
            );
        } else if ext == "txt" && self.path.borrow().as_deref() != Some(path.as_path()) {
            // Saving a text file back to itself doesn't ask: it is text already.
            warn(
                "Save text only?",
                "Plain text discards formatting and embedded objects.",
            );
        } else {
            proceed();
        }
    }
    pub fn request(self: &Rc<Self>, action: Action) {
        if self.busy.get().is_some() {
            return;
        }
        if let Some(p) = self.pdf() {
            return p.leave(action);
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
    fn keep_changes(self: &Rc<Self>, action: Action) {
        // An earlier version of a page that was only looked at goes.
        if self.in_notebook() && !self.has_edits() {
            return self.perform(action);
        }
        if self.saves_quietly() {
            self.quiet.set(true);
            self.save_as(false, false, Some(action), None);
            if self.busy.get().is_none() {
                self.quiet.set(false);
            }
        } else {
            self.stash_changes(action);
        }
    }
    fn saves_quietly(&self) -> bool {
        let Some(path) = self.path.borrow().clone() else { return false };
        if self.in_notebook() {
            let list = self.notebook.borrow();
            return !book::edits_version(&list) && (self.vault.borrow().is_none() || book::notes_changed_elsewhere(&list).is_empty());
        }
        self.version.borrow().is_none()
            && (self.password.borrow().is_none() || crypt::supports(&self.format_of(&path)))
            && !(self.format_of(&path) == "rtf" && self.editor.borrow().rtf_loses())
            && !(self.format_of(&path) == "txt" && self.text_loses_more())
    }
    /// Writes the recovery copy and leaves it for the next start, then goes on.
    fn stash_changes(self: &Rc<Self>, action: Action) {
        match self.checkpoint(true) {
            Ok(()) => {
                if !matches!(action, Action::Close) {
                    // This window moves on; the copy waits for the next start.
                    self.autosave.leave_draft();
                }
                self.perform(action);
            }
            Err(err) => {
                dialogs::message(self.window.upcast_ref(), "Auto save could not keep the latest changes.", Some(&err));
                self.ask_to_save(action);
            }
        }
    }
    fn ask_to_save(self: &Rc<Self>, action: Action) {
        {
            let me = Rc::downgrade(self);
            let action = RefCell::new(Some(action));
            dialogs::ask(
                self.window.upcast_ref(),
                &format!("Save changes to {}?", self.name()),
                None,
                &["Save", "Don't save", "Cancel"],
                0,
                move |r| {
                    let Some(app) = me.upgrade() else { return };
                    let Some(action) = action.take() else { return };
                    match r {
                        Some(0) => app.save_as(false, false, Some(action), None),
                        Some(1) => {
                            if matches!(action, Action::Close | Action::New | Action::NewNotebook) {
                                app.reset_draft(None);
                            }
                            app.perform(action)
                        }
                        _ => {}
                    }
                },
            );
        }
    }
    pub fn perform(self: &Rc<Self>, action: Action) {
        match action {
            Action::New => self.install(None, Content::Plain(String::new()), None),
            Action::NewNotebook => {
                self.install_notebook(None, crate::onenote::new_notebook(), None, (0, 0));
                // Start typing below the page title and date.
                let view = self.active().view.clone();
                let buffer = view.buffer();
                buffer.place_cursor(&buffer.end_iter());
                view.grab_focus();
            }
            Action::Open(path) => {
                if crate::pdf::is_pdf(&path) {
                    super::pdf_view::open(self, path, None);
                } else if !self.resume_draft(Some(&path)) {
                    self.launch(path, Task::Read(None), None, None);
                }
            }
            Action::OpenVersion(doc, version) => {
                self.launch(version.file.clone(), Task::ReadVersion { doc, version, password: self.password.borrow().clone() }, None, None);
            }
            Action::Close => {
                if !self.has_edits() {
                    self.reset_draft(None);
                }
                self.save_size();
                self.closing.set(true);
                self.window.close();
            }
        }
    }
    fn save_size(&self) {
        if self.window.is_maximized() {
            return;
        }
        let (w, h) = (self.window.width(), self.window.height());
        if let Some(path) = crate::size_file() {
            if let Some(dir) = path.parent() {
                if std::fs::create_dir_all(dir).is_ok() {
                    let _ = std::fs::write(path, format!("{w} {h}"));
                }
            }
        }
    }
    // ----- auto save --------------------------------------------------------

    fn schedule_draft(self: &Rc<Self>) {
        if self.autosave.enabled.get() && !self.autosave.pending.replace(true) {
            self.start_timer(autosave::INTERVAL);
        }
    }
    fn start_timer(self: &Rc<Self>, seconds: u32) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        let me = Rc::downgrade(self);
        let id = glib::timeout_add_seconds_local(seconds, move || match me.upgrade() {
            Some(app) => app.draft_tick(),
            None => glib::ControlFlow::Break,
        });
        self.timer.replace(Some(id));
    }
    fn stop_timer(&self) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
    }
    fn reset_draft(&self, path: Option<&Path>) {
        self.stop_timer();
        self.watch.restart(None);
        self.autosave.stamp.set(autosave::stamp(path));
        self.autosave.recovered.take();
        if let Err(err) = self.autosave.clear() {
            dialogs::message(
                self.window.upcast_ref(),
                "The previous recovery file could not be removed.",
                Some(&err),
            );
        }
    }
    fn toggle_autosave(self: &Rc<Self>) {
        let on = !self.autosave.enabled.get();
        if let Err(err) = self.autosave.set_enabled(on) {
            dialogs::message(
                self.window.upcast_ref(),
                "Could not change Auto save.",
                Some(&err),
            );
        } else if let Some(p) = self.pdf() {
            p.view.borrow_mut().auto_save(on);
        } else if on && self.dirty() {
            self.schedule_draft()
        } else if !on {
            self.stop_timer();
        }
        self.update();
    }
    fn snapshot(&self) -> Result<autosave::Snapshot> {
        let path = self
            .path
            .borrow()
            .as_deref()
            .map(std::path::absolute)
            .transpose()
            .map_err(|e| e.to_string())?;
        let ext = path.as_deref().map(|p| self.format_of(p)).unwrap_or_default();
        // A notebook is kept whole, with its sections and pages.
        if self.in_notebook() {
            let mut sections = self.capture_sections()?;
            book::without_previews(&self.notebook.borrow(), &mut sections);
            return Ok(autosave::Snapshot {
                path: path.or_else(|| self.autosave.recovered.borrow().clone()),
                stamp: self.autosave.stamp.get(),
                selection: (0, 0),
                data: Content::Plain(String::new()),
                source: None,
                notebook: Some(sections),
                password: self.password.borrow().clone(),
            });
        }
        let e = self.editor.borrow();
        let selection = e.selection();
        // RTF keeps the editing view. Use an Office package for documents
        // with page layout outside the continuous editor.
        let office = matches!(ext.as_str(), "docx" | "odt") || e.has_layout();
        let data = if office {
            self.capture(if ext == "docx" { "docx" } else { "odt" })?
        } else {
            self.capture("rtf")?
        };
        Ok(autosave::Snapshot {
            path: path.or_else(|| self.autosave.recovered.borrow().clone()),
            stamp: self.autosave.stamp.get(),
            selection,
            data,
            source: self.source.borrow().clone(),
            notebook: None,
            password: self.password.borrow().clone(),
        })
    }
    fn checkpoint(&self, closing: bool) -> Result<()> {
        let state = &self.autosave;
        if !state.enabled.get() {
            return Err("Auto save is off.".into());
        }
        if !closing && (self.busy.get().is_some() || state.busy()) {
            return Ok(());
        }
        let previous = state.join();
        if !closing && !state.pending.get() {
            self.stop_timer();
            return previous;
        }
        if !self.has_edits() {
            self.stop_timer();
            return state.clear();
        }
        state.pending.set(false);
        state.keep(self.snapshot()?, closing)
    }
    fn draft_tick(self: &Rc<Self>) -> glib::ControlFlow {
        if !self.autosave.enabled.get() {
            self.timer.take();
            return glib::ControlFlow::Break;
        }
        if self.checkpoint(false).is_err() {
            self.autosave.pending.set(true);
            self.autosave.failed.set(true);
            self.timer.take();
            self.start_timer(15);
            self.update();
            return glib::ControlFlow::Break;
        } else if self.autosave.worker.borrow().is_none() && self.autosave.failed.replace(false) {
            self.update();
        }
        if self.timer.borrow().is_none() {
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    }
    fn restore(self: &Rc<Self>, requested: Option<&Path>) -> Result<bool> {
        let Some((slot, draft)) = self.autosave.available(requested)? else {
            return Ok(false);
        };
        if draft.locked.is_some() {
            self.unlock_draft(slot, draft, crypt::LOCKED.into());
            return Ok(true);
        }
        self.show_draft(slot, draft)
    }
    /// Asks for the password of an encrypted document's draft. If that is
    /// canceled the draft stays, and nothing opens.
    fn unlock_draft(self: &Rc<Self>, slot: autosave::Slot, mut draft: autosave::Restored, why: String) {
        let me = Rc::downgrade(self);
        let name = draft.original.clone().unwrap_or_else(|| "Untitled document".into());
        self.unlock_password(&name, &why, move |p| {
            let Some(app) = me.upgrade() else { return };
            match draft.unlock(&slot, &p) {
                Err(err) if err == crypt::WRONG => app.unlock_draft(slot, draft, err),
                other => match other.and_then(|_| app.show_draft(slot, draft)) {
                    Ok(_) => {
                        app.password.replace(Some(p));
                    }
                    Err(err) => app.draft_failed(&err),
                },
            }
        });
    }
    fn draft_failed(&self, err: &str) {
        dialogs::message(
            self.window.upcast_ref(),
            "Could not restore the previous draft. Its recovery file was kept.",
            Some(err),
        );
    }
    fn show_draft(self: &Rc<Self>, slot: autosave::Slot, mut draft: autosave::Restored) -> Result<bool> {
        // A notebook comes back with its tabs. If its files changed since, it
        // is a recovered copy, and saving it asks where.
        if let Some((sections, original)) = draft.take_notebook() {
            self.install_notebook(original.clone(), sections, None, (0, 0));
            if !self.in_notebook() {
                return Err("Unable to load the saved session.".into());
            }
            self.autosave.slot.replace(Some(slot));
            // The password may have changed too: save every section.
            self.rekeyed.set(true);
            self.editor.borrow().set_dirty(true);
            self.autosave.recovered.replace(draft.original.filter(|_| original.is_none()));
            self.update();
            return Ok(true);
        }
        let unchanged = draft.is_current();
        // Wordpad++ cannot write OneNote files, so a draft of one is restored
        // as a new document.
        let path = if unchanged {
            draft.original.clone().filter(|p| !crate::onenote::is_path(p))
        } else {
            None
        };
        let mut package = draft.package;
        // The file keeps the format it has, which can be another than the
        // draft's: a draft of a text file is RTF.
        let kind = path.as_deref().map(|p| super::open::kind_of(p, &draft.ext)).unwrap_or_default();
        let same_type = kind == draft.ext;
        self.kind.replace(kind);
        let e = Editor::new(draft.content)
            .map_err(|e| format!("Unable to load the saved session. {e}"))?;
        self.install_editor(
            e.clone(),
            path,
            if same_type { package.take() } else { None },
        );
        if let Some(bytes) = package {
            self.source.replace(Some(Arc::new(preserve::Source {
                ext: draft.ext,
                bytes,
                baseline: Some(e.document()),
            })));
        }
        self.autosave.slot.replace(Some(slot));
        e.select(draft.selection.0, draft.selection.1);
        e.set_dirty(true);
        self.autosave
            .recovered
            .replace(draft.original.filter(|_| !unchanged));
        self.update();
        Ok(true)
    }
    fn install_editor(self: &Rc<Self>, e: Editor, path: Option<PathBuf>, bytes: Option<Vec<u8>>) {
        self.password.take();
        self.leave_notebook();
        self.attach(e.clone());
        self.source.replace(bytes.map(|bytes| {
            Arc::new(preserve::Source {
                ext: self.kind.borrow().clone(),
                bytes,
                baseline: Some(e.document()),
            })
        }));
        if let Some(p) = &path {
            self.recent.borrow_mut().remember(p);
        }
        self.reset_draft(path.as_deref());
        self.text_only.take();
        self.path.replace(path);
    }
    pub fn resume_draft(self: &Rc<Self>, requested: Option<&Path>) -> bool {
        let absolute = match requested.map(std::path::absolute).transpose() {
            Ok(path) => path,
            Err(_) => return false,
        };
        match self.restore(absolute.as_deref()) {
            Ok(restored) => restored,
            Err(err) => {
                self.draft_failed(&err);
                false
            }
        }
    }

    // ----- PDF ----------------------------------------------------------------

    fn pdf(&self) -> Option<Rc<super::pdf_view::Pane>> {
        self.pdf.borrow().clone()
    }
    fn pdf_run(&self, cmd: Cmd) {
        if let Some(p) = self.pdf() {
            p.run(cmd);
        }
    }
    /// Shows a PDF in place of the document, with its pages in the side bar.
    pub fn show_pdf(self: &Rc<Self>, path: &Path, pane: Rc<super::pdf_view::Pane>) {
        // The document before is saved or kept by now.
        self.install(None, Content::Plain(String::new()), None);
        self.find_bar.set_reveal_child(false);
        self.replace_tools.iter().for_each(|w| w.set_visible(false));
        self.stage.set_child(Some(&pane.root));
        pane.fill(&self.page_list);
        self.pdf.replace(Some(pane.clone()));
        self.apply_scroll();
        self.ribbon.show_pdf(true);
        self.remember(path);
        self.show_bars();
        pane.refresh();
        pane.focus();
    }
    pub fn remember(&self, path: &Path) {
        self.recent.borrow_mut().remember(path);
    }
    fn close_pdf(&self) {
        if self.pdf.take().is_none() {
            return;
        }
        self.stage.set_child(Some(&self.holder));
        self.replace_tools.iter().for_each(|w| w.set_visible(true));
        self.find_bar.set_reveal_child(false);
        while let Some(c) = self.page_list.first_child() {
            self.page_list.remove(&c);
        }
        self.ribbon.show_pdf(false);
        ribbon::Ribbon::set_swatch(&self.ribbon.ink, self.ink.get().or(Some(0)));
        ribbon::Ribbon::set_swatch(&self.ribbon.marker.borrow(), self.marker.get());
        self.preview_button.set_visible(true);
        self.show_bars();
    }
    /// Shows the find bar, or says what is typed in it.
    pub fn sought(&self, open: bool) -> Option<String> {
        if open || self.search.text().is_empty() {
            self.find_bar.set_reveal_child(true);
            self.search.grab_focus();
            self.update_ribbon();
            return None;
        }
        Some(self.search.text().into())
    }
    fn update_pdf(&self, v: &View) {
        let failed = if v.failed() { "  ·  Auto save failed" } else { "" };
        let title = format!("{}{}{failed}  —  Wordpad++", if v.dirty() { "*" } else { "" }, v.name());
        self.title.set_text(&title);
        self.window.set_title(Some(&title));
        self.line_label.set_text(&v.place_name());
        self.stats.set_text(if v.searching() { "Searching…" } else { "" });
        self.zoom_label.set_text(&format!("{}%", v.percent()));
        self.preview_button.set_visible(false);
        self.update_status();
        self.pdf_ribbon(v);
    }
    /// Does what a tool of the ribbon is for a PDF.
    fn pdf_tool(self: &Rc<Self>, p: &Rc<super::pdf_view::Pane>, id: &'static str, w: &gtk::Widget) {
        let Some(slot) = RIBBON.iter().find(|s| s.0 == id) else { return };
        p.close_flyout();
        let v = p.view.borrow();
        let (on, selected) = (v.is_on(slot.1), v.can(Cmd::Copy));
        drop(v);
        match id {
            "font" | "size" => drop(menus::popup(w, self.menu_rows(id), None, false)),
            "color" => self.palette(menus::Colors::Text, w),
            // The color that is chosen marks what is selected.
            "mark" if selected => self.palette(menus::Colors::Highlight, w),
            "find" if self.find_bar.reveals_child() => drop(WidgetExt::activate_action(&self.window, "win.find-close", None)),
            _ => {
                p.run(slot.1);
                if !matches!(id, "find" | "replace") {
                    p.focus();
                }
                match id {
                    "mark" if !on => self.palette(menus::Colors::Highlight, w),
                    "draw" if !on => self.palette(menus::Colors::Pen, w),
                    _ => {}
                }
            }
        }
    }
    /// Shows in the ribbon what can be done now, and what is on.
    fn pdf_ribbon(&self, v: &View) {
        let r = &self.ribbon;
        for (id, b) in &r.tools {
            let slot = RIBBON.iter().find(|s| s.0 == *id);
            b.set_sensitive(slot.is_some_and(|s| v.can(s.1)));
            r.set_active(id, match *id {
                "find" => self.find_bar.reveals_child(),
                "font" | "size" | "color" => false,
                _ => slot.is_some_and(|s| v.is_on(s.1)),
            });
        }
        let ((color, highlighter, _), (face, size)) = (v.colors(), v.letters_look());
        ribbon::Ribbon::set_swatch(&r.ink, Some(color));
        ribbon::Ribbon::set_swatch(&r.marker.borrow(), Some(highlighter));
        r.font.set_text(face);
        r.size.set_text(&size.to_string());
        for (name, on) in [("undo", v.can(Cmd::Undo)), ("redo", v.can(Cmd::Redo))] {
            if let Some(a) = self.window.lookup_action(name).and_then(|a| a.downcast::<gio::SimpleAction>().ok()) {
                a.set_enabled(on);
            }
        }
    }
    /// What the window's commands and keys do while a PDF is open. False for
    /// those that are the same for every document.
    fn pdf_action(&self, name: &str, v: Option<&glib::Variant>) -> bool {
        let Some(p) = self.pdf() else { return false };
        let text = v.and_then(|v| v.str());
        let cmd = match name {
            "new" | "open" | "close" | "about" | "file-menu" | "view-menu" | "sync" | "autosave" | "status-bar" | "scrollbar" | "ribbon" | "sidebar" | "dark" | "find-close" | "encryption" => return false,
            "save" => Cmd::Save,
            "save-as" => Cmd::SaveAs,
            "print" => Cmd::Print,
            "undo" | "redo" => {
                // What is typed in goes back by itself.
                if p.typed(name) {
                    return true;
                }
                if name == "undo" { Cmd::Undo } else { Cmd::Redo }
            }
            "copy" => Cmd::Copy,
            "select-all" => Cmd::SelectAll,
            "find" => Cmd::Find,
            "find-next" => Cmd::FindNext,
            "bold" => Cmd::Bold,
            "italic" => Cmd::Italic,
            "underline" => Cmd::Underline,
            "strike" => Cmd::Strike,
            "zoom-in" => Cmd::Larger,
            "zoom-out" => Cmd::Smaller,
            "zoom-reset" => Cmd::FitWidth,
            "draw" | "font-dialog" => Cmd::Use(Tool::Draw),
            "replace" => Cmd::Use(Tool::Highlight),
            "align" if text == Some("center") => Cmd::Use(Tool::EditText),
            "tag" | "spacing" => match (v.and_then(|v| v.get::<i32>()), text) {
                (Some(0), _) | (_, Some("1.0")) => Cmd::ActualSize,
                (Some(1), _) | (_, Some("2.0")) => Cmd::FitWidth,
                _ => return true,
            },
            "page-next" | "page-previous" => {
                p.step(name == "page-next");
                return true;
            }
            _ => return true,
        };
        p.run(cmd);
        true
    }

    // ----- commands ---------------------------------------------------------

    fn preview(self: &Rc<Self>) {
        let doc = self.editor.borrow().document();
        let me = Rc::downgrade(self);
        if let Err(e) = preview::show(self.window.upcast_ref(), &doc, move || {
            if let Some(app) = me.upgrade() {
                app.print();
            }
        }) {
            self.message(&e);
        }
    }
    fn print(self: &Rc<Self>) {
        if self.pdf().is_some() {
            return self.pdf_run(Cmd::Print);
        }
        let doc = self.editor.borrow().document();
        let me = Rc::downgrade(self);
        if let Err(e) = preview::print(
            self.window.upcast_ref(),
            &doc,
            &self.name(),
            &self.printing,
            move |r| {
                if let (Some(app), Err(e)) = (me.upgrade(), r) {
                    app.message(&e);
                }
            },
        ) {
            self.message(&e);
        }
    }
    fn about(&self) {
        let d = gtk::AboutDialog::builder()
            .transient_for(&self.window)
            .modal(true)
            .program_name("Wordpad++")
            .version(concat!(
                env!("CARGO_PKG_VERSION_MAJOR"),
                ".",
                env!("CARGO_PKG_VERSION_MINOR")
            ))
            .comments(
                "Edit DOCX, ODT, RTF and plain text. Open and save OneNote notebooks and Obsidian vaults, and export to PDF.",
            )
            .logo_icon_name(super::APP_ID)
            .build();
        d.present();
    }
    fn font_dialog(self: &Rc<Self>) {
        let e = self.active();
        let font = e.format().0;
        let d = gtk::FontChooserDialog::new(Some("Font"), Some(&self.window));
        d.set_modal(true);
        let mut desc = pango::FontDescription::new();
        desc.set_family(&font.face);
        desc.set_size((font.size as f64 / 20. * pango::SCALE as f64) as i32);
        if font.effects & BOLD != 0 {
            desc.set_weight(pango::Weight::Bold);
        }
        if font.effects & ITALIC != 0 {
            desc.set_style(pango::Style::Italic);
        }
        d.set_font_desc(&desc);
        let me = Rc::downgrade(self);
        d.connect_response(move |d, r| {
            if r == gtk::ResponseType::Ok {
                if let (Some(app), Some(desc)) = (me.upgrade(), d.font_desc()) {
                    let face = desc.family().map(|f| f.to_string());
                    let size = desc.size() as f64 / pango::SCALE as f64;
                    let bold = desc.weight() >= pango::Weight::Semibold;
                    let italic = desc.style() != pango::Style::Normal;
                    crate::prefs::remember_font(
                        face.as_deref(),
                        (size >= 1.).then(|| (size * 20.).round() as i32),
                    );
                    e.map_font(|f| {
                        if let Some(face) = &face {
                            f.face = face.clone();
                        }
                        if size >= 1. {
                            f.size = (size * 20.).round().clamp(20., 32760.) as i32;
                        }
                        f.effects = (f.effects & !(BOLD | ITALIC))
                            | if bold { BOLD } else { 0 }
                            | if italic { ITALIC } else { 0 };
                    });
                    app.update_ribbon();
                }
            }
            d.close();
        });
        d.present();
    }
    fn paragraph_dialog(self: &Rc<Self>) {
        let e = self.active();
        let (l, _) = e.layout();
        let tabs = l.tabs.iter().map(|t| t.position).collect();
        let me = Rc::downgrade(self);
        dialogs::paragraph(
            self.window.upcast_ref(),
            [l.left, l.right, l.first, l.before, l.after],
            tabs,
            move |v, tabs| {
                if let Some(app) = me.upgrade() {
                    e.paragraph_settings(v, tabs);
                    app.update_ribbon();
                    e.view.grab_focus();
                }
            },
        );
    }
    fn link_dialog(self: &Rc<Self>) {
        let e = self.active();
        let existing = e.link_here();
        let (label, url) = match &existing {
            Some((_, _, l, u)) => (l.clone(), u.clone()),
            None => {
                let (a, b) = e.selection();
                let s = e.buffer.iter_at_offset(a);
                let t = e.buffer.iter_at_offset(b);
                (
                    e.buffer
                        .text(&s, &t, false)
                        .replace('\u{2028}', " ")
                        .to_string(),
                    String::new(),
                )
            }
        };
        dialogs::link(
            self.window.upcast_ref(),
            &label,
            &url,
            existing.is_some(),
            move |label, url| {
                e.set_link(&label, url.as_deref());
                e.view.grab_focus();
            },
        );
    }
    fn insert_image(self: &Rc<Self>) {
        #[allow(deprecated)]
        let d = gtk::FileChooserNative::new(
            Some("Insert picture"),
            Some(&self.window),
            gtk::FileChooserAction::Open,
            Some("_Insert"),
            Some("_Cancel"),
        );
        let f = gtk::FileFilter::new();
        f.set_name(Some("Pictures (*.png, *.jpg, *.jpeg, *.jxl)"));
        for ext in ["png", "jpg", "jpeg", "jxl"] {
            f.add_suffix(ext);
        }
        d.add_filter(&f);
        let me = Rc::downgrade(self);
        show_chooser(d, move |d, r| {
            if r == gtk::ResponseType::Accept {
                if let (Some(app), Some(path)) = (me.upgrade(), d.file().and_then(|f| f.path())) {
                    match std::fs::metadata(&path) {
                        Ok(m) if m.len() > 32 * 1024 * 1024 => {
                            app.message("Pictures are limited to 32 MiB.")
                        }
                        _ => match files::read(&path) {
                            Ok(data) => app.insert_picture_data(data, false),
                            Err(err) => app.message(&err),
                        },
                    }
                }
            }
        });
    }
    fn picture_action(&self, cmd: &str) {
        let e = self.active();
        let Some((at, p)) = e.pictures_here().pop() else {
            return self.flash("Place the cursor in a paragraph with a picture.");
        };
        let Some(mut pic) = p.picture() else { return };
        match cmd {
            "side" => pic.right = !pic.right,
            "left" => pic.right = false,
            "right" => pic.right = true,
            "larger" | "smaller" => {
                let k = if cmd == "larger" { 1.25 } else { 0.8 };
                let w = ((pic.width as f64 * k) as i32).clamp(120, 31000);
                pic.height = ((pic.height as f64 * w as f64 / pic.width.max(1) as f64) as i32)
                    .clamp(60, 31000);
                pic.width = w;
            }
            "remove" => {
                e.replace_picture(at, None);
                return;
            }
            _ => return,
        }
        e.replace_picture(at, Some(pic));
        if cmd == "side" {
            self.flash(if p.picture().is_some_and(|p| p.right) {
                "Picture on the left"
            } else {
                "Picture on the right"
            });
        }
    }
    fn page_setup(&self) {
        let (settings, setup) = self.printing.borrow().clone();
        let settings = settings.unwrap_or_default();
        let setup = gtk::print_run_page_setup_dialog(Some(&self.window), setup.as_ref(), &settings);
        self.printing.borrow_mut().1 = Some(setup);
    }
    /// Embed a copy of a file as an OLE package, as Object → Browse does on Windows.
    fn browse_object(self: &Rc<Self>) {
        #[allow(deprecated)]
        let d = gtk::FileChooserNative::new(
            Some("Embed file as OLE object"),
            Some(&self.window),
            gtk::FileChooserAction::Open,
            Some("_Embed"),
            Some("_Cancel"),
        );
        let me = Rc::downgrade(self);
        show_chooser(d, move |d, r| {
            if r == gtk::ResponseType::Accept {
                if let (Some(app), Some(path)) = (me.upgrade(), d.file().and_then(|f| f.path())) {
                    match super::package::embed(&path) {
                        Ok((label, attachment)) => {
                            app.active().insert_attachment(&label, attachment)
                        }
                        Err(e) => app.message(&e),
                    }
                }
            }
        });
    }
    /// Embedded parts stored in the original DOCX or ODT package.
    fn package_objects(&self) -> Vec<(String, String)> {
        let Some(source) = self.source.borrow().clone() else {
            return vec![];
        };
        super::package::stored(&source.bytes, &source.ext)
    }
}

thread_local! {
    // File choosers must stay alive while they are shown.
    static DIALOGS: RefCell<Vec<glib::Object>> = const { RefCell::new(Vec::new()) };
}
/// Shows a file chooser, which goes once it has its answer.
#[allow(deprecated)]
pub fn show_chooser(d: gtk::FileChooserNative, answer: impl Fn(&gtk::FileChooserNative, gtk::ResponseType) + 'static) {
    d.connect_response(move |d, r| {
        answer(d, r);
        d.destroy();
        let shown = d.clone().upcast::<glib::Object>();
        DIALOGS.with(|v| v.borrow_mut().retain(|o| *o != shown));
    });
    d.show();
    DIALOGS.with(|v| v.borrow_mut().push(d.upcast()));
}

fn read_size() -> Option<(i32, i32)> {
    let data = std::fs::read_to_string(crate::size_file()?).ok()?;
    let (w, h) = data.trim().split_once(' ')?;
    let size: (i32, i32) = (w.parse().ok()?, h.parse().ok()?);
    matches!(size, (500..=32768, 400..=32768)).then_some(size)
}

/// Confirm before opening a link in the browser.
/// Plays a recording in the program for its kind.
pub fn play(widget: &impl IsA<gtk::Widget>, name: &str, data: &[u8]) {
    let parent = widget.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    let Ok(file) = crate::onenote_write::play_file(name, data) else { return };
    let uri = gio::File::for_path(file).uri();
    if let (Err(err), Some(parent)) = (gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>), parent) {
        dialogs::message(&parent, "No program on this computer plays this recording.", Some(err.message()));
    }
}
pub fn open_link(widget: &impl IsA<gtk::Widget>, url: String) {
    let Some(parent) = widget.root().and_then(|r| r.downcast::<gtk::Window>().ok()) else {
        return;
    };
    if !crate::links::valid(&url) {
        return;
    }
    let target = url.clone();
    dialogs::ask(
        &parent,
        "Open this link in your browser?",
        Some(&url),
        &["Open link", "Cancel"],
        1,
        move |r| {
            if r == Some(0) {
                let _ =
                    gio::AppInfo::launch_default_for_uri(&target, None::<&gio::AppLaunchContext>);
            }
        },
    );
}

pub fn open_window(application: &gtk::Application, file: Option<PathBuf>) -> Rc<App> {
    let app = App::new(application);
    // Keep the state alive for the lifetime of the window.
    let keep = RefCell::new(Some(app.clone()));
    app.window.connect_destroy(move |_| {
        if let Some(app) = keep.take() {
            app.stop_timer();
            let _ = app.autosave.join();
            crate::onenote_write::forget_played();
        }
    });
    match file {
        // It can have a question, which needs the window to be there.
        Some(path) if crate::pdf::is_pdf(&path) => {
            let app = app.clone();
            glib::idle_add_local_once(move || app.perform(Action::Open(path)));
        }
        Some(path) => app.perform(Action::Open(path)),
        None => {
            app.resume_draft(None);
        }
    }
    app.window.present();
    // A code from before that still works.
    crate::sync::resume();
    app.watch_sync();
    app
}
