//! What Files remembers: each folder's view, zoom and sort (as old Nautilus
//! did), and the window-wide choices (side pane, status bar, hidden files).
//! Kept in `$XDG_STATE_HOME/fellowship/files.json`.
//!
//! A folder with no zoom of its own opens at the normal zoom, which Settings
//! → Icons → Sizes chooses (`files =` in `~/.config/fellowship/icons`):
//! Small 66 %, Medium 100 %, Large 150 %.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::folder::SortKey;
use fellowship_theme::icons::Size;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum ViewKind {
    #[default]
    Icons,
    List,
}

/// Zoom steps: (percent, icon size in the icon view, icon size in the list).
pub const ZOOMS: [(u32, f32, f32); 7] =
    [(33, 16.0, 16.0), (50, 24.0, 16.0), (66, 32.0, 20.0), (100, 48.0, 24.0), (150, 72.0, 32.0), (200, 96.0, 40.0), (400, 192.0, 48.0)];
/// The 100 % step: the normal zoom at the Medium size, and before sizes, always.
pub const NORMAL_ZOOM: usize = 3;

/// The zoom step a folder with no zoom of its own opens at, for a size.
pub fn zoom_for(size: Size) -> usize {
    size.pick(2, NORMAL_ZOOM, 4)
}

/// The normal zoom at the size chosen in Settings → Icons.
pub fn normal_zoom() -> usize {
    zoom_for(fellowship_theme::icons::current().sizes.files)
}

/// The folder being shown: its view, sort and zoom, the zoom worked out from
/// the normal one when the folder has none of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderPrefs {
    pub view: ViewKind,
    pub zoom: usize,
    pub sort: SortKey,
    pub reverse: bool,
}

impl FolderPrefs {
    fn at(normal: usize) -> Self {
        FolderPrefs { view: ViewKind::Icons, zoom: normal, sort: SortKey::Name, reverse: false }
    }
}

impl Default for FolderPrefs {
    fn default() -> Self {
        FolderPrefs::at(normal_zoom())
    }
}

/// A folder's choices as the file keeps them. A zoom is kept only when the
/// folder has its own, so the others follow the normal zoom when it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Kept {
    view: ViewKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zoom_step: Option<usize>,
    /// Files from before sizes always wrote the zoom here, and step 3 was
    /// the normal zoom then: that one means "no zoom of its own".
    #[serde(default, rename = "zoom", skip_serializing)]
    old_zoom: Option<usize>,
    sort: SortKey,
    reverse: bool,
}

impl Kept {
    fn own_zoom(&self) -> Option<usize> {
        self.zoom_step.or(self.old_zoom.filter(|z| *z != NORMAL_ZOOM)).filter(|z| *z < ZOOMS.len())
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub folders: HashMap<String, Kept>,
    #[serde(default = "yes")]
    pub side_pane: bool,
    #[serde(default = "yes")]
    pub status_bar: bool,
    #[serde(default)]
    pub show_hidden: bool,
    /// Search's Sort and filter row (off until turned on, Chris 2026-12-11).
    #[serde(default)]
    pub search_filters: bool,
}

fn yes() -> bool {
    true
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { folders: HashMap::new(), side_pane: true, status_bar: true, show_hidden: false, search_filters: false }
    }
}

fn file() -> Option<PathBuf> {
    if let Some(f) = std::env::var_os("FELLOWSHIP_FILES_STATE") {
        return Some(f.into());
    }
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|d| !d.as_os_str().is_empty())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("fellowship/files.json"))
}

impl Prefs {
    pub fn load() -> Self {
        file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(f) = file() else { return };
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(body) = serde_json::to_string_pretty(self) {
            if let Err(e) = fellowship_util::atomic_write(&f, &body) {
                tracing::warn!("couldn't remember view settings in {}: {e}", f.display());
            }
        }
    }

    pub fn folder(&self, dir: &Path) -> FolderPrefs {
        self.folder_at(dir, normal_zoom())
    }

    fn folder_at(&self, dir: &Path, normal: usize) -> FolderPrefs {
        match self.folders.get(&dir.to_string_lossy().into_owned()) {
            Some(k) => FolderPrefs { view: k.view, zoom: k.own_zoom().unwrap_or(normal), sort: k.sort, reverse: k.reverse },
            None => FolderPrefs::at(normal),
        }
    }

    pub fn set_folder(&mut self, dir: &Path, prefs: FolderPrefs) {
        self.remember(dir, prefs, normal_zoom());
        self.save();
    }

    /// A zoom at the normal one is not kept, so the folder goes on following
    /// it; a folder left at every default is forgotten.
    fn remember(&mut self, dir: &Path, prefs: FolderPrefs, normal: usize) {
        let key = dir.to_string_lossy().into_owned();
        if prefs == FolderPrefs::at(normal) {
            self.folders.remove(&key);
        } else {
            let zoom_step = (prefs.zoom != normal).then_some(prefs.zoom);
            self.folders.insert(key, Kept { view: prefs.view, zoom_step, old_zoom: None, sort: prefs.sort, reverse: prefs.reverse });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs_from(json: &str) -> Prefs {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn each_size_has_its_normal_zoom() {
        let percents: Vec<u32> = Size::ALL.iter().map(|s| ZOOMS[zoom_for(*s)].0).collect();
        assert_eq!(percents, [66, 100, 150]);
    }

    /// A folder with no zoom of its own follows the normal zoom as it changes.
    #[test]
    fn a_folder_without_its_own_zoom_follows_the_normal_one() {
        let mut prefs = Prefs::default();
        let dir = Path::new("/home/sam/Music");
        let mut list = FolderPrefs::at(NORMAL_ZOOM);
        list.view = ViewKind::List;
        prefs.remember(dir, list, NORMAL_ZOOM);
        assert_eq!(prefs.folder_at(dir, 4).zoom, 4);
        assert_eq!(prefs.folder_at(dir, 4).view, ViewKind::List);
        assert_eq!(prefs.folder_at(Path::new("/elsewhere"), 2).zoom, 2);
    }

    #[test]
    fn a_folder_keeps_its_own_zoom() {
        let mut prefs = Prefs::default();
        let dir = Path::new("/home/sam/Pictures");
        // Zoomed to 100 % while the normal zoom is 150 %: that is its own.
        prefs.remember(dir, FolderPrefs { zoom: NORMAL_ZOOM, ..FolderPrefs::at(4) }, 4);
        assert_eq!(prefs.folder_at(dir, 2).zoom, NORMAL_ZOOM);
        // Back to the normal zoom and nothing else: forgotten.
        prefs.remember(dir, FolderPrefs::at(4), 4);
        assert!(prefs.folders.is_empty());
    }

    /// The file before sizes: zoom 3 was the normal zoom, others were chosen.
    #[test]
    fn files_from_before_sizes() {
        let prefs = prefs_from(
            r#"{"folders": {
                "/a": {"view": "List", "zoom": 3, "sort": "Name", "reverse": false},
                "/b": {"view": "Icons", "zoom": 5, "sort": "Name", "reverse": false},
                "/c": {"view": "Icons", "zoom": 99, "sort": "Name", "reverse": false}
            }}"#,
        );
        assert_eq!(prefs.folder_at(Path::new("/a"), 4).zoom, 4);
        assert_eq!(prefs.folder_at(Path::new("/a"), 4).view, ViewKind::List);
        assert_eq!(prefs.folder_at(Path::new("/b"), 4).zoom, 5);
        assert_eq!(prefs.folder_at(Path::new("/c"), 4).zoom, 4, "a step that isn't there is ignored");
    }

    /// What is written: no zoom for a folder that follows the normal one, and
    /// never the old key.
    #[test]
    fn written_back() {
        let mut prefs = prefs_from(r#"{"folders": {"/a": {"view": "List", "zoom": 3, "sort": "Name", "reverse": false}}}"#);
        let a = prefs.folder_at(Path::new("/a"), 3);
        prefs.remember(Path::new("/a"), a, 3);
        prefs.remember(Path::new("/b"), FolderPrefs { zoom: 5, ..FolderPrefs::at(3) }, 3);
        let text = serde_json::to_string(&prefs).unwrap();
        assert!(!text.contains("\"zoom\""), "{text}");
        assert!(text.contains("\"zoom_step\":5"), "{text}");
        let again: Prefs = serde_json::from_str(&text).unwrap();
        assert_eq!(again.folder_at(Path::new("/a"), 2).zoom, 2);
        assert_eq!(again.folder_at(Path::new("/b"), 2).zoom, 5);
    }
}
