//! File operations: copying, moving, trashing, restoring and deleting, run
//! on a thread of their own so the window never waits, reporting progress,
//! asking when a name is taken, and leaving behind what's needed to undo them.
//!
//! Undo (Chris, 2026-11-18: "Ctrl+Z is my super power"): every finished
//! operation leaves a `Record` of what it changed, and every record knows
//! how to reverse itself; reversing it leaves the record that redoes it. So
//! undo and redo are the same machinery run in opposite directions.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::trash::{self, Trashed};

/// Files up to this size get an MD5 content fingerprint for safe Undo.
const MAX_HASH_BYTES: u64 = 64 * 1024 * 1024;
/// Recursive directory snapshots cap at this many entries.
const MAX_DIR_ENTRIES: usize = 4096;

/// A fingerprint of an item Strider created, verified before Undo removes it
/// so Undo never deletes or trashes a file the user has edited or replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
    pub kind: SnapshotKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotKind {
    File { size: u64, mtime_sec: i64, mtime_nsec: i64, digest: Option<[u8; 16]> },
    Symlink { target: PathBuf },
    Dir { mtime_sec: i64, mtime_nsec: i64, entries: Option<Vec<(String, Snapshot)>> },
}

impl Snapshot {
    pub fn capture(path: &Path) -> Result<Self, String> {
        let mut budget = MAX_DIR_ENTRIES;
        Self::capture_budget(path, &mut budget)
    }

    fn capture_budget(path: &Path, budget: &mut usize) -> Result<Self, String> {
        let meta = std::fs::symlink_metadata(path)
            .map_err(|e| format!("Couldn't inspect \u{201c}{}\u{201d}: {e}", name_of(path)))?;
        let dev = meta.dev();
        let ino = meta.ino();
        let kind = if meta.file_type().is_symlink() {
            let target = std::fs::read_link(path)
                .map_err(|e| format!("Couldn't read link \u{201c}{}\u{201d}: {e}", name_of(path)))?;
            SnapshotKind::Symlink { target }
        } else if meta.file_type().is_dir() {
            let entries = Self::capture_dir_entries(path, budget);
            SnapshotKind::Dir { mtime_sec: meta.mtime(), mtime_nsec: meta.mtime_nsec(), entries }
        } else {
            let size = meta.len();
            let digest = if size <= MAX_HASH_BYTES { crate::md5::file(path).ok() } else { None };
            SnapshotKind::File { size, mtime_sec: meta.mtime(), mtime_nsec: meta.mtime_nsec(), digest }
        };
        Ok(Self { path: path.to_path_buf(), dev, ino, kind })
    }

    fn capture_dir_entries(dir: &Path, budget: &mut usize) -> Option<Vec<(String, Snapshot)>> {
        let rd = std::fs::read_dir(dir).ok()?;
        let mut children: Vec<(String, PathBuf)> = Vec::new();
        for entry in rd {
            let entry = entry.ok()?;
            if *budget == 0 {
                return None;
            }
            *budget -= 1;
            children.push((entry.file_name().to_string_lossy().into_owned(), entry.path()));
        }
        children.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = Vec::with_capacity(children.len());
        for (name, child) in children {
            let snap = Self::capture_budget(&child, budget).ok()?;
            out.push((name, snap));
        }
        Some(out)
    }

    /// Check that the item on disk is still the exact item Strider created.
    pub fn verify(&self) -> Result<(), String> {
        let label = name_of(&self.path);
        let meta = match std::fs::symlink_metadata(&self.path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!("\u{201c}{label}\u{201d} is no longer there, so Undo left it alone."));
            }
            Err(e) => return Err(format!("Couldn't check \u{201c}{label}\u{201d}: {e}")),
        };
        if meta.dev() != self.dev || meta.ino() != self.ino {
            return Err(format!("\u{201c}{label}\u{201d} was replaced since Strider created it, so Undo left it alone."));
        }
        match &self.kind {
            SnapshotKind::File { size, mtime_sec, mtime_nsec, digest } => {
                if !meta.file_type().is_file()
                    || meta.len() != *size
                    || meta.mtime() != *mtime_sec
                    || meta.mtime_nsec() != *mtime_nsec
                {
                    return Err(format!("\u{201c}{label}\u{201d} was edited since Strider created it, so Undo left it alone."));
                }
                if let Some(expected) = digest {
                    let actual = crate::md5::file(&self.path)
                        .map_err(|e| format!("Couldn't check \u{201c}{label}\u{201d}: {e}"))?;
                    if actual != *expected {
                        return Err(format!("\u{201c}{label}\u{201d} was edited since Strider created it, so Undo left it alone."));
                    }
                }
                Ok(())
            }
            SnapshotKind::Symlink { target } => {
                if !meta.file_type().is_symlink() || std::fs::read_link(&self.path).ok().as_ref() != Some(target) {
                    return Err(format!("\u{201c}{label}\u{201d} was changed since Strider created it, so Undo left it alone."));
                }
                Ok(())
            }
            SnapshotKind::Dir { mtime_sec, mtime_nsec, entries } => {
                if !meta.file_type().is_dir() {
                    return Err(format!("\u{201c}{label}\u{201d} was replaced since Strider created it, so Undo left it alone."));
                }
                match entries {
                    Some(expected) => {
                        let rd = std::fs::read_dir(&self.path)
                            .map_err(|e| format!("Couldn't check \u{201c}{label}\u{201d}: {e}"))?;
                        let mut names: Vec<String> = Vec::new();
                        for entry in rd {
                            let entry = entry.map_err(|e| format!("Couldn't check \u{201c}{label}\u{201d}: {e}"))?;
                            names.push(entry.file_name().to_string_lossy().into_owned());
                        }
                        names.sort();
                        if names.len() != expected.len() || names.iter().zip(expected).any(|(a, (b, _))| a != b) {
                            return Err(format!("\u{201c}{label}\u{201d} has changed since Strider created it, so Undo left it alone."));
                        }
                        for (_, child) in expected {
                            if child.verify().is_err() {
                                return Err(format!("\u{201c}{label}\u{201d} has changed since Strider created it, so Undo left it alone."));
                            }
                        }
                        Ok(())
                    }
                    None => {
                        if meta.mtime() != *mtime_sec || meta.mtime_nsec() != *mtime_nsec {
                            return Err(format!("\u{201c}{label}\u{201d} has changed since Strider created it, so Undo left it alone."));
                        }
                        Ok(())
                    }
                }
            }
        }
    }
}

/// What happened, in a form that can be reversed.
#[derive(Debug, Clone)]
pub enum Record {
    /// Items moved or renamed: (from, to).
    Moved(Vec<(PathBuf, PathBuf)>),
    /// Copies made, which undo moves to the Trash if unchanged.
    Copied(Vec<Snapshot>),
    /// A folder or file created, which undo moves to the Trash if unchanged.
    Created(Snapshot, &'static str),
    /// Items moved to the Trash.
    Trashed(Vec<Trashed>),
    /// Items restored from the Trash, which undo trashes again if unchanged.
    Restored(Vec<Snapshot>),
    /// Links made, which undo moves to the Trash if unchanged.
    Linked(Vec<Snapshot>),
    /// Permissions and groups changed: each item's before and after.
    Permissions(Vec<crate::perms::Change>),
    /// Things an operation made (a duplicate, extracted folder, archive), which
    /// undo moves to the Trash if unchanged; and what made them ("Duplicate", "Extract").
    Made(Vec<Snapshot>, &'static str),
    /// The bookmarks list before and after a change, and what it was
    /// ("Add Bookmark").
    Bookmarks { before: Vec<crate::bookmarks::Bookmark>, after: Vec<crate::bookmarks::Bookmark>, what: &'static str },
}

impl Record {
    /// "Undo Move to Trash", "Redo Rename"…
    pub fn label(&self) -> &'static str {
        match self {
            Record::Moved(v) if v.len() == 1 && v[0].0.parent() == v[0].1.parent() => "Rename",
            Record::Moved(_) => "Move",
            Record::Copied(_) => "Copy",
            Record::Created(_, what) => what,
            Record::Trashed(_) => "Move to Trash",
            Record::Restored(_) => "Restore",
            Record::Linked(_) => "Make Link",
            Record::Permissions(_) => "Change Permissions",
            Record::Bookmarks { what, .. } => what,
            Record::Made(_, what) => what,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Job {
    Copy { sources: Vec<PathBuf>, dest: PathBuf },
    /// Duplicate each item beside itself with a free "(copy)" name.
    Duplicate(Vec<PathBuf>),
    Move { sources: Vec<PathBuf>, dest: PathBuf },
    Trash(Vec<PathBuf>),
    Restore(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    /// Delete only items that still match the snapshot Strider created (UndoNoTrash).
    DeleteVerified(Vec<Snapshot>),
    /// Reverse a record: undo or redo.
    Reverse(Record),
    /// A folder's permissions passed on to everything inside it.
    Enclosed { root: PathBuf, folders: [Option<crate::perms::Access>; 3], files: [Option<crate::perms::Access>; 3], gid: u32 },
    /// Extract Here: each archive beside itself.
    Extract(Vec<PathBuf>),
    Compress { sources: Vec<PathBuf>, target: PathBuf, format: crate::archive::Format },
}

impl Job {
    pub fn title(&self) -> String {
        match self {
            Job::Copy { sources, .. } => format!("Copying {}", count(sources.len())),
            Job::Duplicate(sources) => format!("Duplicating {}", count(sources.len())),
            Job::Move { sources, .. } => format!("Moving {}", count(sources.len())),
            Job::Trash(v) => format!("Moving {} to the Trash", count(v.len())),
            Job::Restore(v) => format!("Restoring {}", count(v.len())),
            Job::Delete(v) => format!("Deleting {}", count(v.len())),
            Job::DeleteVerified(v) => format!("Deleting {}", count(v.len())),
            Job::Reverse(r) => format!("Undoing {}", r.label()),
            Job::Enclosed { .. } => "Changing permissions".into(),
            Job::Extract(v) => format!("Extracting {}", count(v.len())),
            Job::Compress { target, .. } => format!("Compressing into \u{201c}{}\u{201d}", name_of(target)),
        }
    }
}

fn count(n: usize) -> String {
    if n == 1 { "1 item".into() } else { format!("{n} items") }
}

/// What to do when an item's name is already taken where it's going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Replace,
    Skip,
    /// Use this name instead.
    Rename(String),
    /// Folders: copy into the existing one.
    Merge,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct Conflict {
    pub source: PathBuf,
    pub target: PathBuf,
    pub both_folders: bool,
    pub suggestion: String,
}

/// A wrapper so a reply channel can ride in a message.
#[derive(Clone)]
pub struct Reply(pub std::sync::mpsc::Sender<(Answer, bool)>);
impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reply")
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    Progress { id: u64, done: u64, total: u64, now: String },
    /// A name is taken; the answer (and "apply to all") goes back on `reply`.
    Ask { id: u64, conflict: Conflict, reply: Reply },
    Finished { id: u64, record: Option<Record>, errors: Vec<String>, cancelled: bool, reversing: bool },
}

pub struct Running {
    pub id: u64,
    pub title: String,
    pub cancel: Arc<AtomicBool>,
    pub started: std::time::Instant,
    pub done: u64,
    pub total: u64,
    pub now: String,
}

/// Start a job on its own thread. Events arrive on the returned stream.
pub fn start(id: u64, job: Job) -> (Running, iced::futures::channel::mpsc::UnboundedReceiver<Event>) {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    let running = Running { id, title: job.title(), cancel: cancel.clone(), started: std::time::Instant::now(), done: 0, total: 0, now: String::new() };
    std::thread::spawn(move || {
        let reversing = matches!(job, Job::Reverse(_));
        let mut w = Worker { id, tx: tx.clone(), cancel, errors: Vec::new(), done: 0, total: 0, apply_all: None, apply_all_merge: false, last_report: std::time::Instant::now() };
        let record = w.run(job);
        let cancelled = w.cancelled();
        let _ = tx.unbounded_send(Event::Finished { id, record, errors: w.errors, cancelled, reversing });
    });
    (running, rx)
}

struct Worker {
    id: u64,
    tx: iced::futures::channel::mpsc::UnboundedSender<Event>,
    cancel: Arc<AtomicBool>,
    errors: Vec<String>,
    done: u64,
    total: u64,
    apply_all: Option<Answer>,
    apply_all_merge: bool,
    last_report: std::time::Instant,
}

fn same_device(src: &Path, dest: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let src_parent = src.parent().unwrap_or(src);
    match (std::fs::metadata(src_parent), std::fs::metadata(dest)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev(),
        _ => false,
    }
}

/// Bytes in a file or folder, for progress.
fn weight(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::read_dir(path).map(|r| r.flatten().map(|e| weight(&e.path())).sum::<u64>()).unwrap_or(0) + 1,
        Ok(m) => m.len().max(1),
        Err(_) => 1,
    }
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// "photo (copy).jpg", "photo (another copy).jpg", "photo (3rd copy).jpg",
/// as old Nautilus named duplicates.
pub fn copy_name(name: &str, is_dir: bool, n: usize) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    let tag = match n {
        1 => "copy".to_string(),
        2 => "another copy".to_string(),
        n => {
            let suffix = match (n % 10, n % 100) {
                (1, x) if x != 11 => "st",
                (2, x) if x != 12 => "nd",
                (3, x) if x != 13 => "rd",
                _ => "th",
            };
            format!("{n}{suffix} copy")
        }
    };
    format!("{stem} ({tag}){ext}")
}

/// A free name in `dir` for a copy of `name`.
pub fn free_copy_name(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    (1..).map(|n| dir.join(copy_name(name, is_dir, n))).find(|p| p.symlink_metadata().is_err()).unwrap()
}

impl Worker {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn report(&mut self, now: &str, force: bool) {
        if force || self.last_report.elapsed().as_millis() >= 100 {
            self.last_report = std::time::Instant::now();
            let _ = self.tx.unbounded_send(Event::Progress { id: self.id, done: self.done, total: self.total, now: now.to_string() });
        }
    }

    fn ask(&mut self, source: &Path, target: &Path) -> Answer {
        let both_folders = source.is_dir() && target.is_dir();
        if both_folders && self.apply_all_merge {
            return Answer::Merge;
        }
        if let Some(a) = &self.apply_all {
            return a.clone();
        }
        let suggestion = name_of(&free_copy_name(target.parent().unwrap_or(Path::new("/")), &name_of(target), source.is_dir()));
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        let conflict = Conflict { source: source.to_path_buf(), target: target.to_path_buf(), both_folders, suggestion };
        if self.tx.unbounded_send(Event::Ask { id: self.id, conflict, reply: Reply(reply_tx) }).is_err() {
            return Answer::Cancel;
        }
        match reply_rx.recv() {
            Ok((answer, all)) => {
                if all {
                    match &answer {
                        Answer::Merge => self.apply_all_merge = true,
                        Answer::Rename(_) => {}
                        _ => self.apply_all = Some(answer.clone()),
                    }
                }
                if answer == Answer::Cancel {
                    self.cancel.store(true, Ordering::Relaxed);
                }
                answer
            }
            Err(_) => Answer::Cancel,
        }
    }

    fn run(&mut self, job: Job) -> Option<Record> {
        match job {
            Job::Copy { sources, dest } => {
                self.total = sources.iter().map(|s| weight(s)).sum();
                let mut made = Vec::new();
                for src in sources {
                    if self.cancelled() {
                        break;
                    }
                    if is_same_or_descendant(&src, &dest) {
                        self.errors.push(format!("\u{201c}{}\u{201d} can't be copied into itself.", name_of(&src)));
                        continue;
                    }
                    // Into the folder it's already in: a "(copy)".
                    let is_dir = src.symlink_metadata().map(|m| m.is_dir()).unwrap_or(false);
                    let target = if src.parent() == Some(dest.as_path()) {
                        free_copy_name(&dest, &name_of(&src), is_dir)
                    } else {
                        dest.join(name_of(&src))
                    };
                    if let Some(t) = self.place(&src, &target, false, false) {
                        if let Ok(snap) = Snapshot::capture(&t) {
                            made.push(snap);
                        }
                    }
                }
                (!made.is_empty()).then_some(Record::Copied(made))
            }
            Job::Duplicate(sources) => {
                self.total = sources.iter().map(|s| weight(s)).sum();
                let mut made = Vec::new();
                for src in sources {
                    if self.cancelled() {
                        break;
                    }
                    let Some(dest) = src.parent().map(Path::to_path_buf) else {
                        self.errors.push(format!("Couldn't duplicate \u{201c}{}\u{201d}.", name_of(&src)));
                        continue;
                    };
                    let is_dir = src.symlink_metadata().map(|m| m.is_dir()).unwrap_or(false);
                    let target = free_copy_name(&dest, &name_of(&src), is_dir);
                    if let Some(t) = self.place(&src, &target, false, false) {
                        if let Ok(snap) = Snapshot::capture(&t) {
                            made.push(snap);
                        }
                    }
                }
                (!made.is_empty()).then_some(Record::Made(made, "Duplicate"))
            }
            Job::Move { sources, dest } => {
                self.total = sources
                    .iter()
                    .map(|s| if same_device(s, &dest) { 1 } else { weight(s) })
                    .sum();
                let mut moved = Vec::new();
                for src in sources {
                    if self.cancelled() {
                        break;
                    }
                    if src.parent() == Some(dest.as_path()) {
                        continue;
                    }
                    if is_same_or_descendant(&src, &dest) {
                        self.errors.push(format!("\u{201c}{}\u{201d} can't be moved into itself.", name_of(&src)));
                        continue;
                    }
                    let target = dest.join(name_of(&src));
                    let same_fs = same_device(&src, &dest);
                    if let Some(t) = self.place(&src, &target, true, same_fs) {
                        moved.push((src, t));
                    }
                }
                (!moved.is_empty()).then_some(Record::Moved(moved))
            }
            Job::Trash(paths) => {
                self.total = paths.len() as u64;
                let mut items = Vec::new();
                for p in paths {
                    if self.cancelled() {
                        break;
                    }
                    self.report(&name_of(&p), false);
                    match trash::trash(&p) {
                        Ok(t) => items.push(t),
                        Err(e) => self.errors.push(e),
                    }
                    self.done += 1;
                }
                (!items.is_empty()).then_some(Record::Trashed(items))
            }
            Job::Restore(files) => {
                self.total = files.len() as u64;
                let mut back = Vec::new();
                for f in files {
                    match trash::record(&f) {
                        Some(item) => match trash::restore(&item) {
                            Ok(p) => {
                                if let Ok(snap) = Snapshot::capture(&p) {
                                    back.push(snap);
                                }
                            }
                            Err(e) => self.errors.push(e),
                        },
                        None => self.errors.push(format!("\u{201c}{}\u{201d} has no record of where it came from.", name_of(&f))),
                    }
                    self.done += 1;
                }
                (!back.is_empty()).then_some(Record::Restored(back))
            }
            Job::Delete(paths) => {
                self.total = paths.len() as u64;
                for p in paths {
                    if self.cancelled() {
                        break;
                    }
                    self.report(&name_of(&p), false);
                    let in_trash = p.parent().is_some_and(trash::is_trash_folder);
                    let done = if in_trash { trash::purge(&p) } else { trash::delete(&p) };
                    if let Err(e) = done {
                        self.errors.push(e);
                    }
                    self.done += 1;
                }
                // Deleting for good can't be undone; the confirmation says so.
                None
            }
            Job::DeleteVerified(snaps) => {
                self.total = snaps.len() as u64;
                for snap in snaps {
                    if self.cancelled() {
                        break;
                    }
                    self.report(&name_of(&snap.path), false);
                    match snap.verify() {
                        Ok(()) => {
                            if let Err(e) = trash::delete(&snap.path) {
                                self.errors.push(e);
                            }
                        }
                        Err(e) => self.errors.push(e),
                    }
                    self.done += 1;
                }
                None
            }
            Job::Reverse(record) => self.reverse(record),
            Job::Extract(archives) => {
                self.total = archives.len() as u64;
                let mut made = Vec::new();
                for a in archives {
                    if self.cancelled() {
                        break;
                    }
                    self.report(&name_of(&a), true);
                    let dest = a.parent().unwrap_or(Path::new("/")).to_path_buf();
                    match crate::archive::extract(&a, &dest, &self.cancel) {
                        Ok(p) => {
                            if let Ok(snap) = Snapshot::capture(&p) {
                                made.push(snap);
                            }
                        }
                        Err(e) if !e.is_empty() => self.errors.push(e),
                        Err(_) => {}
                    }
                    self.done += 1;
                }
                (!made.is_empty()).then_some(Record::Made(made, "Extract"))
            }
            Job::Compress { sources, target, format } => {
                self.total = 1;
                self.report(&name_of(&target), true);
                match crate::archive::compress(&sources, &target, format, &self.cancel) {
                    Ok(p) => {
                        self.done = 1;
                        Snapshot::capture(&p).ok().map(|s| Record::Made(vec![s], "Compress"))
                    }
                    Err(e) => {
                        if !e.is_empty() {
                            self.errors.push(e);
                        }
                        None
                    }
                }
            }
            Job::Enclosed { root, folders, files, gid } => {
                self.report(&name_of(&root), false);
                let (changes, errors) = crate::perms::apply_enclosed(&root, folders, files, gid);
                self.errors.extend(errors);
                (!changes.is_empty()).then_some(Record::Permissions(changes))
            }
        }
    }

    /// Trash only items that still match the snapshot Strider created.
    fn trash_verified(&mut self, snaps: Vec<Snapshot>) -> Option<Record> {
        self.total = snaps.len() as u64;
        let mut items = Vec::new();
        for snap in snaps {
            if self.cancelled() {
                break;
            }
            self.report(&name_of(&snap.path), false);
            match snap.verify() {
                Ok(()) => match trash::trash(&snap.path) {
                    Ok(t) => items.push(t),
                    Err(e) => self.errors.push(e),
                },
                Err(e) => self.errors.push(e),
            }
            self.done += 1;
        }
        (!items.is_empty()).then_some(Record::Trashed(items))
    }

    fn reverse(&mut self, record: Record) -> Option<Record> {
        match record {
            Record::Moved(pairs) => {
                let mut back = Vec::new();
                for (from, to) in pairs.into_iter().rev() {
                    if from.symlink_metadata().is_ok() {
                        self.errors.push(format!("\u{201c}{}\u{201d} can't go back: something with that name is there now.", from.display()));
                        continue;
                    }
                    match move_one(&to, &from) {
                        Ok(()) => back.push((to, from)),
                        Err(e) => self.errors.push(e),
                    }
                }
                (!back.is_empty()).then_some(Record::Moved(back))
            }
            Record::Copied(made) => self.trash_verified(made),
            Record::Created(item, _) => self.trash_verified(vec![item]),
            Record::Trashed(items) => {
                let mut back = Vec::new();
                for item in items {
                    match trash::restore(&item) {
                        Ok(p) => {
                            if let Ok(snap) = Snapshot::capture(&p) {
                                back.push(snap);
                            }
                        }
                        Err(e) => self.errors.push(e),
                    }
                }
                (!back.is_empty()).then_some(Record::Restored(back))
            }
            Record::Restored(snaps) | Record::Linked(snaps) | Record::Made(snaps, _) => self.trash_verified(snaps),
            Record::Permissions(changes) => {
                let (back, errors) = crate::perms::reverse(changes);
                self.errors.extend(errors);
                (!back.is_empty()).then_some(Record::Permissions(back))
            }
            Record::Bookmarks { before, after, what } => {
                // Another program (a file dialog) may have changed the list
                // since; putting the old one back would lose that.
                if crate::bookmarks::load() != after {
                    self.errors.push("Your bookmarks were changed somewhere else since, so this can\u{2019}t be undone.".into());
                    return None;
                }
                match crate::bookmarks::save(&before) {
                    Ok(()) => Some(Record::Bookmarks { before: after, after: before, what }),
                    Err(e) => {
                        self.errors.push(e);
                        None
                    }
                }
            }
        }
    }

    /// Copy or move one item to `target`, asking if its name is taken.
    /// Returns where it ended up.
    fn place(&mut self, src: &Path, target: &Path, moving: bool, counted_as_one: bool) -> Option<PathBuf> {
        let mut target = target.to_path_buf();
        let mut merge = false;
        while target.symlink_metadata().is_ok() {
            match self.ask(src, &target) {
                Answer::Skip | Answer::Cancel => {
                    if counted_as_one {
                        self.done += 1;
                    }
                    return None;
                }
                Answer::Rename(name) => match valid_entry_name(&name) {
                    Ok(valid) => target.set_file_name(valid),
                    Err(e) => {
                        self.errors.push(e);
                        return None;
                    }
                },
                Answer::Merge if src.is_dir() && target.is_dir() => {
                    merge = true;
                    break;
                }
                Answer::Merge => {
                    // Defensive: Merge only applies when both sides are folders.
                    self.errors.push(format!("\u{201c}{}\u{201d} can't be merged into a file.", name_of(src)));
                    return None;
                }
                Answer::Replace => {
                    if let Err(e) = trash::trash(&target).map(|_| ()).or_else(|_| trash::delete(&target)) {
                        self.errors.push(e);
                        return None;
                    }
                    break;
                }
            }
        }
        if moving && !merge {
            if std::fs::rename(src, &target).is_ok() {
                if counted_as_one {
                    self.done += 1;
                }
                return Some(target);
            }
            // Another disk (or rename fallback): copy each item and only remove sources that moved cleanly.
            if counted_as_one {
                self.total += weight(src).saturating_sub(1);
            }
            let out = self.copy_tree(src, &target, true);
            return (out.complete() && !self.cancelled()).then_some(target);
        }
        if counted_as_one {
            self.total += weight(src).saturating_sub(1);
        }
        let out = self.copy_tree(src, &target, moving);
        (!merge && out.complete() && !self.cancelled()).then_some(target)
    }

    fn copy_tree(&mut self, src: &Path, dst: &Path, moving: bool) -> CopyOutcome {
        if self.cancelled() {
            return CopyOutcome::failed();
        }
        let meta = match std::fs::symlink_metadata(src) {
            Ok(m) => m,
            Err(e) => {
                self.errors.push(format!("{}: {e}", src.display()));
                return CopyOutcome::failed();
            }
        };
        if meta.file_type().is_symlink() {
            let to = std::fs::read_link(src).ok();
            let copied = match to.map(|to| std::os::unix::fs::symlink(to, dst)) {
                Some(Ok(())) => true,
                _ => {
                    self.errors.push(format!("Couldn't copy the link {}.", src.display()));
                    false
                }
            };
            if copied && moving {
                if let Err(e) = std::fs::remove_file(src) {
                    self.errors.push(format!("Couldn't remove \u{201c}{}\u{201d}: {e}", name_of(src)));
                    return CopyOutcome::failed();
                }
            }
            return CopyOutcome { ok: copied, skipped: false };
        }
        if meta.is_dir() {
            if let Err(e) = std::fs::create_dir(dst) {
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    self.errors.push(format!("Couldn't make {}: {e}", dst.display()));
                    return CopyOutcome::failed();
                }
            }
            self.done += 1;
            let mut ok = true;
            let mut skipped = false;
            let children: Vec<PathBuf> = match std::fs::read_dir(src) {
                Ok(entries) => {
                    let mut out = Vec::new();
                    for entry in entries {
                        match entry {
                            Ok(e) => out.push(e.path()),
                            Err(e) => {
                                self.errors.push(format!("Couldn't read \u{201c}{}\u{201d}: {e}", name_of(src)));
                                ok = false;
                            }
                        }
                    }
                    out
                }
                Err(e) => {
                    self.errors.push(format!("Couldn't read \u{201c}{}\u{201d}: {e}", name_of(src)));
                    return CopyOutcome::failed();
                }
            };
            'children: for child in children {
                let mut target = dst.join(name_of(&child));
                let child_is_dir = child.symlink_metadata().map(|m| m.is_dir()).unwrap_or(false);
                while let Ok(tmeta) = target.symlink_metadata() {
                    let target_is_dir = tmeta.is_dir();
                    if child_is_dir && target_is_dir {
                        // Merging two folders: recurse into the existing subfolder.
                        break;
                    }
                    // Merging folders: a file conflict or file/folder mismatch asks first.
                    match self.ask(&child, &target) {
                        Answer::Skip => {
                            skipped = true;
                            continue 'children;
                        }
                        Answer::Cancel => return CopyOutcome { ok: false, skipped },
                        Answer::Rename(name) => match valid_entry_name(&name) {
                            Ok(valid) => target = dst.join(valid),
                            Err(e) => {
                                self.errors.push(e);
                                ok = false;
                                continue 'children;
                            }
                        },
                        Answer::Merge if child_is_dir && target_is_dir => break,
                        Answer::Merge => {
                            self.errors.push(format!("\u{201c}{}\u{201d} can't be merged with \u{201c}{}\u{201d}.", name_of(&child), name_of(&target)));
                            ok = false;
                            continue 'children;
                        }
                        Answer::Replace => {
                            if let Err(e) = trash::trash(&target).map(|_| ()).or_else(|_| trash::delete(&target)) {
                                self.errors.push(e);
                                ok = false;
                                continue 'children;
                            }
                            break;
                        }
                    }
                }
                let sub = self.copy_tree(&child, &target, moving);
                ok &= sub.ok;
                skipped |= sub.skipped;
            }
            // Apply directory permissions after copying children so read-only
            // (0o555) source directories can still be populated.
            let _ = std::fs::set_permissions(dst, meta.permissions());
            if moving && ok && !skipped && !self.cancelled() {
                if let Err(e) = std::fs::remove_dir(src) {
                    self.errors.push(format!("Couldn't remove \u{201c}{}\u{201d}: {e}", name_of(src)));
                    ok = false;
                }
            }
            return CopyOutcome { ok, skipped };
        }
        if !meta.file_type().is_file() {
            self.errors.push(format!("Couldn't copy \u{201c}{}\u{201d}: only files, folders and links can be copied.", name_of(src)));
            return CopyOutcome::failed();
        }
        match self.copy_file(src, dst, &meta) {
            Ok(()) => {
                if moving {
                    if let Err(e) = std::fs::remove_file(src) {
                        self.errors.push(format!("Couldn't remove \u{201c}{}\u{201d}: {e}", name_of(src)));
                        return CopyOutcome::failed();
                    }
                }
                CopyOutcome { ok: true, skipped: false }
            }
            Err(e) => {
                let _ = std::fs::remove_file(dst);
                if !self.cancelled() {
                    self.errors.push(format!("Couldn't copy \u{201c}{}\u{201d}: {e}", name_of(src)));
                }
                CopyOutcome::failed()
            }
        }
    }

    fn copy_file(&mut self, src: &Path, dst: &Path, meta: &std::fs::Metadata) -> std::io::Result<()> {
        use std::io::{Read, Write};
        let mut from = std::fs::File::open(src)?;
        let mut to = std::fs::OpenOptions::new().write(true).create_new(true).open(dst)?;
        let mut buf = vec![0u8; 1 << 20];
        let name = name_of(src);
        // Tests slow copying down (per megabyte) to reach Cancel in time.
        let delay = std::env::var("FELLOWSHIP_FILES_COPY_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok());
        loop {
            if self.cancelled() {
                return Err(std::io::Error::other("cancelled"));
            }
            if let Some(ms) = delay {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            to.write_all(&buf[..n])?;
            self.done += n as u64;
            self.report(&name, false);
        }
        // A share through GVfs's FUSE bridge can't hold Unix permissions
        // (chmod there is "not supported", seen in the VM, 2026-11-19): the
        // copy is whole without them, as Nautilus treats it.
        match to.set_permissions(meta.permissions()) {
            Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {}
            other => other?,
        }
        if let Ok(mtime) = meta.modified() {
            let _ = to.set_modified(mtime);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct CopyOutcome {
    ok: bool,
    skipped: bool,
}

impl CopyOutcome {
    fn failed() -> Self {
        Self { ok: false, skipped: false }
    }

    fn complete(self) -> bool {
        self.ok && !self.skipped
    }
}

fn is_same_or_descendant(src: &Path, dest: &Path) -> bool {
    let s = std::fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let d = std::fs::canonicalize(dest).unwrap_or_else(|_| dest.to_path_buf());
    d.starts_with(&s)
}

fn valid_entry_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err("A name can't be empty.".into());
    }
    if name.contains('/') || name.contains('\0') {
        return Err("A name can't contain \u{201c}/\u{201d}.".into());
    }
    Ok(name)
}

/// Move one item, across disks if need be (used by undo).
fn move_one(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let (tx, _rx) = iced::futures::channel::mpsc::unbounded();
    let mut w = Worker { id: 0, tx, cancel: Arc::new(AtomicBool::new(false)), errors: Vec::new(), done: 0, total: 0, apply_all: None, apply_all_merge: false, last_report: std::time::Instant::now() };
    if w.copy_tree(from, to, true).complete() {
        Ok(())
    } else {
        Err(w.errors.join(" "))
    }
}

/// Make links to `sources` in `dest` (a drop's "Link Here").
pub fn link(sources: &[PathBuf], dest: &Path) -> (Option<Record>, Vec<String>) {
    link_into(sources, Some(dest))
}

/// Make links to `sources` beside each source (context menu "Make Link").
pub fn link_in_place(sources: &[PathBuf]) -> (Option<Record>, Vec<String>) {
    link_into(sources, None)
}

fn link_into(sources: &[PathBuf], dest: Option<&Path>) -> (Option<Record>, Vec<String>) {
    let mut made = Vec::new();
    let mut errors = Vec::new();
    for src in sources {
        let name = name_of(src);
        let Some(dir) = dest.or_else(|| src.parent()) else {
            errors.push(format!("Couldn't make a link to \u{201c}{name}\u{201d}."));
            continue;
        };
        let mut target = dir.join(format!("Link to {name}"));
        let mut n = 2;
        while target.symlink_metadata().is_ok() {
            target = dir.join(format!("Link to {name} ({n})"));
            n += 1;
        }
        match std::os::unix::fs::symlink(src, &target) {
            Ok(()) => {
                if let Ok(snap) = Snapshot::capture(&target) {
                    made.push(snap);
                }
            }
            Err(e) => errors.push(format!("Couldn't make a link to \u{201c}{name}\u{201d}: {e}")),
        }
    }
    ((!made.is_empty()).then_some(Record::Linked(made)), errors)
}

/// Rename in place, at once (no thread: it's one quick call).
pub fn rename(from: &Path, new_name: &str) -> Result<Record, String> {
    let new_name = valid_entry_name(new_name)?;
    let to = from.with_file_name(new_name);
    if to == from {
        return Err(String::new());
    }
    if to.symlink_metadata().is_ok() && !same_file(from, &to) {
        return Err(format!("The name \u{201c}{new_name}\u{201d} is already taken in this folder."));
    }
    std::fs::rename(from, &to).map_err(|e| format!("Couldn't rename \u{201c}{}\u{201d}: {e}", name_of(from)))?;
    Ok(Record::Moved(vec![(from.to_path_buf(), to)]))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}

/// Make "untitled folder", "untitled folder 2"… in `dir`.
pub fn new_folder(dir: &Path) -> Result<(PathBuf, Record), String> {
    for n in 1..1000 {
        let name = if n == 1 { "untitled folder".to_string() } else { format!("untitled folder {n}") };
        let path = dir.join(&name);
        match std::fs::create_dir(&path) {
            Ok(()) => {
                let snap = Snapshot::capture(&path)?;
                return Ok((path, Record::Created(snap, "Create Folder")));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Couldn't make a folder here: {e}")),
        }
    }
    Err("Couldn't find a free name for a new folder.".into())
}

/// Make a new empty file ("untitled document", "untitled document 2", or with an extension like `.txt`).
pub fn new_file(dir: &Path, stem: &str, ext: &str) -> Result<(PathBuf, Record), String> {
    for n in 1..1000 {
        let name = if n == 1 { format!("{stem}{ext}") } else { format!("{stem} {n}{ext}") };
        let path = dir.join(&name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => {
                let snap = Snapshot::capture(&path)?;
                return Ok((path, Record::Created(snap, "Create File")));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Couldn't make a file here: {e}")),
        }
    }
    Err("Couldn't find a free name for a new file.".into())
}

/// Create a new file or folder in `dir` by copying `template` from the XDG Templates directory.
pub fn new_from_template(dir: &Path, template: &Path) -> Result<(PathBuf, Record), String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(template)
        .map_err(|e| format!("Couldn't read template \u{201c}{}\u{201d}: {e}", name_of(template)))?;
    let is_dir = meta.is_dir();
    let tpl_name = name_of(template);
    let (stem, ext) = match tpl_name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 => (&tpl_name[..dot], &tpl_name[dot..]),
        _ => (tpl_name.as_str(), ""),
    };
    for n in 1..1000 {
        let name = if n == 1 { format!("{stem}{ext}") } else { format!("{stem} {n}{ext}") };
        let path = dir.join(&name);
        if is_dir {
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    let (tx, _rx) = iced::futures::channel::mpsc::unbounded();
                    let mut w = Worker { id: 0, tx, cancel: Arc::new(AtomicBool::new(false)), errors: Vec::new(), done: 0, total: 0, apply_all: None, apply_all_merge: false, last_report: std::time::Instant::now() };
                    let src_dir = std::fs::canonicalize(template).unwrap_or_else(|_| template.to_path_buf());
                    let out = w.copy_tree(&src_dir, &path, false);
                    if !out.complete() {
                        let _ = std::fs::remove_dir_all(&path);
                        return Err(w.errors.join(" "));
                    }
                    let snap = Snapshot::capture(&path)?;
                    return Ok((path, Record::Created(snap, "Create File")));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Couldn't create from template \u{201c}{tpl_name}\u{201d}: {e}")),
            }
        } else {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut to) => {
                    let copied = std::fs::File::open(template).and_then(|mut from| std::io::copy(&mut from, &mut to));
                    if let Err(e) = copied {
                        drop(to);
                        let _ = std::fs::remove_file(&path);
                        return Err(format!("Couldn't create from template \u{201c}{tpl_name}\u{201d}: {e}"));
                    }
                    // Keep template mode (e.g. +x on script templates) and ensure owner-writable.
                    let mode = meta.permissions().mode() | 0o200;
                    let _ = to.set_permissions(std::fs::Permissions::from_mode(mode));
                    drop(to);
                    let snap = Snapshot::capture(&path)?;
                    return Ok((path, Record::Created(snap, "Create File")));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Couldn't create from template \u{201c}{tpl_name}\u{201d}: {e}")),
            }
        }
    }
    Err(format!("Couldn't find a free name for \u{201c}{tpl_name}\u{201d}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_names_like_old_nautilus() {
        assert_eq!(copy_name("photo.jpg", false, 1), "photo (copy).jpg");
        assert_eq!(copy_name("photo.jpg", false, 2), "photo (another copy).jpg");
        assert_eq!(copy_name("photo.jpg", false, 3), "photo (3rd copy).jpg");
        assert_eq!(copy_name("photo.jpg", false, 11), "photo (11th copy).jpg");
        assert_eq!(copy_name("photo.jpg", false, 22), "photo (22nd copy).jpg");
        assert_eq!(copy_name("Projects", true, 1), "Projects (copy)");
        assert_eq!(copy_name(".bashrc", false, 1), ".bashrc (copy)");
    }

    fn drain_with<F>(
        rx: &mut iced::futures::channel::mpsc::UnboundedReceiver<Event>,
        mut on_ask: F,
    ) -> (Option<Record>, Vec<String>)
    where
        F: FnMut(&Conflict) -> (Answer, bool),
    {
        loop {
            match rx.try_recv() {
                Ok(Event::Finished { record, errors, .. }) => return (record, errors),
                Ok(Event::Ask { conflict, reply, .. }) => {
                    reply.0.send(on_ask(&conflict)).unwrap();
                }
                Ok(_) => {}
                _ => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
    }

    fn drain(rx: &mut iced::futures::channel::mpsc::UnboundedReceiver<Event>) -> (Option<Record>, Vec<String>) {
        drain_with(rx, |_| (Answer::Skip, false))
    }

    #[test]
    fn move_merge_skip_preserves_skipped_source_files() {
        let _turn = crate::trash::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("strider-ops-merge-skip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("from/pack")).unwrap();
        std::fs::create_dir_all(d.join("to/pack")).unwrap();
        std::fs::write(d.join("from/pack/unique.txt"), "from-src").unwrap();
        std::fs::write(d.join("from/pack/conflict.txt"), "src-version").unwrap();
        std::fs::write(d.join("to/pack/conflict.txt"), "dst-version").unwrap();

        let (_r, mut rx) = start(10, Job::Move { sources: vec![d.join("from/pack")], dest: d.join("to") });
        let (rec, errs) = drain_with(&mut rx, |c| {
            if c.both_folders {
                (Answer::Merge, false)
            } else {
                (Answer::Skip, false)
            }
        });
        assert!(errs.is_empty(), "{errs:?}");
        assert!(rec.is_none(), "partial merge-move must not emit a wholesale undoable move");
        // Unique file moved into destination and out of source.
        assert_eq!(std::fs::read_to_string(d.join("to/pack/unique.txt")).unwrap(), "from-src");
        assert!(!d.join("from/pack/unique.txt").exists());
        // Destination's conflicting file is untouched, AND source's skipped file is preserved.
        assert_eq!(std::fs::read_to_string(d.join("to/pack/conflict.txt")).unwrap(), "dst-version");
        assert_eq!(std::fs::read_to_string(d.join("from/pack/conflict.txt")).unwrap(), "src-version");
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn move_merge_replace_removes_empty_source_dir() {
        let _turn = crate::trash::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("strider-ops-merge-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("from/pack")).unwrap();
        std::fs::create_dir_all(d.join("to/pack")).unwrap();
        std::fs::write(d.join("from/pack/conflict.txt"), "src-version").unwrap();
        std::fs::write(d.join("to/pack/conflict.txt"), "dst-version").unwrap();

        let (_r, mut rx) = start(11, Job::Move { sources: vec![d.join("from/pack")], dest: d.join("to") });
        let (_rec, errs) = drain_with(&mut rx, |c| {
            if c.both_folders {
                (Answer::Merge, false)
            } else {
                (Answer::Replace, false)
            }
        });
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(std::fs::read_to_string(d.join("to/pack/conflict.txt")).unwrap(), "src-version");
        assert!(!d.join("from/pack").exists(), "empty merged source directory should be removed");
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn rename_refuses_to_overwrite_existing_case_variant() {
        let d = std::env::temp_dir().join(format!("strider-ops-rename-case-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("foo.txt"), "lower").unwrap();
        std::fs::write(d.join("Foo.txt"), "upper").unwrap();
        if !same_file(&d.join("foo.txt"), &d.join("Foo.txt")) {
            let err = rename(&d.join("foo.txt"), "Foo.txt").unwrap_err();
            assert!(err.contains("already taken"), "{err}");
            assert_eq!(std::fs::read_to_string(d.join("foo.txt")).unwrap(), "lower");
            assert_eq!(std::fs::read_to_string(d.join("Foo.txt")).unwrap(), "upper");
        }
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn copy_refuses_copying_folder_into_itself_and_handles_readonly_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let _turn = crate::trash::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("strider-ops-self-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("tree/sub")).unwrap();
        std::fs::write(d.join("tree/sub/a.txt"), "ok").unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();

        // Copying a folder into its own descendant must be rejected, not recurse infinitely.
        let (_r, mut rx) = start(12, Job::Copy { sources: vec![d.join("tree")], dest: d.join("tree/sub") });
        let (rec, errs) = drain(&mut rx);
        assert!(rec.is_none());
        assert!(errs.iter().any(|e| e.contains("into itself")), "{errs:?}");

        // Copying a read-only (0o555) directory must populate children before applying 0o555.
        std::fs::set_permissions(d.join("tree/sub"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let (_r, mut rx) = start(13, Job::Copy { sources: vec![d.join("tree/sub")], dest: d.join("out") });
        let (_rec, errs) = drain(&mut rx);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(std::fs::read_to_string(d.join("out/sub/a.txt")).unwrap(), "ok");

        // Restore write bits so cleanup succeeds.
        let _ = std::fs::set_permissions(d.join("tree/sub"), std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::set_permissions(d.join("out/sub"), std::fs::Permissions::from_mode(0o755));
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn copy_then_undo_then_redo() {
        let _turn = crate::trash::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("strider-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a/sub")).unwrap();
        std::fs::create_dir_all(d.join("b")).unwrap();
        std::fs::write(d.join("a/sub/f.txt"), "hello").unwrap();
        unsafe { std::env::set_var("XDG_DATA_HOME", d.join("data")) };
        // Copy a folder tree.
        let (_r, mut rx) = start(1, Job::Copy { sources: vec![d.join("a")], dest: d.join("b") });
        let (rec, errs) = drain(&mut rx);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(std::fs::read_to_string(d.join("b/a/sub/f.txt")).unwrap(), "hello");
        // Undo: the copy goes to the Trash.
        let (_r, mut rx) = start(2, Job::Reverse(rec.unwrap()));
        let (redo, _) = drain(&mut rx);
        assert!(!d.join("b/a").exists());
        // Redo: it comes back.
        let (_r, mut rx) = start(3, Job::Reverse(redo.unwrap()));
        drain(&mut rx);
        assert!(d.join("b/a/sub/f.txt").exists());
        // Copying into the same folder makes a "(copy)".
        let (_r, mut rx) = start(4, Job::Copy { sources: vec![d.join("a/sub/f.txt")], dest: d.join("a/sub") });
        drain(&mut rx);
        assert!(d.join("a/sub/f (copy).txt").exists());
        // Rename and undo it.
        let rec = rename(&d.join("a/sub/f.txt"), "g.txt").unwrap();
        assert_eq!(rec.label(), "Rename");
        let (_r, mut rx) = start(5, Job::Reverse(rec));
        drain(&mut rx);
        assert!(d.join("a/sub/f.txt").exists() && !d.join("a/sub/g.txt").exists());
        std::fs::remove_dir_all(d).ok();
    }

    #[test]
    fn new_file_template_duplicate_link_and_safe_undo() {
        use std::os::unix::fs::PermissionsExt;
        let _turn = crate::trash::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("strider-ops-safe-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let work = d.join("work");
        let tpl = d.join("templates");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&tpl).unwrap();
        unsafe { std::env::set_var("XDG_DATA_HOME", d.join("data")) };

        // 1. Create empty file & text file: untouched undo trashes; edited file is preserved.
        let (empty, rec_empty) = new_file(&work, "untitled document", "").unwrap();
        assert_eq!(empty.file_name().unwrap(), "untitled document");
        let (_r, mut rx) = start(20, Job::Reverse(rec_empty));
        let (redo_empty, errs) = drain(&mut rx);
        assert!(errs.is_empty(), "{errs:?}");
        assert!(!empty.exists());
        // Redo restores it; then user edits it -> Undo must NOT delete user's edit.
        let (_r, mut rx) = start(21, Job::Reverse(redo_empty.unwrap()));
        let (undo_again, errs) = drain(&mut rx);
        assert!(errs.is_empty(), "{errs:?}");
        assert!(empty.exists());
        std::fs::write(&empty, "important notes").unwrap();
        let (_r, mut rx) = start(22, Job::Reverse(undo_again.unwrap()));
        let (redo_none, errs) = drain(&mut rx);
        assert!(redo_none.is_none());
        assert!(!errs.is_empty(), "expected safe-undo refusal error");
        assert_eq!(std::fs::read_to_string(&empty).unwrap(), "important notes");

        // 2. Replacing a newly created file with an identical-content new inode must refuse Undo.
        let (txt, rec_txt) = new_file(&work, "untitled document", ".txt").unwrap();
        assert_eq!(txt.file_name().unwrap(), "untitled document.txt");
        let _ = std::fs::remove_file(&txt);
        std::fs::write(&txt, "").unwrap();
        let (_r, mut rx) = start(23, Job::Reverse(rec_txt));
        let (redo_none, errs) = drain(&mut rx);
        assert!(redo_none.is_none());
        assert!(!errs.is_empty(), "expected inode-replacement refusal error");
        assert!(txt.exists());

        // 3. Create from template (with +x script), copy content, preserve edited file on Undo.
        let script_tpl = tpl.join("tool.sh");
        std::fs::write(&script_tpl, "#!/bin/sh\necho hi\n").unwrap();
        std::fs::set_permissions(&script_tpl, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (created_script, rec_tpl) = new_from_template(&work, &script_tpl).unwrap();
        assert_eq!(created_script.file_name().unwrap(), "tool.sh");
        assert_eq!(std::fs::read_to_string(&created_script).unwrap(), "#!/bin/sh\necho hi\n");
        let mode = std::fs::metadata(&created_script).unwrap().permissions().mode();
        assert_ne!(mode & 0o100, 0, "template execute bit should be preserved");
        assert_ne!(mode & 0o200, 0, "created template file should be owner-writable");
        // Second creation from same template gets a free name.
        let (created_script2, rec_tpl2) = new_from_template(&work, &script_tpl).unwrap();
        assert_eq!(created_script2.file_name().unwrap(), "tool 2.sh");
        // Untouched undo removes tool 2.sh.
        let (_r, mut rx) = start(24, Job::Reverse(rec_tpl2));
        let (_, errs) = drain(&mut rx);
        assert!(errs.is_empty(), "{errs:?}");
        assert!(!created_script2.exists());
        // Same-length edit to tool.sh must be caught by digest even if mtime/size match.
        let orig_mtime = std::fs::metadata(&created_script).unwrap().modified().unwrap();
        std::fs::write(&created_script, "#!/bin/sh\necho NO\n").unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&created_script).unwrap();
        let _ = f.set_modified(orig_mtime);
        drop(f);
        let (_r, mut rx) = start(25, Job::Reverse(rec_tpl));
        let (_, errs) = drain(&mut rx);
        assert!(!errs.is_empty(), "expected digest mismatch to protect same-length edit");
        assert_eq!(std::fs::read_to_string(&created_script).unwrap(), "#!/bin/sh\necho NO\n");

        // 4. Create Folder: Undo refuses if user added a file inside it.
        let (dir, rec_dir) = new_folder(&work).unwrap();
        std::fs::write(dir.join("keep.txt"), "user work").unwrap();
        let (_r, mut rx) = start(26, Job::Reverse(rec_dir));
        let (_, errs) = drain(&mut rx);
        assert!(!errs.is_empty());
        assert_eq!(std::fs::read_to_string(dir.join("keep.txt")).unwrap(), "user work");

        // 5. Duplicate folder: untouched undoes cleanly; modified child refuses Undo.
        let orig_dir = work.join("project");
        std::fs::create_dir_all(&orig_dir).unwrap();
        std::fs::write(orig_dir.join("a.txt"), "v1").unwrap();
        let (_r, mut rx) = start(27, Job::Duplicate(vec![orig_dir.clone()]));
        let (rec_dup, errs) = drain(&mut rx);
        assert!(errs.is_empty(), "{errs:?}");
        let dup_dir = work.join("project (copy)");
        assert_eq!(std::fs::read_to_string(dup_dir.join("a.txt")).unwrap(), "v1");
        std::fs::write(dup_dir.join("a.txt"), "v2-edited").unwrap();
        let (_r, mut rx) = start(28, Job::Reverse(rec_dup.unwrap()));
        let (_, errs) = drain(&mut rx);
        assert!(!errs.is_empty());
        assert_eq!(std::fs::read_to_string(dup_dir.join("a.txt")).unwrap(), "v2-edited");

        // 6. Make Link: untouched link undoes; retargeted link refuses Undo.
        let (rec_link, errs) = link_in_place(std::slice::from_ref(&orig_dir));
        assert!(errs.is_empty(), "{errs:?}");
        let link_path = work.join("Link to project");
        assert!(link_path.symlink_metadata().unwrap().file_type().is_symlink());
        let (_r, mut rx) = start(29, Job::Reverse(rec_link.unwrap()));
        let (_, errs) = drain(&mut rx);
        assert!(errs.is_empty(), "{errs:?}");
        assert!(link_path.symlink_metadata().is_err());

        let (rec_link2, errs) = link_in_place(std::slice::from_ref(&orig_dir));
        assert!(errs.is_empty(), "{errs:?}");
        std::fs::remove_file(&link_path).unwrap();
        std::os::unix::fs::symlink(&work, &link_path).unwrap();
        let (_r, mut rx) = start(30, Job::Reverse(rec_link2.unwrap()));
        let (_, errs) = drain(&mut rx);
        assert!(!errs.is_empty());
        assert_eq!(std::fs::read_link(&link_path).unwrap(), work);

        let _ = std::fs::set_permissions(&script_tpl, std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn merge_apply_all_still_asks_on_file_conflict_and_trashes_replaced() {
        let _turn = crate::trash::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("strider-ops-merge-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let xdg_data = d.join("xdg_data");
        std::fs::create_dir_all(&xdg_data).unwrap();
        // SAFETY: serialized under ENV_LOCK.
        let prev_xdg = std::env::var_os("XDG_DATA_HOME");
        unsafe { std::env::set_var("XDG_DATA_HOME", &xdg_data) };

        std::fs::create_dir_all(d.join("from/pack")).unwrap();
        std::fs::create_dir_all(d.join("to/pack")).unwrap();
        std::fs::write(d.join("from/pack/conflict.txt"), "new-version").unwrap();
        std::fs::write(d.join("to/pack/conflict.txt"), "old-version").unwrap();

        let mut prompts = 0usize;
        let (_r, mut rx) = start(31, Job::Copy { sources: vec![d.join("from/pack")], dest: d.join("to") });
        let (_rec, errs) = drain_with(&mut rx, |c| {
            prompts += 1;
            if c.both_folders {
                // Choose Merge + Apply to all: must NOT silently delete inner conflicting files!
                (Answer::Merge, true)
            } else {
                (Answer::Replace, false)
            }
        });

        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(prompts, 2, "must still ask about the inner file conflict after Merge + apply_all");
        assert_eq!(std::fs::read_to_string(d.join("to/pack/conflict.txt")).unwrap(), "new-version");
        // The replaced inner file should have been moved to Trash, not permanently deleted.
        let trashed = crate::trash::home_items();
        assert!(!trashed.is_empty(), "replaced file during merge should be moved to Trash");
        assert_eq!(std::fs::read_to_string(&trashed[0]).unwrap(), "old-version");

        match prev_xdg {
            Some(v) => unsafe { std::env::set_var("XDG_DATA_HOME", v) },
            None => unsafe { std::env::remove_var("XDG_DATA_HOME") },
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn merge_folder_over_file_asks_instead_of_enotdir() {
        let _turn = crate::trash::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("strider-ops-folder-over-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("from/pack/sub")).unwrap();
        std::fs::write(d.join("from/pack/sub/inside.txt"), "hello").unwrap();
        std::fs::create_dir_all(d.join("to/pack")).unwrap();
        // Destination has a regular file named "sub" where source has a folder "sub".
        std::fs::write(d.join("to/pack/sub"), "existing-file").unwrap();

        let mut asked_sub = false;
        let (_r, mut rx) = start(32, Job::Copy { sources: vec![d.join("from/pack")], dest: d.join("to") });
        let (_rec, errs) = drain_with(&mut rx, |c| {
            if c.both_folders {
                (Answer::Merge, false)
            } else {
                asked_sub = true;
                (Answer::Skip, false)
            }
        });

        assert!(errs.is_empty(), "{errs:?}");
        assert!(asked_sub, "folder-over-file collision inside merge must trigger conflict dialog");
        assert_eq!(std::fs::read_to_string(d.join("to/pack/sub")).unwrap(), "existing-file");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn copy_tree_reports_unreadable_subdir_error() {
        use std::os::unix::fs::PermissionsExt;
        let _turn = crate::trash::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("strider-ops-unreadable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let secret = d.join("from/locked");
        std::fs::create_dir_all(&secret).unwrap();
        std::fs::write(secret.join("data.txt"), "important").unwrap();
        std::fs::create_dir_all(d.join("to")).unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o000)).unwrap();

        // Only meaningful when not running as root (root bypasses 0o000).
        if std::fs::read_dir(&secret).is_err() {
            let (_r, mut rx) = start(33, Job::Copy { sources: vec![d.join("from")], dest: d.join("to") });
            let (_rec, errs) = drain(&mut rx);
            assert!(!errs.is_empty(), "unreadable subdirectory must report an error instead of silently succeeding");
        }

        let _ = std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::remove_dir_all(&d);
    }
}
