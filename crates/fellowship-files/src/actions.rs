//! What Strider does to files: new folders, renaming in place, copy, cut and
//! paste, the Trash, deleting for good, undo and redo, right-click menus and
//! Properties (milestone 2); Open With and permissions (milestone 3). The
//! heavy work runs in `ops`; this is the window's side of it.

use std::path::{Path, PathBuf};

use iced::Task;

use crate::ops::{self, Answer, Job, Record};
use crate::{Files, Message, apps, folder, perms, places, trash};

pub const RENAME_ID: &str = "rename";
pub const OPEN_WITH_ID: &str = "open-with";
const CLIPBOARD_HEAD: &str = "x-special/nautilus-clipboard";
const UNDO_LIMIT: usize = 50;

#[derive(Debug, Clone)]
pub enum Action {
    NewFolder,
    NewFile { stem: &'static str, ext: &'static str },
    NewFromTemplate(PathBuf),
    StartRename,
    RenameEdit(String),
    RenameCommit,
    RenameCancel,
    Copy,
    Cut,
    Paste,
    PasteInto(PathBuf),
    Pasted(Option<String>, PathBuf),
    Duplicate,
    MakeLink,
    CopyPath,
    Trash,
    /// Delete for good: asks first.
    Delete,
    Restore,
    EmptyTrash,
    Confirm(bool),
    Undo,
    Redo,
    Op(ops::Event),
    CancelOp(u64),
    ConflictAnswer(Answer),
    ConflictName(String),
    ConflictAll(bool),
    /// Right-click on an item (by index) or on empty space.
    Context(Option<usize>),
    /// Hover/open or close a flyout submenu inside the open context menu.
    ContextSubmenu(Option<usize>),
    CloseContext,
    Properties,
    PropertiesTotal(PathBuf, u64, u64),
    CloseProperties,
    PropertiesTab(Tab),
    Perm(PermEdit),
    /// Open the selected files in an app, by its desktop id.
    OpenWith(String),
    OpenWithOther,
    /// A terminal in a folder.
    Terminal(PathBuf),
    /// The selected file in an editor in a terminal, or run in one.
    TerminalOpen(PathBuf),
    TerminalRun(PathBuf),
    OpenWithFilter(String),
    OpenWithPick(String),
    OpenWithRemember(bool),
    OpenWithChosen,
    OpenWithCancel,
    /// From Properties' Open With tab: this app opens the type from now on.
    SetDefaultApp(String),
    /// Right-click on a place or bookmark in the side pane.
    PlaceMenu(PathBuf, bool),
    /// Properties of a folder named outright (a place in the side pane).
    PropertiesOf(PathBuf),
    ExtractHere,
    CompressOpen,
    CompressName(String),
    CompressFormat(crate::archive::Format),
    CompressCreate,
    CompressCancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Basic,
    Permissions,
    OpenWith,
}

#[derive(Debug, Clone)]
pub enum PermEdit {
    Access(perms::Class, perms::Access),
    Group(u32),
    Exec(bool),
    /// For "Apply Permissions to Enclosed Files": what files inside get.
    FileAccess(perms::Class, perms::Access),
    ApplyEnclosed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Do,
    Undo,
    Redo,
}

pub enum Confirm {
    Delete(Vec<PathBuf>),
    EmptyTrash(Vec<PathBuf>),
    /// Move to Trash where there's none (a share): delete for good instead?
    NoTrash(Vec<PathBuf>),
    /// Undo would trash what it made, where there's no Trash: delete it
    /// for good instead? (What it was made from is untouched.)
    UndoNoTrash(Vec<ops::Snapshot>, &'static str),
}

pub struct ConflictPrompt {
    pub conflict: ops::Conflict,
    pub reply: ops::Reply,
    pub name: String,
    pub all: bool,
}

pub struct Properties {
    pub path: PathBuf,
    /// For a folder: items and bytes inside, counted in the background.
    pub total: Option<(u64, u64)>,
    pub tab: Tab,
    /// A folder's "File access" levels, passed on to the files inside by
    /// "Apply Permissions to Enclosed Files".
    pub file_access: [Option<perms::Access>; 3],
}

/// What can't be done in a place that isn't a folder on disk.
const NOT_HERE: &str = "This lists places, not files: open one to work with what\u{2019}s inside.";

/// Plain-text paths joined by newlines, for "Copy Path".
pub fn paths_clipboard_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")
}

/// How a file list travels on the clipboard: Nautilus's own text form, so
/// Strider windows (each its own program) and Nautilus understand each other.
pub fn clipboard_text(cut: bool, paths: &[PathBuf]) -> String {
    let mut out = format!("{CLIPBOARD_HEAD}\n{}\n", if cut { "cut" } else { "copy" });
    for p in paths {
        out.push_str(&crate::thumbs::uri(p));
        out.push('\n');
    }
    out
}

/// On Wayland a copy lives in the program that made it, so closing the
/// Strider window you copied from would lose it. Strider also leaves the list
/// here (this session only), and Paste uses it when the clipboard is empty.
fn kept_clipboard() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("strider-clipboard"))
}

fn keep_clipboard(text: &str) {
    if let Some(f) = kept_clipboard() {
        let _ = std::fs::write(f, text);
    }
}

pub fn parse_clipboard(text: &str) -> Option<(bool, Vec<PathBuf>)> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next()?;
    let (cut, rest): (bool, Vec<&str>) = if first == CLIPBOARD_HEAD {
        let mode = lines.next()?;
        (mode == "cut", lines.collect())
    } else {
        // Plain paths or file URIs, one per line, from anywhere else.
        (false, std::iter::once(first).chain(lines).collect())
    };
    let paths: Vec<PathBuf> = rest
        .iter()
        .filter_map(|l| match l.strip_prefix("file://") {
            Some(p) => Some(PathBuf::from(places::decode(p))),
            None if l.starts_with('/') => Some(PathBuf::from(l)),
            None => None,
        })
        .filter(|p| p.symlink_metadata().is_ok())
        .collect();
    (!paths.is_empty()).then_some((cut, paths))
}

impl Files {
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.visible.iter().zip(&self.selected).filter(|(_, s)| **s).map(|(e, _)| e.path.clone()).collect()
    }

    fn in_terminal(&mut self, path: &Path, open: fn(&Path) -> Result<(), String>) -> Task<Message> {
        let done = match crate::terminal::local(path) {
            Some(path) => open(&path),
            None => Err("A terminal can\u{2019}t go there: it isn\u{2019}t on this computer.".into()),
        };
        if let Err(why) = done {
            self.notice(why);
        }
        Task::none()
    }

    pub fn in_trash(&self) -> bool {
        trash::is_trash_folder(&self.dir)
    }

    pub fn run_job(&mut self, job: Job, direction: Direction) -> Task<Message> {
        self.ops_id += 1;
        let (running, rx) = ops::start(self.ops_id, job);
        self.directions.insert(running.id, direction);
        self.running.push(running);
        Task::run(rx, |e| Message::Act(Action::Op(e)))
    }

    /// Something done here, for Undo.
    pub fn remember_record(&mut self, record: Record) {
        self.remember(record, Direction::Do);
    }

    fn remember(&mut self, record: Record, direction: Direction) {
        match direction {
            Direction::Do => {
                self.undo.push(record);
                self.redo.clear();
            }
            Direction::Undo => self.redo.push(record),
            Direction::Redo => self.undo.push(record),
        }
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
    }

    fn select_path(&mut self, path: &Path) -> Task<Message> {
        match self.visible.iter().position(|e| e.path == path) {
            Some(i) => self.select_index(i),
            None => Task::none(),
        }
    }

    pub fn act(&mut self, action: Action) -> Task<Message> {
        let changes_files = matches!(
            action,
            Action::NewFolder | Action::NewFile { .. } | Action::NewFromTemplate(_) | Action::StartRename | Action::Copy | Action::Cut | Action::Paste | Action::PasteInto(_) | Action::Duplicate | Action::MakeLink | Action::Trash | Action::Delete | Action::Restore | Action::Properties
                | Action::ExtractHere | Action::CompressOpen
        );
        // Properties of a drive, share or server listed in Computer or Network.
        if matches!(action, Action::Properties) && self.is_remote() {
            if let Some(path) = self.selected_paths().first().cloned() {
                return self.place_properties(crate::placeprops::Of::Place(path));
            }
        }
        if changes_files && self.is_remote() {
            let why = self.remote_note.clone().unwrap_or_else(|| NOT_HERE.to_string());
            self.notice(why);
            return Task::none();
        }
        match action {
            Action::NewFolder => {
                if self.in_trash() {
                    self.notice("Folders can't be created in the Trash.");
                    return Task::none();
                }
                match ops::new_folder(&self.dir) {
                    Ok((path, record)) => {
                        self.remember(record, Direction::Do);
                        let _ = self.reload();
                        let select = self.select_path(&path);
                        Task::batch([select, self.act(Action::StartRename)])
                    }
                    Err(e) => {
                        self.notice(e);
                        Task::none()
                    }
                }
            }
            Action::NewFile { stem, ext } => {
                if self.in_trash() {
                    self.notice("Files can't be created in the Trash.");
                    return Task::none();
                }
                match ops::new_file(&self.dir, stem, ext) {
                    Ok((path, record)) => {
                        self.remember(record, Direction::Do);
                        let _ = self.reload();
                        let select = self.select_path(&path);
                        Task::batch([select, self.act(Action::StartRename)])
                    }
                    Err(e) => {
                        self.notice(e);
                        Task::none()
                    }
                }
            }
            Action::NewFromTemplate(template) => {
                if self.in_trash() {
                    self.notice("Files can't be created in the Trash.");
                    return Task::none();
                }
                match ops::new_from_template(&self.dir, &template) {
                    Ok((path, record)) => {
                        self.remember(record, Direction::Do);
                        let _ = self.reload();
                        let select = self.select_path(&path);
                        Task::batch([select, self.act(Action::StartRename)])
                    }
                    Err(e) => {
                        self.notice(e);
                        Task::none()
                    }
                }
            }
            Action::StartRename => {
                let Some(path) = self.selected_paths().first().cloned() else { return Task::none() };
                if self.in_trash() {
                    self.notice("Items in the Trash can't be renamed; restore them first.");
                    return Task::none();
                }
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                // Select the name without its extension, as old Nautilus did.
                let stem = match name.rfind('.') {
                    Some(dot) if dot > 0 && !path.is_dir() => name[..dot].chars().count(),
                    _ => name.chars().count(),
                };
                self.renaming = Some((path, name));
                Task::batch([
                    iced::widget::operation::focus(RENAME_ID),
                    iced::widget::operation::select_range(RENAME_ID, 0, stem),
                ])
            }
            Action::RenameEdit(v) => {
                if let Some((_, name)) = &mut self.renaming {
                    *name = v;
                }
                Task::none()
            }
            Action::RenameCommit => {
                let Some((path, name)) = self.renaming.take() else { return Task::none() };
                match ops::rename(&path, &name) {
                    Ok(record) => {
                        let to = match &record {
                            Record::Moved(v) => v[0].1.clone(),
                            _ => path.clone(),
                        };
                        self.remember(record, Direction::Do);
                        let _ = self.reload();
                        self.select_path(&to)
                    }
                    Err(e) => {
                        if !e.is_empty() {
                            self.notice(e);
                        }
                        Task::none()
                    }
                }
            }
            Action::RenameCancel => {
                self.renaming = None;
                Task::none()
            }
            Action::Copy | Action::Cut => {
                let paths = self.selected_paths();
                if paths.is_empty() {
                    return Task::none();
                }
                let cut = matches!(action, Action::Cut);
                let n = paths.len();
                self.notice(format!("{} {} — paste them with Ctrl+V.", if cut { "Cut" } else { "Copied" }, if n == 1 { "1 item".to_string() } else { format!("{n} items") }));
                let text = clipboard_text(cut, &paths);
                keep_clipboard(&text);
                iced::clipboard::write(text)
            }
            Action::Paste => {
                let dest = self.dir.clone();
                iced::clipboard::read().map(move |t| Message::Act(Action::Pasted(t, dest.clone())))
            }
            Action::PasteInto(dest) => {
                if self.in_trash() || trash::is_trash_folder(&dest) {
                    self.notice("Things can't be pasted into the Trash.");
                    return Task::none();
                }
                if !dest.is_dir() {
                    self.notice("That folder is no longer there.");
                    return Task::none();
                }
                iced::clipboard::read().map(move |t| Message::Act(Action::Pasted(t, dest.clone())))
            }
            Action::Pasted(text, dest) => {
                let text = match text.filter(|t| !t.trim().is_empty()) {
                    Some(t) => Some(t),
                    None => kept_clipboard().and_then(|f| std::fs::read_to_string(f).ok()),
                };
                let Some((cut, paths)) = text.as_deref().and_then(parse_clipboard) else {
                    self.notice("There's nothing to paste.");
                    return Task::none();
                };
                if self.in_trash() || trash::is_trash_folder(&dest) {
                    self.notice("Things can't be pasted into the Trash.");
                    return Task::none();
                }
                if !dest.is_dir() {
                    self.notice("That folder is no longer there.");
                    return Task::none();
                }
                if cut {
                    // A cut is used up by its paste.
                    keep_clipboard("");
                    Task::batch([self.run_job(Job::Move { sources: paths, dest }, Direction::Do), iced::clipboard::write(String::new())])
                } else {
                    self.run_job(Job::Copy { sources: paths, dest }, Direction::Do)
                }
            }
            Action::Duplicate => {
                let paths = self.selected_paths();
                if paths.is_empty() || self.in_trash() {
                    return Task::none();
                }
                self.run_job(Job::Duplicate(paths), Direction::Do)
            }
            Action::MakeLink => {
                let paths = self.selected_paths();
                if paths.is_empty() || self.in_trash() {
                    return Task::none();
                }
                let (record, errors) = ops::link_in_place(&paths);
                if let Some(r) = record {
                    self.remember(r, Direction::Do);
                }
                if let Some(e) = errors.first() {
                    self.notice(e.clone());
                }
                self.reload()
            }
            Action::CopyPath => {
                let paths = self.selected_paths();
                if paths.is_empty() {
                    return Task::none();
                }
                let n = paths.len();
                let text = paths_clipboard_text(&paths);
                self.notice(if n == 1 { "Copied path to clipboard.".to_string() } else { format!("Copied {n} paths to clipboard.") });
                iced::clipboard::write(text)
            }
            Action::Trash => {
                let paths = self.selected_paths();
                if paths.is_empty() {
                    return Task::none();
                }
                if self.in_trash() {
                    return self.act(Action::Delete);
                }
                if paths.iter().any(|p| !trash::has_trash(p)) {
                    self.confirm = Some(Confirm::NoTrash(paths));
                    return Task::none();
                }
                self.run_job(Job::Trash(paths), Direction::Do)
            }
            Action::Delete => {
                let paths = self.selected_paths();
                if !paths.is_empty() {
                    self.confirm = Some(Confirm::Delete(paths));
                }
                Task::none()
            }
            Action::Restore => {
                let paths = self.selected_paths();
                if paths.is_empty() || !self.in_trash() {
                    return Task::none();
                }
                self.run_job(Job::Restore(paths), Direction::Do)
            }
            Action::EmptyTrash => {
                let items = if self.in_trash() && !self.is_remote() {
                    std::fs::read_dir(&self.dir)
                        .map(|r| r.flatten().map(|e| e.path()).collect::<Vec<_>>())
                        .unwrap_or_default()
                } else {
                    trash::home_items()
                };
                if items.is_empty() {
                    self.notice("The Trash is already empty.");
                } else {
                    self.confirm = Some(Confirm::EmptyTrash(items));
                }
                Task::none()
            }
            Action::Confirm(yes) => match self.confirm.take() {
                Some(Confirm::Delete(paths) | Confirm::EmptyTrash(paths) | Confirm::NoTrash(paths)) if yes => self.run_job(Job::Delete(paths), Direction::Do),
                Some(Confirm::UndoNoTrash(snaps, _)) if yes => {
                    // The undo record is used up: deleted for good can't be redone.
                    self.undo.pop();
                    self.run_job(Job::DeleteVerified(snaps), Direction::Undo)
                }
                _ => Task::none(),
            },
            Action::Undo => match self.undo.last() {
                Some(record) if !undo_has_trash(record).is_empty() => {
                    let snaps = undo_has_trash(record);
                    self.confirm = Some(Confirm::UndoNoTrash(snaps, record.label()));
                    Task::none()
                }
                Some(_) => {
                    let record = self.undo.pop().unwrap();
                    self.run_job(Job::Reverse(record), Direction::Undo)
                }
                None => {
                    self.notice("There's nothing to undo.");
                    Task::none()
                }
            },
            Action::Redo => match self.redo.pop() {
                Some(record) => self.run_job(Job::Reverse(record), Direction::Redo),
                None => {
                    self.notice("There's nothing to redo.");
                    Task::none()
                }
            },
            Action::Op(event) => self.op_event(event),
            Action::ExtractHere => {
                let archives: Vec<PathBuf> = self.selected_paths().into_iter().filter(|p| !p.is_dir() && crate::archive::is_archive(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())).collect();
                if archives.is_empty() || self.in_trash() {
                    self.notice("Choose an archive (a .zip, .tar.gz, .7z\u{2026}) to extract.");
                    return Task::none();
                }
                self.run_job(Job::Extract(archives), Direction::Do)
            }
            Action::CompressOpen => {
                let sources = self.selected_paths();
                if sources.is_empty() || self.in_trash() {
                    self.notice("Choose what to compress first.");
                    return Task::none();
                }
                let first_parent = sources[0].parent().map(Path::to_path_buf);
                if sources.iter().any(|p| p.parent().map(Path::to_path_buf) != first_parent) {
                    self.notice("Compress items from one folder at a time.");
                    return Task::none();
                }
                self.compress = Some(crate::archive::CompressForm::new(sources));
                Task::batch([iced::widget::operation::focus(crate::archive::COMPRESS_ID), iced::widget::operation::select_all(crate::archive::COMPRESS_ID)])
            }
            Action::CompressName(v) => {
                if let Some(f) = &mut self.compress {
                    f.name = v;
                    f.error = None;
                }
                Task::none()
            }
            Action::CompressFormat(fmt) => {
                if let Some(f) = &mut self.compress {
                    f.format = fmt;
                    f.error = None;
                }
                Task::none()
            }
            Action::CompressCreate => {
                let Some(f) = &mut self.compress else { return Task::none() };
                match f.target() {
                    Ok(target) => {
                        let job = Job::Compress { sources: f.sources.clone(), target, format: f.format };
                        self.compress = None;
                        self.run_job(job, Direction::Do)
                    }
                    Err(why) => {
                        f.error = Some(why);
                        Task::none()
                    }
                }
            }
            Action::CompressCancel => {
                self.compress = None;
                Task::none()
            }
            Action::CancelOp(id) => {
                if let Some(r) = self.running.iter().find(|r| r.id == id) {
                    r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                Task::none()
            }
            Action::ConflictAnswer(answer) => {
                if let Some(prompt) = self.conflict.take() {
                    let answer = match answer {
                        Answer::Rename(_) => Answer::Rename(prompt.name.clone()),
                        other => other,
                    };
                    let _ = prompt.reply.0.send((answer, prompt.all));
                }
                Task::none()
            }
            Action::ConflictName(v) => {
                if let Some(p) = &mut self.conflict {
                    p.name = v;
                }
                Task::none()
            }
            Action::ConflictAll(on) => {
                if let Some(p) = &mut self.conflict {
                    p.all = on;
                }
                Task::none()
            }
            Action::Context(item) => {
                self.menu = None;
                self.context_submenu = None;
                if let Some(i) = select_for_context(&mut self.selected, item) {
                    let _ = self.select_index(i);
                }
                if item.is_none() {
                    self.templates = places::templates();
                }
                self.context = Some((item, self.cursor));
                fellowship_focus::next_in(iced::widget::Id::new("strider-context-menu"))
            }
            Action::ContextSubmenu(idx) => {
                self.context_submenu = idx;
                Task::none()
            }
            Action::CloseContext => {
                self.context = None;
                self.context_submenu = None;
                self.place_menu = None;
                Task::none()
            }
            Action::PlaceMenu(path, mark) => {
                self.menu = None;
                self.context = None;
                self.context_submenu = None;
                self.place_menu = Some((path, mark, self.cursor));
                Task::none()
            }
            Action::Properties => {
                let path = self.selected_paths().first().cloned().unwrap_or_else(|| self.dir.clone());
                self.act(Action::PropertiesOf(path))
            }
            Action::PropertiesOf(path) => {
                let file_access = match perms::facts(&path) {
                    Some(f) if f.folder => perms::Class::ALL.map(|c| perms::Access::of(perms::class_bits(f.mode, c) & 6, false)),
                    _ => [None; 3],
                };
                self.properties = Some(Properties { path: path.clone(), total: None, tab: Tab::Basic, file_access });
                if path.is_dir() {
                    let (tx, rx) = iced::futures::channel::oneshot::channel();
                    let p = path.clone();
                    std::thread::spawn(move || {
                        let mut items = 0u64;
                        let mut bytes = 0u64;
                        fn walk(dir: &Path, items: &mut u64, bytes: &mut u64) {
                            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                                *items += 1;
                                match e.metadata() {
                                    Ok(m) if m.is_dir() && !e.file_type().map(|t| t.is_symlink()).unwrap_or(false) => walk(&e.path(), items, bytes),
                                    Ok(m) => *bytes += m.len(),
                                    Err(_) => {}
                                }
                            }
                        }
                        walk(&p, &mut items, &mut bytes);
                        let _ = tx.send((p, items, bytes));
                    });
                    return Task::perform(async move { rx.await.ok() }, |r| match r {
                        Some((p, i, b)) => Message::Act(Action::PropertiesTotal(p, i, b)),
                        None => Message::Act(Action::CloseContext),
                    });
                }
                Task::none()
            }
            Action::PropertiesTotal(path, items, bytes) => {
                if let Some(p) = &mut self.properties {
                    if p.path == path {
                        p.total = Some((items, bytes));
                    }
                }
                Task::none()
            }
            Action::CloseProperties => {
                self.properties = None;
                Task::none()
            }
            Action::PropertiesTab(tab) => {
                if let Some(p) = &mut self.properties {
                    p.tab = tab;
                }
                Task::none()
            }
            Action::Perm(edit) => self.perm(edit),
            Action::OpenWith(app) => {
                if let Some(first) = self.selected_paths().first() {
                    self.note_view(first);
                }
                let uris: Vec<String> = self.selected_paths().iter().map(|p| apps::uri(p)).collect();
                if !uris.is_empty() {
                    self.notice(format!("Opening {}\u{2026}", if uris.len() == 1 { "it".to_string() } else { format!("{} items", uris.len()) }));
                    self.gio.send(crate::gvfs::Command::Launch { app, uris });
                }
                Task::none()
            }
            Action::Terminal(path) => self.in_terminal(&path, crate::terminal::open_folder),
            Action::TerminalOpen(path) => self.in_terminal(&path, crate::terminal::open_file),
            Action::TerminalRun(path) => self.in_terminal(&path, crate::terminal::run_file),
            Action::OpenWithOther => {
                let paths = self.selected_paths();
                let Some(first) = paths.first() else { return Task::none() };
                let mime = self.visible.iter().find(|e| &e.path == first).map(|e| e.mime.clone()).unwrap_or_default();
                self.open_with = Some(apps::Chooser { mime, paths, apps: apps::all(), filter: String::new(), chosen: None, remember: false });
                iced::widget::operation::focus(OPEN_WITH_ID)
            }
            Action::OpenWithFilter(v) => {
                if let Some(c) = &mut self.open_with {
                    c.filter = v;
                }
                Task::none()
            }
            Action::OpenWithPick(id) => {
                if let Some(c) = &mut self.open_with {
                    c.chosen = Some(id);
                }
                Task::none()
            }
            Action::OpenWithRemember(on) => {
                if let Some(c) = &mut self.open_with {
                    c.remember = on;
                }
                Task::none()
            }
            Action::OpenWithChosen => {
                let Some(c) = self.open_with.take() else { return Task::none() };
                let Some(app) = c.chosen else { return Task::none() };
                if c.remember {
                    if let Err(e) = apps::set_default(&app, &c.mime) {
                        self.notice(e);
                    }
                    self.apps.clear();
                }
                if let Some(first) = c.paths.first() {
                    self.note_view(first);
                }
                let uris = c.paths.iter().map(|p| apps::uri(p)).collect();
                self.gio.send(crate::gvfs::Command::Launch { app, uris });
                Task::none()
            }
            Action::OpenWithCancel => {
                self.open_with = None;
                Task::none()
            }
            Action::SetDefaultApp(app) => {
                let Some(p) = &self.properties else { return Task::none() };
                let mime = self.mime_of(&p.path.clone());
                match apps::set_default(&app, &mime) {
                    Ok(()) => self.apps.clear(),
                    Err(e) => self.notice(e),
                }
                Task::none()
            }
        }
    }

    /// An item's type, as the view knows it.
    pub fn mime_of(&self, path: &Path) -> String {
        if path.is_dir() {
            return crate::mime::DIRECTORY.to_string();
        }
        let exec = perms::facts(path).is_some_and(|f| perms::executable(f.mode));
        self.mime.guess(&path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), exec)
    }

    /// A change on the Permissions tab: made at once, as in old Nautilus,
    /// and undoable.
    fn perm(&mut self, edit: PermEdit) -> Task<Message> {
        let Some(p) = &mut self.properties else { return Task::none() };
        let path = p.path.clone();
        let Some(f) = perms::facts(&path) else { return Task::none() };
        if !f.mine {
            self.notice("Only the owner can change these permissions.");
            return Task::none();
        }
        let before = (f.mode, f.gid);
        let after = match edit {
            PermEdit::Access(class, level) => (perms::with_access(f.mode, class, level, f.folder), f.gid),
            PermEdit::Group(gid) => (f.mode, gid),
            PermEdit::Exec(on) => (perms::with_exec(f.mode, on), f.gid),
            PermEdit::FileAccess(class, level) => {
                p.file_access[class.index()] = Some(level);
                return Task::none();
            }
            PermEdit::ApplyEnclosed => {
                let folders = perms::Class::ALL.map(|c| perms::Access::of(perms::class_bits(f.mode, c), true));
                let files = p.file_access;
                let job = Job::Enclosed { root: path, folders, files, gid: f.gid };
                return self.run_job(job, Direction::Do);
            }
        };
        if after == before {
            return Task::none();
        }
        match perms::apply(&path, after.0, after.1) {
            Ok(()) => self.remember(Record::Permissions(vec![perms::Change { path, before, after }]), Direction::Do),
            Err(e) => self.notice(e),
        }
        Task::none()
    }

    fn op_event(&mut self, event: ops::Event) -> Task<Message> {
        match event {
            ops::Event::Progress { id, done, total, now } => {
                if let Some(r) = self.running.iter_mut().find(|r| r.id == id) {
                    r.done = done;
                    r.total = total;
                    r.now = now;
                }
                Task::none()
            }
            ops::Event::Ask { conflict, reply, .. } => {
                let name = conflict.suggestion.clone();
                self.conflict = Some(ConflictPrompt { conflict, reply, name, all: false });
                Task::none()
            }
            ops::Event::Finished { id, record, errors, cancelled, .. } => {
                let direction = self.directions.remove(&id).unwrap_or(Direction::Do);
                let title = self.running.iter().find(|r| r.id == id).map(|r| r.title.clone()).unwrap_or_default();
                self.running.retain(|r| r.id != id);
                if let Some(record) = record {
                    self.remember(record, direction);
                }
                tracing::info!(target: "files::ops", id, title = %title, errors = errors.len(), cancelled, "operation finished");
                if let Some(first) = errors.first() {
                    let more = if errors.len() > 1 { format!(" (and {} more problems)", errors.len() - 1) } else { String::new() };
                    self.notice(format!("{first}{more}"));
                } else if cancelled {
                    self.notice(format!("{title} was cancelled."));
                }
                self.reload()
            }
        }
    }
}

/// Decide how a right-click changes selection: keep the full group when
/// right-clicking an already-selected item, select a newly clicked item, or
/// clear selection on empty space.
fn select_for_context(selected: &mut [bool], item: Option<usize>) -> Option<usize> {
    match item {
        Some(i) => (!selected.get(i).copied().unwrap_or(false)).then_some(i),
        None => {
            selected.fill(false);
            None
        }
    }
}

/// What undoing a record would move to the Trash, if any unchanged item is
/// where there's no Trash: those need asking about first.
fn undo_has_trash(record: &Record) -> Vec<ops::Snapshot> {
    let made: Vec<ops::Snapshot> = match record {
        Record::Copied(v) | Record::Restored(v) | Record::Linked(v) | Record::Made(v, _) => v.clone(),
        Record::Created(s, _) => vec![s.clone()],
        _ => return Vec::new(),
    };
    if made.iter().any(|s| s.verify().is_ok() && !trash::has_trash(&s.path)) { made } else { Vec::new() }
}

/// The folder an item's Properties call its "volume": the mount point.
pub fn mount_point(path: &Path) -> String {
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    mounts
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(|m| m.replace("\\040", " "))
        .filter(|m| canonical.starts_with(m))
        .max_by_key(|m| m.len())
        .unwrap_or_else(|| "/".into())
}

/// For the Properties window: "12 items, totalling 4.2 MB".
pub fn totals(items: u64, bytes: u64) -> String {
    format!("{} item{}, totalling {}", items, if items == 1 { "" } else { "s" }, folder::size_text(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_round_trip() {
        let here = std::env::temp_dir();
        let text = clipboard_text(true, std::slice::from_ref(&here));
        assert!(text.starts_with("x-special/nautilus-clipboard\ncut\nfile://"));
        assert_eq!(parse_clipboard(&text), Some((true, vec![here.clone()])));
        assert_eq!(parse_clipboard(&here.display().to_string()), Some((false, vec![here])));
        assert_eq!(parse_clipboard("hello there"), None);
    }

    #[test]
    fn copy_path_formats_single_and_multiple() {
        let a = PathBuf::from("/home/chris/alpha.txt");
        let b = PathBuf::from("/home/chris/beta folder");
        assert_eq!(paths_clipboard_text(std::slice::from_ref(&a)), "/home/chris/alpha.txt");
        assert_eq!(paths_clipboard_text(&[a, b]), "/home/chris/alpha.txt\n/home/chris/beta folder");
    }

    #[test]
    fn right_click_preserves_existing_multi_selection() {
        let mut sel = vec![true, false, true, true];
        assert_eq!(select_for_context(&mut sel, Some(2)), None);
        assert_eq!(sel, vec![true, false, true, true]);
        assert_eq!(select_for_context(&mut sel, Some(1)), Some(1));
        assert_eq!(select_for_context(&mut sel, None), None);
        assert_eq!(sel, vec![false, false, false, false]);
    }
}
