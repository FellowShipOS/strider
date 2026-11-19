//! The Places pane: Home, your own folders (from `user-dirs.dirs`), the file
//! system, the trash, then bookmarks, read from the standard GTK bookmarks
//! file so they match the file dialogs. Network and drives come with
//! milestone 3 and are listed as waiting.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Place {
    pub label: String,
    pub path: Option<PathBuf>,
    pub icon: &'static str,
    /// Why it can't be opened yet.
    pub waiting: Option<&'static str>,
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| home().join(".config"))
}

pub fn trash_files() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| home().join(".local/share"))
        .join("Trash/files")
}

/// `XDG_DESKTOP_DIR="$HOME/Desktop"` lines, in the file's order.
fn user_dirs() -> Vec<(String, PathBuf)> {
    let Ok(text) = std::fs::read_to_string(config_home().join("user-dirs.dirs")) else { return Vec::new() };
    let home = home();
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            let key = key.strip_prefix("XDG_")?.strip_suffix("_DIR")?.to_string();
            let value = value.trim().trim_matches('"');
            let path = match value.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(value),
            };
            (path != home).then_some((key, path))
        })
        .collect()
}

fn dir_icon(key: &str) -> &'static str {
    match key {
        "DESKTOP" => "user-desktop",
        "DOCUMENTS" => "folder-documents",
        "DOWNLOAD" => "folder-download",
        "MUSIC" => "folder-music",
        "PICTURES" => "folder-pictures",
        "VIDEOS" => "folder-videos",
        "TEMPLATES" => "folder-templates",
        "PUBLICSHARE" => "folder-publicshare",
        _ => "folder",
    }
}

/// The icon for a folder that is one of the special ones, if it is.
pub fn special_icon(path: &Path) -> Option<&'static str> {
    if path == home() {
        return Some("user-home");
    }
    if path == Path::new("/") {
        return Some("folder-root");
    }
    if path == trash_files() {
        return Some("user-trash");
    }
    user_dirs().iter().find(|(_, p)| p == path).map(|(k, _)| dir_icon(k))
}

/// `file:///home/chris/Code Projects` (with %20s) and an optional label.
fn bookmarks() -> Vec<(String, PathBuf)> {
    let Ok(text) = std::fs::read_to_string(config_home().join("gtk-3.0/bookmarks")) else { return Vec::new() };
    text.lines()
        .filter_map(|line| {
            let (uri, label) = match line.split_once(' ') {
                Some((u, l)) => (u, Some(l.to_string())),
                None => (line, None),
            };
            let path = PathBuf::from(decode(uri.strip_prefix("file://")?));
            let label = label.unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            Some((label, path))
        })
        .collect()
}

pub fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn all() -> (Vec<Place>, Vec<Place>) {
    let home = home();
    let mut places = vec![Place {
        label: home.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Home".into()),
        path: Some(home.clone()),
        icon: "user-home",
        waiting: None,
    }];
    for (key, path) in user_dirs() {
        if path.is_dir() {
            let label = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            places.push(Place { label, path: Some(path), icon: dir_icon(&key), waiting: None });
        }
    }
    places.push(Place { label: "File System".into(), path: Some("/".into()), icon: "folder-root", waiting: None });
    places.push(Place { label: "Network".into(), path: None, icon: "folder-network", waiting: Some("Browsing the network comes with milestone 3.") });
    places.push(Place { label: "Trash".into(), path: Some(trash_files()), icon: "user-trash", waiting: None });
    let marks = bookmarks()
        .into_iter()
        .map(|(label, path)| {
            let waiting = (!path.is_dir()).then_some("This bookmark's folder isn't there.");
            Place { label, path: Some(path), icon: "folder", waiting }
        })
        .collect();
    (places, marks)
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_uris() {
        assert_eq!(super::decode("/home/chris/Code%20Projects"), "/home/chris/Code Projects");
        assert_eq!(super::decode("/caf%C3%A9"), "/café");
    }
}
