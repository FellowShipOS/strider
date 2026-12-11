//! Strider (crate and binary `fellowship-files`, app id
//! `org.fellowship.Files`): a file manager with the feel and the behaviour of old
//! (GNOME 2) Nautilus, written fresh in Rust (Chris, 2026-11-18). Its
//! behaviour is specified in docs/files-design.md: browsing (milestone 1),
//! moving things with undo (2), drives, the network, Open With and
//! permissions (3), and bookmarks, tabs, search, drive Properties and
//! archives (4).
//!
//! `fellowship-files [FOLDER | file:///… | smb://… | network:///]` opens a
//! window on a place.

#![allow(clippy::collapsible_if)]

mod actions;
mod apps;
mod archive;
mod bookmarks;
mod dialogs;
mod dnd;
mod crossdrag;
mod under;
mod folder;
mod gvfs;
mod icons;
mod marquee;
mod md5;
mod menus;
mod terminal;
mod mime;
mod nas;
mod net;
mod nfs;
mod links;
mod ops;
mod perms;
mod placeprops;
mod places;
mod prefs;
mod search;
mod style;
mod tabs;
mod thumbs;
mod trash;
mod view;

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use folder::{Count, Entry, SortKey};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::{Size, Subscription, Task, Theme};
use actions::Action;
use prefs::{FolderPrefs, Prefs, ViewKind, ZOOMS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuId {
    File,
    Edit,
    View,
    Go,
    Bookmarks,
    Help,
}

#[derive(Debug, Clone)]
pub enum Message {
    Go(PathBuf),
    Back,
    Forward,
    Up,
    Home,
    Reload,
    Select(usize),
    Open(usize),
    OpenSelection,
    ClearSelection,
    SelectAll,
    InvertSelection,
    SetView(ViewKind),
    ZoomIn,
    ZoomOut,
    ZoomNormal,
    SortBy(SortKey),
    SetSort(SortKey),
    ToggleReverse,
    ToggleHidden,
    ToggleSidePane,
    ToggleStatusBar,
    LocationOpen(String),
    LocationEdit(String),
    LocationSubmit,
    LocationCancel,
    Menu(Option<MenuId>),
    MenuHover(MenuId),
    Pick(Box<Message>),
    Waiting(&'static str),
    Key(keyboard::Event),
    Tick,
    Resized(Size),
    Scrolled(f32, f32),
    Counted(folder::Counted),
    Thumb(thumbs::Done),
    /// Stop loading: a place GIO hasn't answered for, or a search.
    Stop,
    NewWindow,
    /// A folder in a window of its own.
    OpenInWindow(PathBuf),
    Close,
    About,
    Act(actions::Action),
    CursorAt(iced::Point),
    TouchDown(iced::Point),
    MarqueeStart(iced::Rectangle, iced::Point),
    MarqueeScrollTick,
    /// Escape that a text field kept for itself (renaming).
    EscapeCaptured,
    Dnd(dnd::Dnd),
    /// The window is open.
    Opened(iced::window::Id),
    /// Wayland cross-drag finished attaching to the open window.
    CrossAttached,
    /// A drag between programs, over this window.
    Cross(crossdrag::Event),
    /// What is under it, when last asked.
    Under(Vec<dnd::Spot>, Option<usize>),
    Net(net::Net),
    Mark(bookmarks::Mark),
    Tab(tabs::TabMsg),
    Find(search::Find),
}

pub struct Files {
    pub dir: PathBuf,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    /// Everything in the folder, hidden files too.
    pub all: Vec<Entry>,
    /// What the view shows, sorted.
    pub visible: Vec<Entry>,
    pub selected: Vec<bool>,
    anchor: Option<usize>,
    /// Active end of keyboard selection when extending with Shift+Arrow.
    nav_cursor: Option<usize>,
    pub error: Option<String>,
    pub prefs: Prefs,
    pub folder: FolderPrefs,
    pub location: Option<String>,
    pub menu: Option<MenuId>,
    pub notice: Option<(String, Instant)>,
    typeahead: (String, Instant),
    modifiers: Modifiers,
    pub width: f32,
    pub height: f32,
    /// Where the view is scrolled to, and how tall it is: only the rows in
    /// sight are drawn.
    pub scroll_y: f32,
    /// Which folder visit the background counter is working for.
    generation: Arc<AtomicU64>,
    shown_at: Instant,
    pub viewport_h: f32,
    stamp: Option<SystemTime>,
    theme_id: String,
    pub mime: mime::Database,
    pub icons: icons::FileIcons,
    pub places: (Vec<places::Place>, Vec<places::Place>),
    thumbnailer: thumbs::Thumbnailer,
    /// Thumbnails by picture, with the modification time they show; the
    /// oldest are let go past `THUMB_LIMIT`.
    pub thumbs: std::collections::HashMap<PathBuf, Thumb>,
    thumb_order: std::collections::VecDeque<PathBuf>,
    /// The pictures last asked for, so the queue only changes when the view
    /// does.
    wanted: Vec<PathBuf>,
    // Milestone 2: operations, undo, prompts.
    ops_id: u64,
    pub running: Vec<ops::Running>,
    directions: std::collections::HashMap<u64, actions::Direction>,
    pub undo: Vec<ops::Record>,
    pub redo: Vec<ops::Record>,
    pub conflict: Option<actions::ConflictPrompt>,
    pub confirm: Option<actions::Confirm>,
    pub renaming: Option<(PathBuf, String)>,
    pub context: Option<(Option<usize>, iced::Point)>,
    pub context_submenu: Option<usize>,
    pub templates: Vec<places::Template>,
    pub cursor: iced::Point,
    pub properties: Option<actions::Properties>,
    pub drag: Option<dnd::Drag>,
    /// Active rubber-band (selector box) drag gesture.
    pub marquee: Option<marquee::Marquee>,
    /// Items currently lifted in an active Wayland drag (dimmed in the source view).
    pub dragging_paths: Vec<PathBuf>,
    /// Middle-button drag handed to Wayland: ask what to do if dropped inside Strider.
    pub drag_ask: bool,
    /// Files from another program are over the window.
    pub incoming: bool,
    /// Whether the incoming Wayland drag source supports Move (e.g. another Strider window).
    pub incoming_can_move: bool,
    /// Last pointer position passed to `under::find` during an incoming drag.
    pub last_under_at: Option<iced::Point>,
    /// Where files being dropped here are to go.
    pub landing: Option<PathBuf>,
    pub drop_ask: Option<dnd::Ask>,
    /// Last single-click on an item, for release-based double-click detection
    /// (so touchpad tap-and-drag and fast select-then-drag never open instead of dragging).
    pub last_click: Option<(usize, Instant, iced::Point)>,
    /// Item pressed a second time; opened on release if it did not turn into a drag.
    pub pending_open: Option<usize>,
    /// The item and the place under the pointer, for drops.
    pub over: Option<usize>,
    pub over_place: Option<PathBuf>,
    // Milestone 3: drives, the network, Open With, permissions.
    pub gio: gvfs::Gio,
    pub devices: Vec<gvfs::Device>,
    pub found: net::Found,
    req: u64,
    /// A place asked of GIO that hasn't arrived yet, and how it changes history.
    pending: Option<(u64, PathBuf, net::Hist)>,
    /// Why the place shown isn't an ordinary folder, across its top.
    pub remote_note: Option<String>,
    pub password: Option<net::PasswordPrompt>,
    pub question: Option<net::Question>,
    pub connect: Option<net::ConnectForm>,
    /// Connect to Server's answers while it connects, so a failure can bring
    /// the dialog back with the reason in it.
    pub connecting: Option<(u64, net::ConnectForm)>,
    pub open_with: Option<apps::Chooser>,
    pub apps: apps::Cache,
    // Milestone 4: bookmarks, tabs, search.
    pub marks: Option<bookmarks::Editor>,
    marks_stamp: Option<SystemTime>,
    /// Connect to Server's "Add bookmark", kept until the share opens.
    pub bookmark_on_connect: Option<(u64, bookmarks::Bookmark)>,
    /// Every tab, as last seen; the one at `tab` is in front, and its
    /// entry is brought up to date when another comes forward.
    pub tabs: Vec<tabs::Tab>,
    pub tab: usize,
    pub search: Option<search::Search>,
    pub place_props: Option<placeprops::PlaceProps>,
    pub compress: Option<archive::CompressForm>,
    /// The side pane's right-click menu: the place, whether it's a
    /// bookmark, and where.
    pub place_menu: Option<(PathBuf, bool, iced::Point)>,
    /// When Network asked GIO for other computers, until it answers.
    pub network_asked: Option<Instant>,
}

pub enum Thumb {
    Waiting { mtime: u64 },
    Ready { mtime: u64, size: thumbs::Size, handle: iced::widget::image::Handle },
    Unreadable { mtime: u64 },
}

impl Thumb {
    fn mtime(&self) -> u64 {
        match self {
            Thumb::Waiting { mtime } | Thumb::Ready { mtime, .. } | Thumb::Unreadable { mtime } => *mtime,
        }
    }
}

/// Thumbnails kept in memory: enough for several screens of the largest
/// zoom; a 128 px thumbnail is 64 KB.
const THUMB_LIMIT: usize = 900;

pub const LOCATION_ID: &str = "location";
pub const VIEW_ID: &str = "view";

fn start_dir() -> PathBuf {
    let arg = std::env::args().nth(1).map(|a| match a.strip_prefix("file://") {
        Some(p) => PathBuf::from(places::decode(p)),
        None => PathBuf::from(a),
    });
    match arg {
        Some(p) if places::is_uri(&p) => p,
        Some(p) if p.is_dir() => std::path::absolute(&p).unwrap_or(p),
        Some(p) if p.is_file() => p.parent().map(Path::to_path_buf).unwrap_or_else(places::home),
        _ => places::home(),
    }
}

impl Files {
    fn boot() -> (Self, Task<Message>) {
        let prefs = Prefs::load();
        let (thumbnailer, thumb_results) = thumbs::Thumbnailer::start();
        let (gio, gio_events) = gvfs::Gio::start();
        let mut files = Files {
            dir: PathBuf::new(),
            back: Vec::new(),
            forward: Vec::new(),
            all: Vec::new(),
            visible: Vec::new(),
            selected: Vec::new(),
            anchor: None,
            nav_cursor: None,
            error: None,
            folder: FolderPrefs::default(),
            prefs,
            location: None,
            menu: None,
            notice: None,
            typeahead: (String::new(), Instant::now()),
            modifiers: Modifiers::default(),
            width: window_size().width,
            height: window_size().height,
            scroll_y: 0.0,
            generation: Arc::new(AtomicU64::new(0)),
            shown_at: Instant::now(),
            viewport_h: 600.0,
            stamp: None,
            theme_id: fellowship_theme::current().0.id.clone(),
            mime: mime::Database::load(),
            icons: icons::FileIcons::load(),
            places: places::all(),
            thumbnailer,
            thumbs: std::collections::HashMap::new(),
            thumb_order: std::collections::VecDeque::new(),
            wanted: Vec::new(),
            ops_id: 0,
            running: Vec::new(),
            directions: std::collections::HashMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            conflict: None,
            confirm: None,
            renaming: None,
            context: None,
            context_submenu: None,
            templates: Vec::new(),
            cursor: iced::Point::ORIGIN,
            properties: None,
            drag: None,
            marquee: None,
            dragging_paths: Vec::new(),
            drag_ask: false,
            incoming: false,
            incoming_can_move: false,
            last_under_at: None,
            landing: None,
            drop_ask: None,
            last_click: None,
            pending_open: None,
            over: None,
            over_place: None,
            gio,
            devices: Vec::new(),
            found: net::Found::default(),
            req: 0,
            pending: None,
            remote_note: None,
            password: None,
            question: None,
            connect: None,
            connecting: None,
            open_with: None,
            apps: apps::Cache::default(),
            marks: None,
            marks_stamp: bookmarks::stamp(),
            bookmark_on_connect: None,
            tabs: vec![tabs::Tab::at(PathBuf::new())],
            tab: 0,
            search: None,
            place_props: None,
            compress: None,
            place_menu: None,
            network_asked: None,
        };
        let start = start_dir();
        let first = if places::is_uri(&start) {
            files.load(places::home());
            files.visit(start, net::Hist::Stay)
        } else {
            files.load(start);
            Task::none()
        };
        let count = files.start_counting();
        files.want_thumbnails();
        (
            files,
            Task::batch([
                first,
                test_ask(),
                count,
                Task::run(thumb_results, Message::Thumb),
                Task::run(gio_events, |e| Message::Net(net::Net::Gio(e))),
                Task::run(nas::browse(), |e| Message::Net(net::Net::Nas(e))),
            ]),
        )
    }

    /// Show a folder. A folder that can't be read leaves the view where it
    /// was and says why (old Nautilus showed a dialog).
    fn load(&mut self, dir: PathBuf) -> bool {
        let started = Instant::now();
        match folder::read(&dir, &self.mime) {
            Ok(all) => {
                tracing::info!(folder = %dir.display(), items = all.len(), ms = started.elapsed().as_millis() as u64, "folder shown");
                self.shown_at = Instant::now();
                self.stamp = folder::stamp(&dir);
                self.folder = self.prefs.folder(&dir);
                self.dir = dir;
                self.all = all;
                self.error = None;
                self.remote_note = None;
                self.refilter(&[]);
                true
            }
            Err(why) => {
                if self.dir.as_os_str().is_empty() {
                    self.dir = dir;
                    self.error = Some(why);
                } else {
                    self.notice(why);
                }
                false
            }
        }
    }

    /// Filter and sort again, keeping the named items selected.
    fn refilter(&mut self, keep: &[String]) {
        self.marquee = None;
        let mut visible: Vec<Entry> = self.all.iter().filter(|e| self.prefs.show_hidden || !e.hidden).cloned().collect();
        folder::sort(&mut visible, self.folder.sort, self.folder.reverse, &self.mime);
        if let Some(q) = self.search.as_ref().filter(|q| q.shown && self.prefs.search_filters) {
            q.shape(&mut visible);
        }
        self.selected = visible.iter().map(|e| keep.contains(&e.name)).collect();
        self.visible = visible;
        self.anchor = self.selected.iter().position(|s| *s);
    }

    fn selected_names(&self) -> Vec<String> {
        self.visible.iter().zip(&self.selected).filter(|(_, s)| **s).map(|(e, _)| e.name.clone()).collect()
    }

    fn go(&mut self, dir: PathBuf) -> Task<Message> {
        if dir == self.dir {
            return self.reload();
        }
        self.visit(dir, net::Hist::Go)
    }

    /// Show a place, changing Back and Forward as `hist` says. Places that
    /// aren't on disk arrive later, through GIO.
    pub fn visit(&mut self, dir: PathBuf, hist: net::Hist) -> Task<Message> {
        self.drag = None;
        self.marquee = None;
        self.pending_open = None;
        self.last_click = None;
        self.dragging_paths.clear();
        self.drop_search();
        if places::is_uri(&dir) {
            return self.visit_remote(dir, hist);
        }
        self.pending = None;
        let from = self.dir.clone();
        if dir != from && self.load(dir) {
            self.history(from, hist);
        } else if hist == net::Hist::Stay {
            return self.reload();
        }
        Task::batch([self.scroll_top(), self.start_counting()])
    }

    fn history(&mut self, from: PathBuf, hist: net::Hist) {
        match hist {
            net::Hist::Go => {
                self.back.push(from);
                self.forward.clear();
            }
            net::Hist::Back => self.forward.push(from),
            net::Hist::Forward => self.back.push(from),
            net::Hist::Stay => {}
        }
    }

    /// A place listed through GIO (or built here, like Computer) arrives.
    pub fn arrive(&mut self, dir: PathBuf, all: Vec<Entry>, hist: net::Hist, note: Option<String>) {
        let names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
        tracing::info!(place = %dir.display(), items = ?names, note = note.as_deref().unwrap_or(""), "place shown");
        let from = self.dir.clone();
        let moved = dir != from;
        self.shown_at = Instant::now();
        self.stamp = None;
        self.folder = self.prefs.folder(&dir);
        self.dir = dir;
        self.all = all;
        self.error = None;
        self.remote_note = note;
        let keep = if moved { Vec::new() } else { self.selected_names() };
        self.refilter(&keep);
        if moved {
            self.history(from, hist);
        }
    }

    /// Count the items in this folder's subfolders in the background,
    /// those in view first. Anything already counted keeps its number.
    fn start_counting(&mut self) -> Task<Message> {
        if self.is_remote() {
            return Task::none();
        }
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let mut dirs: Vec<PathBuf> = self.visible.iter().filter(|e| e.is_dir && e.items == Count::Pending).map(|e| e.path.clone()).collect();
        dirs.extend(self.all.iter().filter(|e| e.is_dir && e.hidden && e.items == Count::Pending && !self.prefs.show_hidden).map(|e| e.path.clone()));
        if dirs.is_empty() {
            return Task::none();
        }
        Task::run(folder::count_in_background(dirs, generation, self.generation.clone()), Message::Counted)
    }

    fn reload(&mut self) -> Task<Message> {
        self.apps.clear();
        if self.searching() {
            self.places = places::all();
            return self.rerun_search();
        }
        if self.is_remote() {
            return self.visit(self.dir.clone(), net::Hist::Stay);
        }
        let keep = self.selected_names();
        if let Ok(mut all) = folder::read(&self.dir, &self.mime) {
            // Folders already counted keep their numbers; only new ones wait.
            let known: std::collections::HashMap<&Path, Count> = self.all.iter().map(|e| (e.path.as_path(), e.items)).collect();
            for e in &mut all {
                if let Some(&n) = known.get(e.path.as_path()) {
                    e.items = n;
                }
            }
            self.all = all;
            self.stamp = folder::stamp(&self.dir);
            self.error = None;
        }
        self.places = places::all();
        self.refilter(&keep);
        self.start_counting()
    }

    fn scroll_top(&mut self) -> Task<Message> {
        self.scroll_y = 0.0;
        iced::widget::operation::snap_to(VIEW_ID, iced::widget::scrollable::RelativeOffset::START)
    }

    pub fn notice(&mut self, words: impl Into<String>) {
        let words = words.into();
        tracing::info!(%words, "notice");
        self.notice = Some((words, Instant::now()));
    }

    fn set_folder_prefs(&mut self, f: impl FnOnce(&mut FolderPrefs)) {
        let keep = self.selected_names();
        f(&mut self.folder);
        self.prefs.set_folder(&self.dir.clone(), self.folder);
        self.refilter(&keep);
    }

    /// Columns in the icon view, from the window's width.
    pub fn columns(&self) -> usize {
        let pane = if self.prefs.side_pane { 220.0 } else { 0.0 };
        (((self.width - pane - 24.0) / view::cell_width(self.folder.zoom)).floor() as usize).max(1)
    }

    pub fn marquee_layout(&self, viewport: iced::Rectangle) -> marquee::LayoutInfo {
        marquee::LayoutInfo {
            view: self.folder.view,
            zoom: self.folder.zoom,
            columns: self.columns(),
            count: self.visible.len(),
            viewport_w: viewport.width,
            viewport_h: viewport.height.max(self.viewport_h),
        }
    }

    fn apply_marquee_selection(&mut self) {
        let Some(m) = &self.marquee else { return };
        if !m.active {
            return;
        }
        let layout = self.marquee_layout(m.viewport);
        self.selected = m.compute_selection(self.scroll_y, &layout);
    }

    fn cancel_marquee(&mut self) -> bool {
        let Some(m) = self.marquee.take() else { return false };
        m.cancel(&mut self.selected, &mut self.anchor);
        true
    }

    fn finish_marquee(&mut self) -> bool {
        let Some(m) = self.marquee.take() else { return false };
        m.finish(&mut self.selected, &mut self.anchor);
        true
    }

    pub fn select_index(&mut self, i: usize) -> Task<Message> {
        self.selected.fill(false);
        if let Some(s) = self.selected.get_mut(i) {
            *s = true;
            self.anchor = Some(i);
            self.nav_cursor = Some(i);
        }
        self.scroll_to(i)
    }

    /// Scroll just enough to bring item `i` into sight.
    fn scroll_to(&mut self, i: usize) -> Task<Message> {
        let (top, height) = view::item_span(self, i);
        let y = if top < self.scroll_y {
            top
        } else if top + height > self.scroll_y + self.viewport_h {
            top + height - self.viewport_h
        } else {
            return Task::none();
        };
        self.scroll_y = y.max(0.0);
        iced::widget::operation::scroll_to(VIEW_ID, iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: self.scroll_y })
    }
    fn open(&mut self, i: usize) -> Task<Message> {
        let Some(entry) = self.visible.get(i).cloned() else { return Task::none() };
        if entry.is_dir {
            return self.go(entry.path);
        }
        if places::is_uri(&entry.path) {
            self.gio.send(gvfs::Command::OpenUri(entry.path.to_string_lossy().into_owned()));
            self.notice(format!("Opening \u{201c}{}\u{201d}…", entry.name));
            return Task::none();
        }
        self.note_view(&entry.path);
        open_with_default(&entry.path);
        self.notice(format!("Opening \u{201c}{}\u{201d}…", entry.name));
        Task::none()
    }

    /// Before a file opens: note the files shown, in order, so Westlight
    /// goes through the pictures as they are here (the `strider-view` crate).
    pub fn note_view(&self, opened: &Path) {
        let shown: Vec<PathBuf> = self.visible.iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect();
        if let Err(e) = strider_view::write(opened, &shown) {
            tracing::debug!("couldn't note the view for Westlight: {e}");
        }
    }

    fn submit_location(&mut self) -> Task<Message> {
        let Some(typed) = self.location.take() else { return Task::none() };
        let typed = typed.trim();
        if places::is_uri(Path::new(typed)) && !typed.starts_with("file://") {
            return self.go(PathBuf::from(typed));
        }
        let path = match typed.strip_prefix('~') {
            Some(rest) => places::home().join(rest.trim_start_matches('/')),
            None => match typed.strip_prefix("file://") {
                Some(p) => PathBuf::from(places::decode(p)),
                None if Path::new(typed).is_absolute() => PathBuf::from(typed),
                None => self.dir.join(typed),
            },
        };
        if path.is_dir() {
            self.go(path)
        } else if path.is_file() {
            open_with_default(&path);
            Task::none()
        } else {
            self.notice(format!("Couldn't find \u{201c}{typed}\u{201d}. Check the spelling and try again."));
            Task::none()
        }
    }

    fn key(&mut self, event: keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed { key, modifiers, text, .. } = event else {
            if let keyboard::Event::ModifiersChanged(m) = event {
                self.modifiers = m;
            }
            return Task::none();
        };
        self.modifiers = modifiers;
        tracing::debug!(target: "files::timing", key = ?key, "key handled");
        let ctrl = modifiers.control();
        let alt = modifiers.alt();
        let shift = modifiers.shift();
        if self.menu.is_some() {
            return match key.as_ref() {
                Key::Named(Named::Escape) => {
                    self.menu = None;
                    Task::none()
                }
                Key::Named(Named::ArrowDown) => fellowship_focus::next_in(iced::widget::Id::new("strider-menubar-menu")),
                Key::Named(Named::ArrowUp) => fellowship_focus::previous_in(iced::widget::Id::new("strider-menubar-menu")),
                Key::Named(Named::Tab) if !ctrl && !alt => {
                    if shift {
                        fellowship_focus::previous_in(iced::widget::Id::new("strider-menubar-menu"))
                    } else {
                        fellowship_focus::next_in(iced::widget::Id::new("strider-menubar-menu"))
                    }
                }
                _ => Task::none(),
            };
        }
        if key == Key::Named(Named::Escape) {
            if self.cancel_marquee() {
                return Task::none();
            }
            if self.password.is_some() {
                return self.update(Message::Net(net::Net::PasswordAnswer(false)));
            }
            if self.question.is_some() {
                return self.update(Message::Net(net::Net::Choose(None)));
            }
            if self.connect.is_some() {
                return self.update(Message::Net(net::Net::ConnectCancel));
            }
            if self.open_with.is_some() {
                return self.update(Message::Act(Action::OpenWithCancel));
            }
            if self.marks.is_some() {
                return self.update(Message::Mark(bookmarks::Mark::Close));
            }
            if self.place_props.is_some() {
                return self.update(Message::Net(net::Net::ClosePlaceProps));
            }
            if self.compress.is_some() {
                return self.update(Message::Act(Action::CompressCancel));
            }
        }
        if key == Key::Named(Named::Enter) {
            if self.password.is_some() {
                return self.update(Message::Net(net::Net::PasswordAnswer(true)));
            }
            if self.connect.is_some() {
                return self.update(Message::Net(net::Net::ConnectSubmit));
            }
            if self.compress.is_some() {
                return self.update(Message::Act(Action::CompressCreate));
            }
            if self.open_with.as_ref().is_some_and(|c| c.chosen.is_some()) {
                return self.update(Message::Act(Action::OpenWithChosen));
            }
        }
        // Tab and Shift+Tab move between controls, toolbar, sidebar, and dialog
        // fields/buttons (fellowship-focus makes iced buttons focusable too).
        if key == Key::Named(Named::Tab) && !ctrl && !alt {
            if self.context.is_some() {
                let id = iced::widget::Id::new("strider-context-menu");
                return if shift { fellowship_focus::previous_in(id) } else { fellowship_focus::next_in(id) };
            }
            if self.place_menu.is_some() {
                let id = iced::widget::Id::new("strider-place-menu");
                return if shift { fellowship_focus::previous_in(id) } else { fellowship_focus::next_in(id) };
            }
            return if shift { fellowship_focus::previous() } else { fellowship_focus::next() };
        }
        let dialog = self.confirm.is_some() || self.conflict.is_some() || self.properties.is_some() || self.password.is_some() || self.question.is_some() || self.connect.is_some() || self.open_with.is_some() || self.marks.is_some() || self.place_props.is_some() || self.compress.is_some();
        if dialog && key != Key::Named(Named::Escape) {
            if key == Key::Named(Named::Enter) && self.confirm.is_some() {
                return self.update(Message::Act(Action::Confirm(true)));
            }
            // Enter takes the conflict dialog's main answer: Merge for
            // folders, Replace for files.
            if key == Key::Named(Named::Enter) {
                if let Some(p) = &self.conflict {
                    let answer = if p.conflict.both_folders { ops::Answer::Merge } else { ops::Answer::Replace };
                    return self.update(Message::Act(Action::ConflictAnswer(answer)));
                }
            }
            return Task::none();
        }
        if self.context.is_some() || self.place_menu.is_some() {
            let menu_id = iced::widget::Id::new(if self.context.is_some() {
                "strider-context-menu"
            } else {
                "strider-place-menu"
            });
            match key.as_ref() {
                Key::Named(Named::Escape) => return self.update(Message::Act(Action::CloseContext)),
                Key::Named(Named::ArrowDown) => return fellowship_focus::next_in(menu_id),
                Key::Named(Named::ArrowUp) => return fellowship_focus::previous_in(menu_id),
                _ => {
                    self.context = None;
                    self.context_submenu = None;
                    self.place_menu = None;
                }
            }
        }
        let n = self.visible.len();
        let current = self.nav_cursor.filter(|&i| i < n).or_else(|| self.anchor.filter(|&i| i < n)).unwrap_or(0);
        let msg = match key.as_ref() {
            Key::Named(Named::Escape) if self.context.is_some() || self.place_menu.is_some() => Some(Message::Act(Action::CloseContext)),
            Key::Named(Named::Escape) if self.confirm.is_some() => Some(Message::Act(Action::Confirm(false))),
            Key::Named(Named::Escape) if self.conflict.is_some() => Some(Message::Act(Action::ConflictAnswer(ops::Answer::Cancel))),
            Key::Named(Named::Escape) if self.properties.is_some() => Some(Message::Act(Action::CloseProperties)),
            Key::Named(Named::Escape) if self.renaming.is_some() => Some(Message::Act(Action::RenameCancel)),
            Key::Named(Named::Escape) if self.location.is_some() => Some(Message::LocationCancel),
            Key::Named(Named::Escape) if self.search.is_some() => Some(Message::Find(search::Find::Close)),
            Key::Named(Named::Escape) if self.loading() => Some(Message::Stop),
            Key::Named(Named::Escape) => Some(Message::ClearSelection),
            Key::Named(Named::ArrowLeft) if alt => Some(Message::Back),
            Key::Named(Named::ArrowRight) if alt => Some(Message::Forward),
            Key::Named(Named::ArrowUp) if alt => Some(Message::Up),
            Key::Named(Named::ArrowDown) if alt => Some(Message::OpenSelection),
            Key::Named(Named::Home) if alt => Some(Message::Home),
            Key::Named(Named::Backspace) => Some(Message::Up),
            Key::Named(Named::Enter) if !alt => Some(Message::OpenSelection),
            Key::Named(Named::F5) => Some(Message::Reload),
            Key::Named(Named::F9) => Some(Message::ToggleSidePane),
            Key::Character("l") if ctrl => Some(Message::LocationOpen(self.dir.display().to_string())),
            Key::Character("r") if ctrl => Some(Message::Reload),
            Key::Character("h") if ctrl => Some(Message::ToggleHidden),
            Key::Character("1") if ctrl => Some(Message::SetView(ViewKind::Icons)),
            Key::Character("2") if ctrl => Some(Message::SetView(ViewKind::List)),
            Key::Character("+" | "=") if ctrl => Some(Message::ZoomIn),
            Key::Character("-") if ctrl => Some(Message::ZoomOut),
            Key::Character("0") if ctrl => Some(Message::ZoomNormal),
            Key::Character("a") if ctrl => Some(Message::SelectAll),
            Key::Character("i" | "I") if ctrl && shift => Some(Message::InvertSelection),
            Key::Character("n") if ctrl && !shift => Some(Message::NewWindow),
            Key::Character("w") if ctrl && self.tab_count() > 1 => Some(Message::Tab(tabs::TabMsg::Close(self.tab))),
            Key::Character("w" | "q") if ctrl => Some(Message::Close),
            Key::Character("t") if ctrl => Some(Message::Tab(tabs::TabMsg::New(None))),
            Key::Named(Named::PageDown) if ctrl => Some(Message::Tab(tabs::TabMsg::Next)),
            Key::Named(Named::PageUp) if ctrl => Some(Message::Tab(tabs::TabMsg::Previous)),
            Key::Character(d) if alt && d.len() == 1 && ("1"..="9").contains(&d) => {
                Some(Message::Tab(tabs::TabMsg::Switch(d.parse::<usize>().unwrap_or(1) - 1)))
            }
            Key::Character("d") if ctrl => Some(Message::Mark(bookmarks::Mark::Add)),
            Key::Character("b") if ctrl => Some(Message::Mark(bookmarks::Mark::Edit)),
            Key::Character("f" | "F") if ctrl && shift => Some(Message::Find(search::Find::ToggleRow)),
            Key::Character("f") if ctrl => Some(Message::Find(search::Find::Open)),
            Key::Named(Named::F2) => Some(Message::Act(Action::StartRename)),
            // The keyboard's way to the right-click menu.
            Key::Named(Named::F10) if shift => Some(Message::Act(Action::Context(self.selected.iter().position(|s| *s)))),
            Key::Named(Named::ContextMenu) => Some(Message::Act(Action::Context(self.selected.iter().position(|s| *s)))),
            Key::Named(Named::Delete) if shift => Some(Message::Act(Action::Delete)),
            Key::Named(Named::Delete) => Some(Message::Act(Action::Trash)),
            Key::Named(Named::Enter) if alt => Some(Message::Act(Action::Properties)),
            Key::Character("c") if ctrl => Some(Message::Act(Action::Copy)),
            Key::Character("x") if ctrl => Some(Message::Act(Action::Cut)),
            Key::Character("v") if ctrl => Some(Message::Act(Action::Paste)),
            Key::Character("z" | "Z") if ctrl && shift => Some(Message::Act(Action::Redo)),
            Key::Character("y") if ctrl => Some(Message::Act(Action::Redo)),
            Key::Character("z") if ctrl => Some(Message::Act(Action::Undo)),
            Key::Character("n" | "N") if ctrl && shift => Some(Message::Act(Action::NewFolder)),
            Key::Named(Named::ArrowRight | Named::ArrowLeft | Named::ArrowDown | Named::ArrowUp | Named::Home | Named::End
                | Named::PageDown | Named::PageUp) if n > 0 => {
                let cols = if self.folder.view == ViewKind::Icons { self.columns() } else { 1 };
                let page = cols * 6;
                let next = match key.as_ref() {
                    // With nothing selected, End and Page Down still go to
                    // the end, as old Nautilus did; anything else starts at
                    // the first item.
                    Key::Named(Named::End) => n - 1,
                    _ if self.anchor.is_none() => 0,
                    Key::Named(Named::ArrowRight) if cols > 1 => (current + 1).min(n - 1),
                    Key::Named(Named::ArrowLeft) if cols > 1 => current.saturating_sub(1),
                    Key::Named(Named::ArrowDown) => (current + cols).min(n - 1),
                    Key::Named(Named::ArrowUp) => current.saturating_sub(cols),
                    Key::Named(Named::PageDown) => (current + page).min(n - 1),
                    Key::Named(Named::PageUp) => current.saturating_sub(page),
                    Key::Named(Named::Home) => 0,
                    _ => current,
                };
                if shift {
                    let from = self.anchor.filter(|&i| i < n).unwrap_or(next);
                    let (lo, hi) = if from <= next { (from, next) } else { (next, from) };
                    self.selected.fill(false);
                    for s in &mut self.selected[lo..=hi] {
                        *s = true;
                    }
                    self.anchor = Some(from);
                    self.nav_cursor = Some(next);
                    return self.scroll_to(next);
                }
                return self.select_index(next);
            }
            _ => None,
        };
        if let Some(msg) = msg {
            return self.update(msg);
        }
        // Typing a name selects the first match; "/" or "~" types a location.
        let Some(typed) = text.filter(|t| !ctrl && !alt && !t.chars().any(char::is_control)) else { return Task::none() };
        if self.typeahead.0.is_empty() && (typed.as_str() == "/" || typed.as_str() == "~") {
            return self.update(Message::LocationOpen(typed.to_string()));
        }
        if self.typeahead.1.elapsed().as_millis() > 1500 {
            self.typeahead.0.clear();
        }
        self.typeahead.0.push_str(&typed);
        self.typeahead.1 = Instant::now();
        let wanted = self.typeahead.0.to_lowercase();
        match self.visible.iter().position(|e| e.name.to_lowercase().starts_with(&wanted)) {
            Some(i) => self.select_index(i),
            None => Task::none(),
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let started = Instant::now();
        let task = self.handle(message);
        self.want_thumbnails();
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        tracing::debug!(target: "files::timing", ms, "update");
        task
    }

    /// Ask for thumbnails of the pictures in sight that don't have a current
    /// one; give up on any that scrolled away before they were started.
    fn want_thumbnails(&mut self) {
        let mut wanted = Vec::new();
        if self.folder.view == ViewKind::Icons && !self.is_remote() {
            let size = thumbs::Size::for_icon(ZOOMS[self.folder.zoom].1);
            for i in view::items_in_sight(self) {
                let e = &self.visible[i];
                if !folder::thumbnailable(e) {
                    continue;
                }
                let mtime = folder::secs(e.modified);
                let current = match self.thumbs.get(&e.path) {
                    Some(Thumb::Ready { mtime: m, size: s, .. }) => *m == mtime && *s == size,
                    Some(t) => t.mtime() == mtime,
                    None => false,
                };
                if !current {
                    wanted.push(thumbs::Job { path: e.path.clone(), mtime, size });
                }
            }
        }
        let paths: Vec<PathBuf> = wanted.iter().map(|j| j.path.clone()).collect();
        if paths == self.wanted {
            return;
        }
        // Waiting ones that left the view will be asked for again on return.
        self.thumbs.retain(|p, t| !matches!(t, Thumb::Waiting { .. }) || paths.contains(p));
        for job in &wanted {
            self.thumbs.insert(job.path.clone(), Thumb::Waiting { mtime: job.mtime });
        }
        self.wanted = paths;
        self.thumbnailer.want(wanted);
    }

    fn keep_thumb(&mut self, path: PathBuf, thumb: Thumb) {
        if self.thumbs.insert(path.clone(), thumb).is_none() || !self.thumb_order.contains(&path) {
            self.thumb_order.push_back(path);
        }
        while self.thumb_order.len() > THUMB_LIMIT {
            if let Some(old) = self.thumb_order.pop_front() {
                if !self.wanted.contains(&old) {
                    self.thumbs.remove(&old);
                }
            }
        }
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Go(dir) => self.go(dir),
            Message::Back | Message::Up if self.searching() => self.end_search(),
            Message::Back => match self.back.pop() {
                Some(dir) => self.visit(dir, net::Hist::Back),
                None => Task::none(),
            },
            Message::Forward => match self.forward.pop() {
                Some(dir) => self.visit(dir, net::Hist::Forward),
                None => Task::none(),
            },
            Message::Up => match places::parent(&self.dir) {
                Some(parent) => {
                    let came_from = self.dir.file_name().map(|n| n.to_string_lossy().into_owned());
                    let task = self.go(parent);
                    // Old Nautilus selects the folder you came up from.
                    match came_from.and_then(|n| self.visible.iter().position(|e| e.name == n)) {
                        Some(i) => self.select_index(i),
                        None => task,
                    }
                }
                None => Task::none(),
            },
            Message::Home => self.go(places::home()),
            Message::Reload => self.reload(),
            Message::Select(i) => {
                if i >= self.selected.len() {
                    return Task::none();
                }
                let plain = !self.modifiers.control() && !self.modifiers.shift();
                let is_second = plain
                    && self.last_click.is_some_and(|(prev, at, pos)| {
                        prev == i
                            && at.elapsed() < std::time::Duration::from_millis(400)
                            && (self.cursor.x - pos.x).hypot(self.cursor.y - pos.y) <= 10.0
                    });
                if is_second {
                    self.pending_open = Some(i);
                    self.last_click = None;
                } else {
                    self.pending_open = None;
                    self.last_click = plain.then_some((i, Instant::now(), self.cursor));
                }
                // Pressing on an already-selected item keeps the selection,
                // so all of it can be dragged.
                if self.selected[i] && plain {
                    let several = self.selected.iter().filter(|s| **s).count() > 1;
                    self.press(i, several);
                    self.anchor = Some(i);
                    return Task::none();
                }
                if self.modifiers.control() {
                    self.selected[i] = !self.selected[i];
                    self.anchor = Some(i);
                } else if self.modifiers.shift() {
                    let a = self.anchor.unwrap_or(i);
                    let (lo, hi) = (a.min(i), a.max(i));
                    for (k, s) in self.selected.iter_mut().enumerate() {
                        *s = (lo..=hi).contains(&k);
                    }
                } else {
                    self.selected.fill(false);
                    self.selected[i] = true;
                    self.anchor = Some(i);
                }
                self.press(i, false);
                Task::none()
            }
            Message::Open(i) => {
                self.drag = None;
                self.open(i)
            }
            Message::OpenSelection => {
                let picked: Vec<usize> = self.selected.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| i).collect();
                // One folder opens here; files open in their apps.
                if let Some(&dir) = picked.iter().find(|&&i| self.visible[i].is_dir) {
                    return self.open(dir);
                }
                for i in picked {
                    let _ = self.open(i);
                }
                Task::none()
            }
            Message::ClearSelection => {
                self.selected.fill(false);
                self.anchor = None;
                Task::none()
            }
            Message::SelectAll => {
                self.selected.fill(true);
                Task::none()
            }
            Message::InvertSelection => {
                for s in &mut self.selected {
                    *s = !*s;
                }
                Task::none()
            }
            Message::SetView(v) => {
                self.set_folder_prefs(|f| f.view = v);
                self.scroll_top()
            }
            Message::ZoomIn => {
                self.set_folder_prefs(|f| f.zoom = (f.zoom + 1).min(ZOOMS.len() - 1));
                self.scroll_top()
            }
            Message::ZoomOut => {
                self.set_folder_prefs(|f| f.zoom = f.zoom.saturating_sub(1));
                self.scroll_top()
            }
            Message::ZoomNormal => {
                self.set_folder_prefs(|f| f.zoom = prefs::normal_zoom());
                self.scroll_top()
            }
            Message::SortBy(key) => {
                // A heading chosen while searching: the columns sort.
                if let Some(q) = &mut self.search {
                    q.sort = search::SearchSort::Columns;
                }
                // From the list's headings: the same heading again reverses.
                self.set_folder_prefs(|f| {
                    if f.sort == key {
                        f.reverse = !f.reverse;
                    } else {
                        f.sort = key;
                        f.reverse = false;
                    }
                });
                Task::none()
            }
            Message::SetSort(key) => {
                self.set_folder_prefs(|f| f.sort = key);
                Task::none()
            }
            Message::ToggleReverse => {
                self.set_folder_prefs(|f| f.reverse = !f.reverse);
                Task::none()
            }
            Message::ToggleHidden => {
                self.prefs.show_hidden = !self.prefs.show_hidden;
                self.prefs.save();
                let keep = self.selected_names();
                self.refilter(&keep);
                Task::none()
            }
            Message::ToggleSidePane => {
                self.prefs.side_pane = !self.prefs.side_pane;
                self.prefs.save();
                Task::none()
            }
            Message::ToggleStatusBar => {
                self.prefs.status_bar = !self.prefs.status_bar;
                self.prefs.save();
                Task::none()
            }
            Message::LocationOpen(start) => {
                self.location = Some(start);
                Task::batch([iced::widget::operation::focus(LOCATION_ID), iced::widget::operation::move_cursor_to_end(LOCATION_ID)])
            }
            Message::LocationEdit(v) => {
                self.location = Some(v);
                Task::none()
            }
            Message::LocationSubmit => self.submit_location(),
            Message::LocationCancel => {
                self.location = None;
                Task::none()
            }
            Message::Menu(m) => {
                self.menu = if self.menu == m { None } else { m };
                Task::none()
            }
            Message::MenuHover(m) => {
                if self.menu.is_some() {
                    self.menu = Some(m);
                }
                Task::none()
            }
            Message::Pick(inner) => {
                self.menu = None;
                self.context = None;
                self.context_submenu = None;
                self.place_menu = None;
                self.place_props = None;
                self.update(*inner)
            }
            Message::Waiting(why) => {
                self.notice(why);
                Task::none()
            }
            Message::Key(event) => self.key(event),
            Message::Tick => {
                // Follow the theme and the mode (dark, light, or the day
                // turning), and changes on disk.
                let chosen = fellowship_theme::chosen_id();
                if chosen != self.theme_id || fellowship_theme::mode::now() != fellowship_theme::mode() || fellowship_theme::choices_changed() {
                    self.theme_id = chosen;
                    let icons_before = fellowship_theme::icons::chain();
                    fellowship_theme::reload();
                    // A new icon set (Settings → Icons) is read in again.
                    if fellowship_theme::icons::chain() != icons_before {
                        self.icons = icons::FileIcons::load();
                    }
                    // A different icon chosen for an app (Settings → Icons →
                    // App icons) shows in Open With: ask GIO for the apps again.
                    self.apps.clear();
                    // A new normal zoom (Settings → Icons → Sizes): a folder
                    // with no zoom of its own changes to it now.
                    let folder = self.prefs.folder(&self.dir);
                    if folder != self.folder {
                        let keep = self.selected_names();
                        self.folder = folder;
                        self.refilter(&keep);
                    }
                }
                if self.notice.as_ref().is_some_and(|(_, at)| at.elapsed().as_secs() >= 5) {
                    self.notice = None;
                }
                self.follow_bookmarks();
                self.network_waited();
                // Shares, GVfs's or NFS, aren't looked at from here: one whose
                // server has gone would hold up the window.
                let on_share = places::gvfs_root(&self.dir).is_some() || nfs::holds(&self.dir);
                if !self.is_remote() && !on_share && !self.searching() && folder::stamp(&self.dir) != self.stamp {
                    return self.reload();
                }
                // A picture edited in place doesn't change its folder's stamp,
                // so the ones in sight are looked at themselves (skip GVfs FUSE
                // mounts so a vanished server can't freeze the UI thread).
                if self.folder.view == ViewKind::Icons && !self.is_remote() && !on_share {
                    for i in view::items_in_sight(self) {
                        if !folder::thumbnailable(&self.visible[i]) {
                            continue;
                        }
                        let path = self.visible[i].path.clone();
                        if let Ok(meta) = std::fs::metadata(&path) {
                            let modified = meta.modified().ok();
                            if modified != self.visible[i].modified {
                                for e in self.all.iter_mut().chain(self.visible.iter_mut()).filter(|e| e.path == path) {
                                    e.modified = modified;
                                    e.size = meta.len();
                                }
                            }
                        }
                    }
                }
                Task::none()
            }
            Message::Thumb(done) => {
                tracing::debug!(target: "files::thumbs", file = %done.path.display(), ms = done.ms, from_cache = done.from_cache, ok = done.pixels.is_some(), "thumbnail");
                // A thumbnail for a picture that has changed since is dropped.
                let current = self.all.iter().find(|e| e.path == done.path).map(|e| folder::secs(e.modified));
                if current != Some(done.mtime) {
                    return Task::none();
                }
                self.wanted.retain(|p| *p != done.path);
                let thumb = match done.pixels {
                    Some((w, h, rgba)) => Thumb::Ready { mtime: done.mtime, size: done.size, handle: iced::widget::image::Handle::from_rgba(w, h, rgba) },
                    None => Thumb::Unreadable { mtime: done.mtime },
                };
                self.keep_thumb(done.path, thumb);
                Task::none()
            }
            Message::Counted(batch) => {
                if batch.generation != self.generation.load(Ordering::Relaxed) {
                    return Task::none();
                }
                let counts: std::collections::HashMap<PathBuf, Count> = batch.counts.into_iter().collect();
                for e in self.all.iter_mut().chain(self.visible.iter_mut()) {
                    if let Some(&n) = counts.get(&e.path) {
                        e.items = n;
                    }
                }
                if batch.done {
                    tracing::info!(ms = self.shown_at.elapsed().as_millis() as u64, "subfolder counts filled in");
                }
                Task::none()
            }
            Message::Scrolled(y, h) => {
                self.scroll_y = y;
                self.viewport_h = h;
                if self.marquee.as_ref().is_some_and(|m| m.active) {
                    self.apply_marquee_selection();
                }
                Task::none()
            }
            Message::Resized(size) => {
                self.width = size.width;
                self.height = size.height;
                Task::none()
            }
            Message::NewWindow => self.update(Message::OpenInWindow(self.dir.clone())),
            Message::OpenInWindow(dir) => {
                if let Ok(exe) = std::env::current_exe() {
                    if let Ok(mut child) = std::process::Command::new(exe).arg(&dir).spawn() {
                        std::thread::spawn(move || child.wait());
                    }
                }
                Task::none()
            }
            Message::Close => {
                crossdrag::stop();
                iced::exit()
            }
            Message::Act(action) => {
                if matches!(action, Action::Context(_)) {
                    self.marquee = None;
                }
                self.act(action)
            }
            Message::CursorAt(p) => {
                self.cursor = p;
                if let Some(m) = &mut self.marquee {
                    if m.update_cursor(p) {
                        self.apply_marquee_selection();
                    }
                    return Task::none();
                }
                self.moved();
                self.leave_window();
                Task::none()
            }
            Message::MarqueeStart(viewport, local) => {
                self.drag = None;
                self.pending_open = None;
                self.last_click = None;
                let mode = marquee::Mode::from_modifiers(self.modifiers.control(), self.modifiers.shift());
                self.marquee = Some(marquee::Marquee::start(
                    viewport,
                    local,
                    self.scroll_y,
                    self.selected.clone(),
                    self.anchor,
                    mode,
                ));
                Task::none()
            }
            Message::MarqueeScrollTick => {
                let next = self.marquee.as_ref().filter(|m| m.active).and_then(|m| {
                    let layout = self.marquee_layout(m.viewport);
                    m.step_scroll(self.scroll_y, &layout)
                });
                if let Some(y) = next {
                    self.scroll_y = y;
                    self.apply_marquee_selection();
                    return iced::widget::operation::scroll_to(VIEW_ID, iced::widget::scrollable::AbsoluteOffset { x: 0.0, y });
                }
                Task::none()
            }
            Message::TouchDown(p) => {
                self.cursor = p;
                if let Some(d) = &mut self.drag {
                    if !d.active {
                        d.start = p;
                    }
                }
                if let Some((_, _, pos)) = &mut self.last_click {
                    *pos = p;
                }
                Task::none()
            }
            Message::Dnd(dnd::Dnd::Released) if self.marquee.is_some() => {
                self.finish_marquee();
                Task::none()
            }
            Message::Dnd(event) => self.dnd(event),
            Message::Opened(id) => iced::window::run(id, crossdrag::attach).map(|_| Message::CrossAttached),
            Message::CrossAttached => Task::none(),
            Message::Cross(event) => self.cross(event),
            Message::Under(spots, found) => {
                self.hover(found.and_then(|i| spots.get(i)));
                Task::none()
            }
            Message::Net(action) => self.net(action),
            Message::Mark(m) => self.mark(m),
            Message::Stop => {
                if let Some((_, dir, _)) = self.pending.take() {
                    self.notice(format!("Stopped opening \u{201c}{}\u{201d}.", view::folder_name(&dir)));
                }
                self.stop_search();
                Task::none()
            }
            Message::Tab(m) => self.tab_msg(m),
            Message::Find(f) => self.find(f),
            Message::EscapeCaptured => {
                if self.cancel_marquee() {
                    return Task::none();
                }
                if self.renaming.is_some() {
                    self.renaming = None;
                }
                if self.location.is_some() {
                    self.location = None;
                }
                if self.search.is_some() {
                    return self.end_search();
                }
                Task::none()
            }
            Message::About => {
                self.notice(about_line(&os_release()));
                Task::none()
            }
        }
    }

    fn title(&self) -> String {
        match &self.search {
            Some(s) if s.shown => format!("Search for \u{201c}{}\u{201d}", s.asked),
            _ => view::folder_name(&self.dir),
        }
    }

    /// Something is still on its way: a place from GIO, or search results.
    pub fn loading(&self) -> bool {
        self.pending.as_ref().is_some_and(|(_, dir, _)| *dir != Path::new(places::NETWORK)) || self.search.as_ref().is_some_and(|q| q.running)
    }

    /// Where Up goes, if anywhere.
    pub fn parent(&self) -> Option<PathBuf> {
        places::parent(&self.dir)
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            keyboard::listen().map(Message::Key),
            iced::event::listen_with(|event, status, _| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => Some(Message::CursorAt(position)),
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left | iced::mouse::Button::Middle)) => {
                    Some(Message::Dnd(dnd::Dnd::Released))
                }
                iced::Event::Touch(iced::touch::Event::FingerPressed { position, .. }) => Some(Message::TouchDown(position)),
                iced::Event::Touch(iced::touch::Event::FingerMoved { position, .. }) => Some(Message::CursorAt(position)),
                iced::Event::Touch(iced::touch::Event::FingerLifted { .. } | iced::touch::Event::FingerLost { .. }) => {
                    Some(Message::Dnd(dnd::Dnd::Released))
                }
                iced::Event::Keyboard(keyboard::Event::KeyPressed { key: Key::Named(Named::Escape), .. })
                    if status == iced::event::Status::Captured =>
                {
                    Some(Message::EscapeCaptured)
                }
                _ => None,
            }),
            iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::Tick),
            if self.marquee.as_ref().is_some_and(|m| m.active) {
                iced::time::every(std::time::Duration::from_millis(16)).map(|_| Message::MarqueeScrollTick)
            } else {
                Subscription::none()
            },
            iced::window::open_events().map(Message::Opened),
            iced::window::close_requests().map(|_| Message::Close),
            if crossdrag::attached() {
                Subscription::run(crossdrag::events).map(Message::Cross)
            } else {
                Subscription::none()
            },
            iced::window::resize_events().map(|(_, size)| Message::Resized(size)),
        ])
    }

    fn theme(&self) -> Theme {
        style::theme()
    }
}

/// Test-only (`tests/strider-net.sh`): `FELLOWSHIP_FILES_TEST_ASK=password`
/// shows the password prompt a Windows share would, for a machine with no
/// SMB backend to ask for real. Its answer goes to no operation.
fn test_ask() -> Task<Message> {
    if std::env::var("FELLOWSHIP_FILES_TEST_ASK").as_deref() != Ok("password") {
        return Task::none();
    }
    let ask = gvfs::PasswordAsk {
        id: u64::MAX,
        message: "Password required for share media on nas.local".into(),
        user: String::new(),
        domain: "WORKGROUP".into(),
        need_user: true,
        need_domain: true,
        anonymous_ok: true,
        server: "smb://nas.local".into(),
    };
    Task::done(Message::Net(net::Net::Gio(gvfs::Event::AskPassword(ask))))
}

/// Open a file in the app the system chose for its type.
fn open_with_default(path: &Path) {
    for (program, args) in [("gio", vec!["open"]), ("xdg-open", vec![])] {
        if let Ok(mut child) = std::process::Command::new(program).args(&args).arg(path).spawn() {
            std::thread::spawn(move || child.wait());
            return;
        }
    }
    tracing::warn!("neither gio nor xdg-open could open {}", path.display());
}

/// The size a new window opens at: wider with larger text, so the list's
/// Size, Type and Date columns leave the names room (Text and fonts).
fn window_size() -> Size {
    let scale = fellowship_theme::fonts::scale().max(1.0);
    Size::new((1100.0 * scale).min(1600.0), (720.0 * scale).min(1000.0))
}

fn main() -> iced::Result {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    // At login and logout (`strider-network.service`), without a window.
    if std::env::args().nth(1).as_deref() == Some("--tidy-network") {
        links::tidy(std::env::args().nth(2).as_deref() == Some("all"));
        return Ok(());
    }
    links::reload();
    let mut window = iced::window::Settings {
        size: window_size(),
        min_size: Some(Size::new(560.0, 360.0)),
        // Asked for, so dragging between programs can stop first.
        exit_on_close_request: false,
        ..Default::default()
    };
    window.platform_specific.application_id = "org.fellowship.Files".into();
    iced::application(Files::boot, Files::update, view::view)
        .title(Files::title)
        .theme(Files::theme)
        .default_font(iced::Font::with_name(fellowship_theme::fonts::interface()))
        .subscription(Files::subscription)
        .window(window)
        .run()
}

/// The system's os-release: `/usr/lib/os-release`, which FellowshipOS's
/// `fellowship-release` writes, else `/etc/os-release`.
fn os_release() -> String {
    std::fs::read_to_string("/usr/lib/os-release").or_else(|_| std::fs::read_to_string("/etc/os-release")).unwrap_or_default()
}

/// The About line: the FellowshipOS release from os-release (its `ID` and
/// `IMAGE_VERSION`), so Strider needs nothing of the desktop's to say it, and
/// on another system no FellowshipOS release at all.
fn about_line(os_release: &str) -> String {
    let field = |key: &str| {
        os_release.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('=').map(|v| v.trim().trim_matches('"').to_string()))
    };
    match (field("ID").as_deref(), field("IMAGE_VERSION")) {
        (Some("fellowshipos"), Some(version)) if !version.is_empty() => {
            format!("Strider, from FellowshipOS {version}: old Nautilus's way of working, rebuilt.")
        }
        (Some("fellowshipos"), _) => "Strider, from FellowshipOS: old Nautilus's way of working, rebuilt.".into(),
        _ => "Strider: old Nautilus's way of working, rebuilt.".into(),
    }
}

#[cfg(test)]
mod about_tests {
    use super::about_line;

    #[test]
    fn about_names_the_fellowshipos_release_only_on_fellowshipos() {
        let ours = "PRETTY_NAME=\"FellowshipOS Desktop 0.13.1 (The Shire)\"\nID=fellowshipos\nIMAGE_VERSION=\"0.13.1\"\nVERSION_ID=\"13\"\n";
        assert_eq!(about_line(ours), "Strider, from FellowshipOS 0.13.1: old Nautilus's way of working, rebuilt.");
        let ubuntu = "PRETTY_NAME=\"Ubuntu 26.04.1 LTS\"\nID=ubuntu\nVERSION_ID=\"26.04\"\n";
        assert_eq!(about_line(ubuntu), "Strider: old Nautilus's way of working, rebuilt.");
        assert_eq!(about_line(""), "Strider: old Nautilus's way of working, rebuilt.");
    }
}
