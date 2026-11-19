//! A folder's contents, read from disk: names, types, sizes and dates, sorted
//! the way old Nautilus sorted them (folders first, then by the chosen key,
//! names compared the way people read numbers).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::mime::{self, Database};

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_link: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub mime: String,
    /// For a folder: how many items it holds. Counted in the background
    /// after the folder is shown, so a folder of many folders opens at once.
    pub items: Count,
    /// For places that aren't files (a drive, a server): the icon theme's
    /// names for its icon. Empty for files and folders on disk.
    pub icon: Vec<String>,
    /// What it is, when the type alone doesn't say: "FellowshipNAS", "Drive".
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    /// Not counted yet.
    Pending,
    Items(usize),
    Unreadable,
    /// A place (a drive, a server), not a folder to count.
    Place,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum SortKey {
    #[default]
    Name,
    Size,
    Type,
    Modified,
}

impl SortKey {
    pub const ALL: [SortKey; 4] = [SortKey::Name, SortKey::Size, SortKey::Type, SortKey::Modified];
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "Name",
            SortKey::Size => "Size",
            SortKey::Type => "Type",
            SortKey::Modified => "Date Modified",
        }
    }
}

/// Everything in a folder, hidden files included (the view filters them).
pub fn read(dir: &Path, db: &Database) -> Result<Vec<Entry>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| explain(dir, &e))?;
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let link = entry.file_type().map(|t| t.is_symlink()).unwrap_or(false);
        // Follow links for what they point at; a broken link is still shown.
        let meta = std::fs::metadata(&path).or_else(|_| entry.metadata());
        let (is_dir, size, modified, exec) = match &meta {
            Ok(m) => {
                use std::os::unix::fs::PermissionsExt;
                (m.is_dir(), m.len(), m.modified().ok(), m.permissions().mode() & 0o111 != 0)
            }
            Err(_) => (false, 0, None, false),
        };
        let mime = if is_dir { mime::DIRECTORY.to_string() } else { db.guess(&name, exec) };
        let items = Count::Pending;
        out.push(Entry { hidden: name.starts_with('.') || name.ends_with('~'), name, path, is_dir, is_link: link, size, modified, mime, items, icon: Vec::new(), note: String::new() });
    }
    Ok(out)
}

fn explain(dir: &Path, e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!("You don't have permission to open {}.", dir.display()),
        std::io::ErrorKind::NotFound => format!("{} doesn't exist.", dir.display()),
        _ => format!("{} couldn't be opened: {e}", dir.display()),
    }
}

/// One folder's item count, as the background counter finds it.
pub fn count(dir: &Path) -> Count {
    match std::fs::read_dir(dir) {
        Ok(entries) => Count::Items(entries.count()),
        Err(_) => Count::Unreadable,
    }
}

/// A batch of counts from the background counter; `done` on the last.
#[derive(Debug, Clone)]
pub struct Counted {
    pub generation: u64,
    pub counts: Vec<(PathBuf, Count)>,
    pub done: bool,
}

/// Count the items in each folder on a thread of its own, sending results
/// back in small batches so the view fills in as they arrive. It stops as
/// soon as `current` moves on from `generation` (another folder was opened).
pub fn count_in_background(
    dirs: Vec<PathBuf>,
    generation: u64,
    current: std::sync::Arc<std::sync::atomic::AtomicU64>,
) -> iced::futures::channel::mpsc::UnboundedReceiver<Counted> {
    use std::sync::atomic::Ordering;
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    // Tests set this to make every count slow, standing in for a cold disk
    // or a network share, to prove opening never waits for counting.
    let delay = std::env::var("FELLOWSHIP_FILES_COUNT_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok());
    std::thread::spawn(move || {
        let mut batch = Vec::new();
        let mut sent = std::time::Instant::now();
        for dir in dirs {
            if current.load(Ordering::Relaxed) != generation {
                return;
            }
            if let Some(ms) = delay {
                std::thread::sleep(std::time::Duration::from_millis(ms));
            }
            let n = count(&dir);
            batch.push((dir, n));
            if batch.len() >= 64 || sent.elapsed().as_millis() >= 50 {
                if tx.unbounded_send(Counted { generation, counts: std::mem::take(&mut batch), done: false }).is_err() {
                    return;
                }
                sent = std::time::Instant::now();
            }
        }
        let _ = tx.unbounded_send(Counted { generation, counts: batch, done: true });
    });
    rx
}

/// Sort: folders first, then by the key, names in natural order.
pub fn sort(entries: &mut [Entry], key: SortKey, reverse: bool, db: &Database) {
    entries.sort_by(|a, b| {
        let by_key = match key {
            SortKey::Name => natural(&a.name, &b.name),
            SortKey::Size => a.size.cmp(&b.size).then_with(|| natural(&a.name, &b.name)),
            SortKey::Type => db.describe(&a.mime).cmp(&db.describe(&b.mime)).then_with(|| natural(&a.name, &b.name)),
            SortKey::Modified => a.modified.cmp(&b.modified).then_with(|| natural(&a.name, &b.name)),
        };
        b.is_dir.cmp(&a.is_dir).then(if reverse { by_key.reverse() } else { by_key })
    });
}

/// "file2" before "file10", case ignored, a leading dot ignored.
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| s.trim_start_matches('.').to_lowercase();
    let (a, b) = (key(a), key(b));
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut n = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    n.push(c);
                    x.next();
                }
                let mut m = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    m.push(d);
                    y.next();
                }
                let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let ord = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// "2.3 KB", "40.2 GB": decimal units, as GNOME 2.2x showed them.
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return if bytes == 1 { "1 byte".into() } else { format!("{bytes} bytes") };
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// Free space on the disk holding a folder.
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0).then(|| st.f_bavail as u64 * st.f_frsize as u64)
}

/// Seconds since 1970, as the thumbnail cache records modification times.
pub fn secs(t: Option<SystemTime>) -> u64 {
    t.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

/// Whether Files makes a thumbnail for this kind of file.
pub fn thumbnailable(e: &Entry) -> bool {
    !e.is_dir
        && matches!(
            e.mime.as_str(),
            "image/jpeg" | "image/png" | "image/webp" | "image/gif" | "image/bmp" | "image/tiff" | "image/x-tga"
        )
}

/// A folder's own stamp, which changes when anything is added, removed or
/// renamed in it: what the view polls to follow changes on disk.
pub fn stamp(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).and_then(|m| m.modified()).ok()
}

/// "Today at 3:14 PM", "Yesterday at 9:02 AM", else "Tue 18 Nov 2026 3:14 PM".
pub fn date_text(when: Option<SystemTime>) -> String {
    let Some(when) = when else { return "—".into() };
    let when: chrono::DateTime<chrono::Local> = when.into();
    let today = chrono::Local::now().date_naive();
    let day = when.date_naive();
    if day == today {
        format!("Today at {}", when.format("%-I:%M %p"))
    } else if Some(day) == today.pred_opt() {
        format!("Yesterday at {}", when.format("%-I:%M %p"))
    } else {
        when.format("%a %-d %b %Y %-I:%M %p").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_and_sizes() {
        let mut names = vec!["file10", "File2", ".bashrc", "file1", "apple"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["apple", ".bashrc", "file1", "File2", "file10"]);
        assert_eq!(size_text(1), "1 byte");
        assert_eq!(size_text(2300), "2.3 KB");
        assert_eq!(size_text(40_200_000_000), "40.2 GB");
    }
}
