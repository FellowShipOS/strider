//! What Files remembers: each folder's view, zoom and sort (as old Nautilus
//! did), and the window-wide choices (side pane, status bar, hidden files).
//! Kept in `$XDG_STATE_HOME/fellowship/files.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::folder::SortKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum ViewKind {
    #[default]
    Icons,
    List,
}

/// Zoom steps: (percent, icon size in the icon view, icon size in the list).
pub const ZOOMS: [(u32, f32, f32); 7] =
    [(33, 16.0, 16.0), (50, 24.0, 16.0), (66, 32.0, 20.0), (100, 48.0, 24.0), (150, 72.0, 32.0), (200, 96.0, 40.0), (400, 192.0, 48.0)];
pub const NORMAL_ZOOM: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FolderPrefs {
    pub view: ViewKind,
    pub zoom: usize,
    pub sort: SortKey,
    pub reverse: bool,
}

impl Default for FolderPrefs {
    fn default() -> Self {
        FolderPrefs { view: ViewKind::Icons, zoom: NORMAL_ZOOM, sort: SortKey::Name, reverse: false }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub folders: HashMap<String, FolderPrefs>,
    #[serde(default = "yes")]
    pub side_pane: bool,
    #[serde(default = "yes")]
    pub status_bar: bool,
    #[serde(default)]
    pub show_hidden: bool,
}

fn yes() -> bool {
    true
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { folders: HashMap::new(), side_pane: true, status_bar: true, show_hidden: false }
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
            if let Err(e) = fellowship_apps::atomic_write(&f, &body) {
                tracing::warn!("couldn't remember view settings in {}: {e}", f.display());
            }
        }
    }

    pub fn folder(&self, dir: &Path) -> FolderPrefs {
        self.folders.get(&dir.to_string_lossy().into_owned()).copied().unwrap_or_default()
    }

    pub fn set_folder(&mut self, dir: &Path, prefs: FolderPrefs) {
        let key = dir.to_string_lossy().into_owned();
        if prefs == FolderPrefs::default() {
            self.folders.remove(&key);
        } else {
            self.folders.insert(key, prefs);
        }
        self.save();
    }
}
