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
//! network shares (unless the search starts inside one). A share's own folder
//! can still be found by name, without asking its server anything: one that's
//! gone can't hold the search up.
//!
//! With the file index (`fellowship-indexd`, fellowship-desktop's
//! `docs/file-index-plan.md`), results come as you type: the index answers
//! at once and names the folders it doesn't cover, which are then walked as
//! before, so nothing is missed. Without it, search is as it always was.
//! Sort and filter (Chris, 2026-12-11) is a row under the field, off until
//! turned on, that sorts by best match and filters by type, date and size.

use std::collections::HashSet;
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
    /// Whether the file index answers: None until asked.
    pub indexed: Option<bool>,
    /// Folders the index doesn't cover, walked after its answer.
    pub looking_in: usize,
    /// The whole folder is walked: no index, or it hasn't covered it yet.
    pub walking_all: bool,
    pub sort: SearchSort,
    pub kind: KindFilter,
    pub when: WhenFilter,
    pub size: SizeFilter,
    /// Which keystroke a search as you type waits for.
    typing: u64,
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
    /// A pause in typing: search, if nothing was typed since.
    Typed(u64),
    /// The file index's answer for a search.
    Asked(u64, Result<Asked, String>),
    Found(Found),
    Close,
    /// Sort and filter: show the row and use it, or not.
    ToggleRow,
    Sort(SearchSort),
    Kind(KindFilter),
    When(WhenFilter),
    Size(SizeFilter),
}

/// The index's answer: what it has, the folders to walk, and the indexed
/// folders inside those not to walk again.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    pub hits: Vec<PathBuf>,
    pub more: bool,
    pub uncovered: Vec<PathBuf>,
    pub covered: Vec<PathBuf>,
}

/// How long typing pauses before a search starts.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(150);

/// Ask the file index. Err: it isn't there, or didn't answer in time.
pub async fn ask_index(root: PathBuf, query: String, hidden: bool) -> Result<Asked, String> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    type Answer = (Vec<(Vec<u8>, bool, u64, i64, i64)>, bool, Vec<(Vec<u8>, String)>, Vec<Vec<u8>>);
    let call = async {
        let conn = zbus::Connection::session().await?;
        let p: zbus::Proxy<'_> = zbus::proxy::Builder::new(&conn)
            .destination("org.fellowship.Index1")?
            .path("/org/fellowship/Index1")?
            .interface("org.fellowship.Index1")?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await?;
        p.call::<_, _, Answer>("Search", &(root.as_os_str().as_bytes(), query.as_str(), hidden, LIMIT as u32)).await
    };
    let (hits, more, uncovered, covered) = tokio::time::timeout(std::time::Duration::from_secs(3), call)
        .await
        .map_err(|_| "the file index didn't answer".to_string())?
        .map_err(|e| e.to_string())?;
    let path = |b: Vec<u8>| PathBuf::from(std::ffi::OsString::from_vec(b));
    Ok(Asked {
        hits: hits.into_iter().map(|h| path(h.0)).collect(),
        more,
        uncovered: uncovered.into_iter().map(|u| path(u.0)).collect(),
        covered: covered.into_iter().map(path).collect(),
    })
}

macro_rules! choice {
    ($name:ident { $first:ident => $first_label:expr $(, $v:ident => $label:expr)* $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub enum $name {
            #[default]
            $first,
            $($v),*
        }
        impl $name {
            pub const ALL: &'static [$name] = &[$name::$first, $($name::$v),*];
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(match self { $name::$first => $first_label, $($name::$v => $label),* })
            }
        }
    };
}

choice!(SearchSort { BestMatch => "Sort: best match", Columns => "Sort: by the columns" });
choice!(KindFilter { Any => "Any type", Folders => "Folders", Documents => "Documents", Pictures => "Pictures", Music => "Music", Videos => "Videos", Other => "Other files" });
choice!(WhenFilter { Any => "Modified: any time", Day => "Modified: past day", Week => "Modified: past week", Month => "Modified: past month", Year => "Modified: past year" });
choice!(SizeFilter { Any => "Any size", Small => "Under 1 MB", Medium => "1 MB to 100 MB", Large => "Over 100 MB" });

impl KindFilter {
    pub fn holds(self, e: &Entry) -> bool {
        let m = e.mime.as_str();
        let document = m.starts_with("text/")
            || m.starts_with("application/vnd.oasis.opendocument")
            || m.starts_with("application/vnd.openxmlformats-officedocument")
            || matches!(m, "application/pdf" | "application/msword" | "application/rtf" | "application/epub+zip" | "application/vnd.ms-excel" | "application/vnd.ms-powerpoint");
        match self {
            KindFilter::Any => true,
            KindFilter::Folders => e.is_dir,
            KindFilter::Documents => !e.is_dir && document,
            KindFilter::Pictures => !e.is_dir && m.starts_with("image/"),
            KindFilter::Music => !e.is_dir && m.starts_with("audio/"),
            KindFilter::Videos => !e.is_dir && m.starts_with("video/"),
            KindFilter::Other => !e.is_dir && !document && !["image/", "audio/", "video/"].iter().any(|k| m.starts_with(k)),
        }
    }
}

impl WhenFilter {
    pub fn holds(self, e: &Entry, now: std::time::SystemTime) -> bool {
        let days = match self {
            WhenFilter::Any => return true,
            WhenFilter::Day => 1,
            WhenFilter::Week => 7,
            WhenFilter::Month => 30,
            WhenFilter::Year => 365,
        };
        e.modified.and_then(|m| now.duration_since(m).ok()).is_some_and(|age| age.as_secs() <= days * 86_400)
    }
}

impl SizeFilter {
    pub fn holds(self, e: &Entry) -> bool {
        const MB: u64 = 1_000_000;
        match self {
            SizeFilter::Any => true,
            _ if e.is_dir => false,
            SizeFilter::Small => e.size < MB,
            SizeFilter::Medium => (MB..=100 * MB).contains(&e.size),
            SizeFilter::Large => e.size > 100 * MB,
        }
    }
}

/// Lower is better: the whole name, then starting with the first word, then
/// every word starting a word of the name, then anywhere.
pub fn best_match(name: &str, words: &[String]) -> u8 {
    let n = name.to_lowercase();
    let stem = n.rsplit_once('.').map_or(n.as_str(), |(s, _)| s);
    let joined = words.join(" ");
    if n == joined || stem == joined {
        0
    } else if words.first().is_some_and(|w| n.starts_with(w.as_str())) {
        1
    } else if words.iter().all(|w| n.match_indices(w.as_str()).any(|(i, _)| i == 0 || !n[..i].chars().next_back().is_some_and(char::is_alphanumeric))) {
        2
    } else {
        3
    }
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

/// Linux's names for file systems that are on another computer. `autofs` is
/// here because looking inside connects whatever it stands for.
fn is_network(kind: &str) -> bool {
    const KINDS: [&str; 16] = [
        "nfs", "nfs4", "cifs", "smb3", "smbfs", "9p", "afs", "ceph", "ncpfs", "autofs", "davfs", "fuse.sshfs", "fuse.rclone", "fuse.davfs2",
        "fuse.curlftpfs", "fuse.glusterfs",
    ];
    KINDS.contains(&kind)
}

/// The network shares mounted below `root`, or none when `root` is itself
/// inside one. Read from the kernel's list, never from the shares.
fn shares_below(root: &Path, mountinfo: &str) -> HashSet<PathBuf> {
    // A later mount at the same place hides the earlier one.
    let mut mounts = std::collections::HashMap::new();
    for line in mountinfo.lines() {
        let Some((before, after)) = line.split_once(" - ") else { continue };
        let (Some(at), Some(kind)) = (before.split(' ').nth(4), after.split(' ').next()) else { continue };
        mounts.insert(PathBuf::from(crate::nfs::octal(at)), is_network(kind));
    }
    let inside = mounts.iter().filter(|(at, _)| root.starts_with(at)).max_by_key(|(at, _)| at.components().count());
    if inside.is_some_and(|(_, network)| *network) {
        return HashSet::new();
    }
    mounts.into_iter().filter(|(at, network)| *network && at.starts_with(root)).map(|(at, _)| at).collect()
}

/// The same, as paths the walk from `root` will meet.
fn shares_met(root: &Path) -> HashSet<PathBuf> {
    // The kernel's list has real paths; `root` may go through a link.
    let Ok(real) = std::fs::canonicalize(root) else { return HashSet::new() };
    let info = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
    shares_below(&real, &String::from_utf8_lossy(&info)).into_iter().filter_map(|at| Some(root.join(at.strip_prefix(&real).ok()?))).collect()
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

/// A share's own folder, found by its name: nothing about it is asked of the
/// server, not even how many items it holds.
fn share_entry(path: PathBuf, link: bool, root: &Path) -> Entry {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let note = location(&path, root);
    Entry {
        hidden: name.starts_with('.') || name.ends_with('~'),
        name,
        path,
        is_dir: true,
        is_link: link,
        size: 0,
        modified: None,
        mime: mime::DIRECTORY.to_string(),
        items: Count::Place,
        icon: Vec::new(),
        note,
    }
}

/// Walk `root` on a thread, sending what matches in batches.
pub fn run(root: PathBuf, query: &str, hidden: bool, generation: u64, current: Arc<AtomicU64>) -> iced::futures::channel::mpsc::UnboundedReceiver<Found> {
    let start = vec![root.clone()];
    run_from(root, query, hidden, generation, current, Asked { uncovered: start, ..Asked::default() })
}

/// The index's answer first, each checked on disk, then a walk through the
/// folders it doesn't cover, staying out of those it does.
pub fn run_from(root: PathBuf, query: &str, hidden: bool, generation: u64, current: Arc<AtomicU64>, asked: Asked) -> iced::futures::channel::mpsc::UnboundedReceiver<Found> {
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    let wanted = words(query);
    std::thread::spawn(move || {
        let db = Database::load();
        let shares = shares_met(&root);
        let covered: HashSet<PathBuf> = asked.covered.into_iter().collect();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let started = std::time::Instant::now();
        let mut batch = Vec::new();
        let mut sent_at = std::time::Instant::now();
        let mut found = 0usize;
        let mut truncated = asked.more;
        // What the index has: shown at once, if it's still there.
        for path in asked.hits {
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if seen.insert(path.clone()) {
                batch.push(entry(path, meta.file_type().is_symlink(), &db, &root));
                found += 1;
            }
        }
        // As many as are shown already: the walk would only add past them.
        if found >= LIMIT || truncated {
            let _ = tx.unbounded_send(Found { generation, entries: batch, done: true, truncated: true });
            return;
        }
        if !batch.is_empty() && tx.unbounded_send(Found { generation, entries: std::mem::take(&mut batch), done: false, truncated: false }).is_err() {
            return;
        }
        // A folder the index left out may itself be what's searched for.
        for start in asked.uncovered.iter().filter(|p| **p != root) {
            let name = start.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let is_hidden = name.starts_with('.') || name.ends_with('~');
            if (hidden || !is_hidden) && matches(&name, &wanted) && seen.insert(start.clone()) {
                let link = std::fs::symlink_metadata(start).is_ok_and(|m| m.file_type().is_symlink());
                batch.push(if shares.contains(start) { share_entry(start.clone(), link, &root) } else { entry(start.clone(), link, &db, &root) });
                found += 1;
            }
        }
        let mut queue: std::collections::VecDeque<PathBuf> = asked.uncovered.into_iter().filter(|p| !shares.contains(p) || *p == root).collect();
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
                let share = shares.contains(&path);
                if kind.is_some_and(|k| k.is_dir()) && !share && !covered.contains(&path) && !skipped(&path, &root) {
                    queue.push_back(path.clone());
                }
                if matches(&name, &wanted) && seen.insert(path.clone()) {
                    // GVfs's shares show as links in ~/Network.
                    let share = share || (link && crate::links::real(&path).is_some());
                    batch.push(if share { share_entry(path, link, &root) } else { entry(path, link, &db, &root) });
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

impl Search {
    /// Filters in use, beside the sort.
    pub fn active_filters(&self) -> usize {
        [self.kind != KindFilter::Any, self.when != WhenFilter::Any, self.size != SizeFilter::Any].iter().filter(|x| **x).count()
    }

    /// Sort and filter, when the row is on: keep what the filters allow,
    /// best matches first if so chosen.
    pub fn shape(&self, v: &mut Vec<Entry>) {
        let now = std::time::SystemTime::now();
        v.retain(|e| self.kind.holds(e) && self.when.holds(e, now) && self.size.holds(e));
        if self.sort == SearchSort::BestMatch {
            let w = words(&self.asked);
            v.sort_by_cached_key(|e| (best_match(&e.name, &w), e.name.chars().count()));
        }
    }
}

impl Files {
    fn reshape(&mut self, f: impl FnOnce(&mut Search)) -> Task<Message> {
        if let Some(s) = &mut self.search {
            f(s);
        }
        let keep = self.selected_names();
        self.refilter(&keep);
        Task::none()
    }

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
                        indexed: None,
                        looking_in: 0,
                        walking_all: false,
                        sort: SearchSort::default(),
                        kind: KindFilter::default(),
                        when: WhenFilter::default(),
                        size: SizeFilter::default(),
                        typing: 0,
                    });
                }
                iced::widget::operation::focus(SEARCH_ID)
            }
            Find::Edit(v) => {
                let Some(s) = &mut self.search else { return Task::none() };
                s.query = v;
                // With the index, results come as you type.
                if s.indexed == Some(false) || words(&s.query).is_empty() {
                    return Task::none();
                }
                s.typing += 1;
                let t = s.typing;
                Task::perform(tokio::time::sleep(PAUSE), move |_| Message::Find(Find::Typed(t)))
            }
            Find::Typed(t) => {
                let Some(s) = &self.search else { return Task::none() };
                if s.typing != t || (s.shown && s.query.trim() == s.asked) {
                    return Task::none();
                }
                self.find(Find::Run)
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
                s.looking_in = 0;
                s.walking_all = false;
                tracing::info!(root = %s.root.display(), query = %s.asked, "search started");
                let task = if s.indexed == Some(false) {
                    // No index: walk everything, as always.
                    s.walking_all = true;
                    let rx = run(s.root.clone(), &s.asked, hidden, generation, s.generation.clone());
                    Task::run(rx, |f| Message::Find(Find::Found(f)))
                } else {
                    Task::perform(ask_index(s.root.clone(), s.asked.clone(), hidden), move |r| Message::Find(Find::Asked(generation, r)))
                };
                self.all.clear();
                self.refilter(&[]);
                self.error = None;
                self.remote_note = None;
                Task::batch([self.scroll_top(), task])
            }
            Find::Asked(generation, answer) => {
                let hidden = self.prefs.show_hidden;
                let Some(s) = &mut self.search else { return Task::none() };
                if generation != s.generation.load(Ordering::Relaxed) {
                    return Task::none();
                }
                let asked = match answer {
                    Ok(a) => {
                        s.indexed = Some(true);
                        a
                    }
                    Err(why) => {
                        tracing::info!(%why, "no file index: walking the folders");
                        s.indexed = Some(false);
                        Asked { uncovered: vec![s.root.clone()], ..Asked::default() }
                    }
                };
                s.walking_all = asked.uncovered.contains(&s.root);
                s.looking_in = asked.uncovered.iter().filter(|p| **p != s.root).count();
                let rx = run_from(s.root.clone(), &s.asked, hidden, generation, s.generation.clone(), asked);
                Task::run(rx, |f| Message::Find(Find::Found(f)))
            }
            Find::ToggleRow => {
                self.prefs.search_filters = !self.prefs.search_filters;
                self.prefs.save();
                let keep = self.selected_names();
                self.refilter(&keep);
                Task::none()
            }
            Find::Sort(v) => self.reshape(|s| s.sort = v),
            Find::Kind(v) => self.reshape(|s| s.kind = v),
            Find::When(v) => self.reshape(|s| s.when = v),
            Find::Size(v) => self.reshape(|s| s.size = v),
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
        let shown = self.visible.len();
        let what = if self.prefs.search_filters && s.active_filters() > 0 && shown != n {
            format!("{shown} of {what}")
        } else {
            what
        };
        Some(if s.running && !s.walking_all && s.looking_in > 0 {
            let folders = if s.looking_in == 1 { "1 folder".to_string() } else { format!("{} folders", s.looking_in) };
            format!("{what} \u{b7} also looking in {folders} that aren\u{2019}t indexed\u{2026}")
        } else if s.running {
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

    fn collect(mut rx: iced::futures::channel::mpsc::UnboundedReceiver<Found>) -> Vec<(String, String)> {
        let mut out = Vec::new();
        while let Some(f) = iced::futures::executor::block_on(iced::futures::StreamExt::next(&mut rx)) {
            out.extend(f.entries.iter().map(|e| (e.name.clone(), e.note.clone())));
            if f.done {
                break;
            }
        }
        out.sort();
        out
    }

    fn scratch(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("strider-search-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn the_index_first_then_what_it_doesnt_cover() {
        let root = scratch("indexed");
        for d in ["Docs", "code/target", ".git/report"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in ["Docs/report.txt", "Docs/report-old.txt", "code/target/report.o"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        // The index has the two in Docs, and one deleted since; it says
        // target wasn't indexed, and it has the second Docs file twice.
        let asked = Asked {
            hits: vec![root.join("Docs/report.txt"), root.join("Docs/gone-report.txt"), root.join("Docs/report-old.txt")],
            more: false,
            uncovered: vec![root.join("code/target")],
            covered: Vec::new(),
        };
        let rx = run_from(root.clone(), "report", false, 1, Arc::new(AtomicU64::new(1)), asked);
        let names: Vec<String> = collect(rx).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["report-old.txt", "report.o", "report.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn outside_the_index_its_folders_are_not_walked_again() {
        let root = scratch("outside");
        for d in ["indexed/sub", "other"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in ["indexed/sub/plan.txt", "other/plan.txt"] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        // The walk would find indexed/sub/plan.txt too; the index answered
        // with nothing for it, so nothing must come from walking there.
        let asked = Asked { hits: Vec::new(), more: false, uncovered: vec![root.clone()], covered: vec![root.join("indexed")] };
        let rx = run_from(root.clone(), "plan", false, 1, Arc::new(AtomicU64::new(1)), asked);
        let found = collect(rx);
        assert_eq!(found.len(), 1);
        assert!(found[0].1.ends_with("/other"), "{found:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_left_out_folder_can_itself_be_found() {
        let root = scratch("leftout");
        std::fs::create_dir_all(root.join("build-target")).unwrap();
        let asked = Asked { uncovered: vec![root.join("build-target")], ..Asked::default() };
        let rx = run_from(root.clone(), "target", false, 1, Arc::new(AtomicU64::new(1)), asked);
        assert_eq!(collect(rx).into_iter().map(|(n, _)| n).collect::<Vec<_>>(), ["build-target"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn best_matches_first() {
        let w = words("report");
        let mut names = vec!["annual-report.pdf", "my_report_draft", "reports-2024", "report.pdf", "unreported.txt"];
        names.sort_by_key(|n| (best_match(n, &w), n.len()));
        assert_eq!(names, ["report.pdf", "reports-2024", "my_report_draft", "annual-report.pdf", "unreported.txt"]);
        assert_eq!(best_match("Tax Report 2024.ods", &words("tax report")), 1);
        assert_eq!(best_match("2024 tax report.ods", &words("tax report")), 2);
    }

    #[test]
    fn filters() {
        let e = |name: &str, mime: &str, dir: bool, size: u64, days: u64| Entry {
            hidden: false,
            name: name.into(),
            path: name.into(),
            is_dir: dir,
            is_link: false,
            size,
            modified: Some(std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400 + 60)),
            mime: mime.into(),
            items: Count::Pending,
            icon: Vec::new(),
            note: String::new(),
        };
        let now = std::time::SystemTime::now();
        let pdf = e("a.pdf", "application/pdf", false, 2_000_000, 3);
        let odt = e("b.odt", "application/vnd.oasis.opendocument.text", false, 10, 40);
        let jpg = e("c.jpg", "image/jpeg", false, 200_000_000, 400);
        let dir = e("d", mime::DIRECTORY, true, 0, 0);
        assert!(KindFilter::Documents.holds(&pdf) && KindFilter::Documents.holds(&odt) && !KindFilter::Documents.holds(&jpg));
        assert!(KindFilter::Folders.holds(&dir) && !KindFilter::Folders.holds(&pdf));
        assert!(KindFilter::Other.holds(&e("x.zip", "application/zip", false, 1, 1)) && !KindFilter::Other.holds(&pdf));
        assert!(WhenFilter::Week.holds(&pdf, now) && !WhenFilter::Week.holds(&odt, now) && WhenFilter::Year.holds(&odt, now) && !WhenFilter::Year.holds(&jpg, now));
        assert!(SizeFilter::Medium.holds(&pdf) && SizeFilter::Small.holds(&odt) && SizeFilter::Large.holds(&jpg) && !SizeFilter::Small.holds(&dir));
        assert!(SizeFilter::Any.holds(&dir) && WhenFilter::Any.holds(&jpg, now));
    }

    /// Against a running fellowship-indexd: `STRIDER_INDEX_ROOT` set to a
    /// folder it indexes, on the session bus this test runs on.
    #[test]
    #[ignore]
    fn asks_a_running_index() {
        let Some(root) = std::env::var_os("STRIDER_INDEX_ROOT").map(PathBuf::from) else { return };
        let q = std::env::var("STRIDER_INDEX_QUERY").unwrap_or_else(|_| "report".into());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let t = std::time::Instant::now();
        let asked = rt.block_on(ask_index(root.clone(), q.clone(), false)).expect("the index answers");
        let ms = t.elapsed().as_millis();
        let n = asked.hits.len();
        let both = collect(run_from(root.clone(), &q, false, 1, Arc::new(AtomicU64::new(1)), asked));
        let walked = collect(run(root.clone(), &q, false, 1, Arc::new(AtomicU64::new(1))));
        eprintln!("index answered in {ms} ms with {n}; {} in all; walking finds {}", both.len(), walked.len());
        if walked.len() >= LIMIT {
            // Both stop at the limit, each with its own first few thousand.
            assert_eq!(both.len(), LIMIT);
        } else {
            assert_eq!(both, walked);
        }
    }

    #[test]
    fn network_shares_below_are_known() {
        let info = "22 1 8:2 / / rw - ext4 /dev/sda2 rw\n\
            30 22 8:3 / /home/chris/Disk rw - btrfs /dev/sdb1 rw\n\
            36 22 0:50 / /home/chris/Network/My\\040Films rw,nosuid shared:1 - nfs4 nas:/x rw\n\
            37 22 0:51 / /home/chris/box rw - fuse.sshfs box: rw\n\
            38 36 0:52 / /home/chris/Network/My\\040Films/Old rw - nfs4 nas:/x/Old rw\n\
            39 22 0:53 / /mnt/tank rw - cifs //nas/tank rw\n";
        let below = |root: &str| {
            let mut v: Vec<String> = shares_below(Path::new(root), info).into_iter().map(|p| p.display().to_string()).collect();
            v.sort();
            v
        };
        let films = "/home/chris/Network/My Films";
        assert_eq!(below("/home/chris"), [films.to_string(), format!("{films}/Old"), "/home/chris/box".into()]);
        assert_eq!(below("/home/chris/Network"), [films.to_string(), format!("{films}/Old")]);
        assert!(below("/home/chris/Disk").is_empty());
        assert!(below("/home/ch").is_empty());
        assert_eq!(below("/").len(), 4);
        // Begun inside a share, all of it is searched, the shares in it too.
        assert!(below(films).is_empty());
        assert!(below(&format!("{films}/2019")).is_empty());
    }

    #[test]
    fn the_last_mount_at_a_place_is_the_one_there() {
        let info = "1 0 8:2 / / rw - ext4 a rw\n2 1 0:1 / /h/x rw - nfs n:/x rw\n3 2 0:2 / /h/x rw - tmpfs t rw\n";
        assert!(shares_below(Path::new("/h"), info).is_empty());
    }

    #[test]
    fn a_share_is_shown_without_looking() {
        let e = share_entry("/h/Network/Films".into(), false, Path::new("/h"));
        assert!(e.is_dir && e.items == Count::Place && e.modified.is_none());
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
        while let Some(f) = iced::futures::executor::block_on(iced::futures::StreamExt::next(&mut rx)) {
            names.extend(f.entries.iter().map(|e| (e.name.clone(), e.note.clone())));
            if f.done {
                break;
            }
        }
        names.sort();
        let base = crate::view::folder_name(&root);
        assert_eq!(names, vec![("report-2019.txt".into(), format!("{base}/Work/Old")), ("report.txt".into(), format!("{base}/Work"))]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
