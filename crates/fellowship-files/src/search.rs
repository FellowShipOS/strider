//! Search (Chris's priority after milestone 3, 2026-11-19), as Nautilus 2.x
//! had it: Ctrl+F (Go ▸ Search for Files…) puts a search field where the
//! location bar was; Enter looks through the folder shown and everything
//! below it for names holding every word typed, case aside. Results stream
//! into the view as they're found, with a Location column in the list view,
//! and are ordinary files: open, copy, rename, trash and undo work on them.
//! Escape, Back or going anywhere else ends the search.
//!
//! The walk runs on a thread of its own and stops as soon as the search
//! changes. It doesn't follow links to folders, skips hidden folders unless
//! hidden files are shown, and stays out of `/proc`, `/sys`, `/dev` and
//! network shares (unless the search starts inside one).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use iced::Task;

use crate::folder::{Count, Entry};
use crate::mime::{self, Database};
use crate::{Files, Message, places};

/// More than this and the search stops, saying so: narrow it down.
pub const LIMIT: usize = 5000;
pub const SEARCH_ID: &str = "search";

pub struct Search {
    pub query: String,
    /// The folder searched, and the folder shown again when it ends.
    pub root: PathBuf,
    /// Results are showing (Enter was pressed at least once).
    pub shown: bool,
    pub running: bool,
    pub truncated: bool,
    /// The query the results are for.
    pub asked: String,
    generation: Arc<AtomicU64>,
}

#[derive(Debug, Clone)]
pub enum Find {
    Open,
    Edit(String),
    Run,
    Found(Found),
    Close,
}

#[derive(Debug, Clone)]
pub struct Found {
    pub generation: u64,
    pub entries: Vec<Entry>,
    pub done: bool,
    pub truncated: bool,
}

/// Every word, lower-cased.
pub fn words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

pub fn matches(name: &str, words: &[String]) -> bool {
    let name = name.to_lowercase();
    !words.is_empty() && words.iter().all(|w| name.contains(w.as_str()))
}

fn skipped(dir: &Path, root: &Path) -> bool {
    const SYSTEM: [&str; 3] = ["/proc", "/sys", "/dev"];
    if SYSTEM.iter().any(|s| dir == Path::new(s)) {
        return true;
    }
    // Network shares through GVfs: only when the search began inside one.
    match places::gvfs_root(dir) {
        Some(_) => places::gvfs_root(root).is_none(),
        None => std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|r| dir == Path::new(&r).join("gvfs")) && places::gvfs_root(root).is_none(),
    }
}

/// "in Documents/Work" from the folder searched.
pub fn location(path: &Path, root: &Path) -> String {
    let parent = path.parent().unwrap_or(root);
    match parent.strip_prefix(root) {
        Ok(rel) if rel.as_os_str().is_empty() => crate::view::folder_name(root),
        Ok(rel) => format!("{}/{}", crate::view::folder_name(root), rel.display()),
        Err(_) => parent.display().to_string(),
    }
}

fn entry(path: PathBuf, link: bool, db: &Database, root: &Path) -> Entry {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let meta = std::fs::metadata(&path).or_else(|_| std::fs::symlink_metadata(&path));
    let (is_dir, size, modified, exec) = match &meta {
        Ok(m) => {
            use std::os::unix::fs::PermissionsExt;
            (m.is_dir(), m.len(), m.modified().ok(), m.permissions().mode() & 0o111 != 0)
        }
        Err(_) => (false, 0, None, false),
    };
    let mime = if is_dir { mime::DIRECTORY.to_string() } else { db.guess(&name, exec) };
    let note = location(&path, root);
    Entry { hidden: name.starts_with('.') || name.ends_with('~'), name, path, is_dir, is_link: link, size, modified, mime, items: Count::Pending, icon: Vec::new(), note }
}

/// Walk `root` on a thread, sending what matches in batches.
pub fn run(root: PathBuf, query: &str, hidden: bool, generation: u64, current: Arc<AtomicU64>) -> iced::futures::channel::mpsc::UnboundedReceiver<Found> {
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    let wanted = words(query);
    std::thread::spawn(move || {
        let db = Database::load();
        let started = std::time::Instant::now();
        let mut batch = Vec::new();
        let mut sent_at = std::time::Instant::now();
        let mut found = 0usize;
        let mut truncated = false;
        let mut queue = std::collections::VecDeque::from([root.clone()]);
        'walk: while let Some(dir) = queue.pop_front() {
            if current.load(Ordering::Relaxed) != generation {
                return;
            }
            let Ok(list) = std::fs::read_dir(&dir) else { continue };
            for item in list.flatten() {
                let name = item.file_name().to_string_lossy().into_owned();
                let is_hidden = name.starts_with('.') || name.ends_with('~');
                if is_hidden && !hidden {
                    continue;
                }
                let kind = item.file_type().ok();
                let link = kind.is_some_and(|k| k.is_symlink());
                let path = item.path();
                if kind.is_some_and(|k| k.is_dir()) && !skipped(&path, &root) {
                    queue.push_back(path.clone());
                }
                if matches(&name, &wanted) {
                    batch.push(entry(path, link, &db, &root));
                    found += 1;
                    if found >= LIMIT {
                        truncated = true;
                        break 'walk;
                    }
                }
            }
            if !batch.is_empty() && (batch.len() >= 200 || sent_at.elapsed().as_millis() >= 120) {
                let entries = std::mem::take(&mut batch);
                if tx.unbounded_send(Found { generation, entries, done: false, truncated: false }).is_err() {
                    return;
                }
                sent_at = std::time::Instant::now();
            }
        }
        tracing::info!(root = %root.display(), found, truncated, ms = started.elapsed().as_millis() as u64, "search finished");
        let _ = tx.unbounded_send(Found { generation, entries: batch, done: true, truncated });
    });
    rx
}

impl Files {
    pub fn searching(&self) -> bool {
        self.search.as_ref().is_some_and(|s| s.shown)
    }

    /// Leave search: the folder it began in comes back.
    pub fn end_search(&mut self) -> Task<Message> {
        let Some(s) = self.search.take() else { return Task::none() };
        s.generation.fetch_add(1, Ordering::Relaxed);
        if s.shown {
            self.load(s.root);
            return Task::batch([self.scroll_top(), self.start_counting()]);
        }
        Task::none()
    }

    /// Stop looking, keeping what's found so far.
    pub fn stop_search(&mut self) {
        if let Some(s) = &mut self.search {
            if s.running {
                s.generation.fetch_add(1, Ordering::Relaxed);
                s.running = false;
                s.truncated = true;
            }
        }
    }

    /// Going somewhere else ends a search without showing its folder again.
    pub fn drop_search(&mut self) {
        if let Some(s) = self.search.take() {
            s.generation.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Search again, as F5 does for a folder.
    pub fn rerun_search(&mut self) -> Task<Message> {
        if let Some(s) = &mut self.search {
            s.query = s.asked.clone();
        }
        self.find(Find::Run)
    }

    pub fn find(&mut self, f: Find) -> Task<Message> {
        match f {
            Find::Open => {
                if self.is_remote() {
                    self.notice("Search looks through folders on disk. Open a folder (or a connected share) first.");
                    return Task::none();
                }
                if self.search.is_none() {
                    self.location = None;
                    self.search = Some(Search {
                        query: String::new(),
                        root: self.dir.clone(),
                        shown: false,
                        running: false,
                        truncated: false,
                        asked: String::new(),
                        generation: Arc::new(AtomicU64::new(0)),
                    });
                }
                iced::widget::operation::focus(SEARCH_ID)
            }
            Find::Edit(v) => {
                if let Some(s) = &mut self.search {
                    s.query = v;
                }
                Task::none()
            }
            Find::Run => {
                let hidden = self.prefs.show_hidden;
                let Some(s) = &mut self.search else { return Task::none() };
                if words(&s.query).is_empty() {
                    self.notice("Type part of a name to search for.");
                    return Task::none();
                }
                let generation = s.generation.fetch_add(1, Ordering::Relaxed) + 1;
                s.shown = true;
                s.running = true;
                s.truncated = false;
                s.asked = s.query.trim().to_string();
                let rx = run(s.root.clone(), &s.asked, hidden, generation, s.generation.clone());
                tracing::info!(root = %s.root.display(), query = %s.asked, "search started");
                self.all.clear();
                self.refilter(&[]);
                self.error = None;
                self.remote_note = None;
                Task::batch([self.scroll_top(), Task::run(rx, |f| Message::Find(Find::Found(f)))])
            }
            Find::Found(found) => {
                let Some(s) = &mut self.search else { return Task::none() };
                if found.generation != s.generation.load(Ordering::Relaxed) {
                    return Task::none();
                }
                if found.done {
                    s.running = false;
                    s.truncated = found.truncated;
                }
                if found.entries.is_empty() {
                    return Task::none();
                }
                let keep = self.selected_names();
                self.all.extend(found.entries);
                self.refilter(&keep);
                if found.done {
                    let names: Vec<&str> = self.all.iter().map(|e| e.name.as_str()).take(50).collect();
                    tracing::info!(items = self.all.len(), names = ?names, "search shown");
                }
                self.start_counting()
            }
            Find::Close => self.end_search(),
        }
    }

    /// What the search bar says: how many found, still looking, or why it stopped.
    pub fn search_status(&self) -> Option<String> {
        let s = self.search.as_ref().filter(|s| s.shown)?;
        let n = self.all.len();
        let what = if n == 1 { "1 item".to_string() } else { format!("{n} items") };
        Some(if s.running {
            format!("Searching\u{2026} {what} so far")
        } else if s.truncated && n >= LIMIT {
            format!("Stopped at {what}: add a word to narrow the search")
        } else if s.truncated {
            format!("Stopped: {what} found so far")
        } else if n == 0 {
            format!("Nothing named like \u{201c}{}\u{201d} here", s.asked)
        } else {
            what
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_matches() {
        let w = words("Tax 2024");
        assert!(matches("tax-return-2024.pdf", &w));
        assert!(matches("2024 TAX.ods", &w));
        assert!(!matches("tax-return-2023.pdf", &w));
        assert!(!matches("anything", &words("   ")));
    }

    #[test]
    fn finds_below_and_skips_hidden() {
        let root = std::env::temp_dir().join(format!("strider-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Work/Old")).unwrap();
        std::fs::create_dir_all(root.join(".secret")).unwrap();
        for f in ["Work/report.txt", "Work/Old/report-2019.txt", ".secret/report.txt", "notes.txt"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        let current = Arc::new(AtomicU64::new(1));
        let mut rx = run(root.clone(), "report", false, 1, current.clone());
        let mut names = Vec::new();
        loop {
            match iced::futures::executor::block_on(iced::futures::StreamExt::next(&mut rx)) {
                Some(f) => {
                    names.extend(f.entries.iter().map(|e| (e.name.clone(), e.note.clone())));
                    if f.done {
                        break;
                    }
                }
                None => break,
            }
        }
        names.sort();
        let base = crate::view::folder_name(&root);
        assert_eq!(names, vec![("report-2019.txt".into(), format!("{base}/Work/Old")), ("report.txt".into(), format!("{base}/Work"))]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
