//! The Places pane: Home, your own folders (from `user-dirs.dirs`), the file
//! system, the trash, then bookmarks, read from the standard GTK bookmarks
//! file so they match the file dialogs. Drives and network shares come
//! from GIO (`gvfs`) and are added by the side pane itself.
//!
//! Places that aren't folders on disk are named by URI and stand in a
//! `PathBuf` like any folder, so history, the location bar and the title
//! treat them the same: `network:///`, `computer:///`, `smb://nas.local/`,
//! and `volume://…` for a drive that isn't mounted yet.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Place {
    pub label: String,
    pub path: Option<PathBuf>,
    pub icon: &'static str,
    /// Why it can't be opened yet.
    pub waiting: Option<&'static str>,
}

pub const NETWORK: &str = "network:///";
pub const COMPUTER: &str = "computer:///";
pub const VOLUME: &str = "volume://";

/// A place named by URI rather than a folder on disk.
pub fn is_uri(p: &Path) -> bool {
    let s = p.to_string_lossy();
    match s.split_once("://") {
        Some((scheme, _)) => !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.'),
        None => false,
    }
}

/// Where GVfs's FUSE bridge puts mounted shares: `/run/user/1000/gvfs`.
fn gvfs_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("gvfs"))
}

/// For a folder inside a share mounted through GVfs: the share's own folder
/// (`/run/user/1000/gvfs/smb-share:server=nas.local,share=media`).
pub fn gvfs_root(dir: &Path) -> Option<PathBuf> {
    let base = gvfs_dir()?;
    let rest = dir.strip_prefix(&base).ok()?;
    let first = rest.components().next()?;
    Some(base.join(first))
}

/// `smb-share:server=nas.local,share=media` → "media on nas.local";
/// `sftp:host=box,user=chris` → "box".
pub fn gvfs_label(folder: &str) -> String {
    let (_, keys) = folder.split_once(':').unwrap_or(("", folder));
    let get = |k: &str| keys.split(',').find_map(|kv| kv.strip_prefix(k).and_then(|v| v.strip_prefix('='))).map(decode);
    match (get("share"), get("server").or_else(|| get("host"))) {
        (Some(share), Some(server)) => format!("{share} on {server}"),
        (None, Some(server)) => server,
        _ => folder.to_string(),
    }
}

/// A URI place's name: "Network", "Computer", "nas.local", "media".
pub fn uri_label(uri: &str) -> String {
    match uri {
        NETWORK => return "Network".into(),
        COMPUTER => return "Computer".into(),
        _ => {}
    }
    if let Some(key) = uri.strip_prefix(VOLUME) {
        return key.rsplit('/').next().unwrap_or(key).to_string();
    }
    let rest = uri.split_once("://").map(|(_, r)| r).unwrap_or(uri);
    let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [] => uri.to_string(),
        [host] => host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host).to_string(),
        [.., last] => decode(last),
    }
}

/// The folder above, for Up: a share's server, a server's network.
pub fn parent(dir: &Path) -> Option<PathBuf> {
    if is_uri(dir) {
        let s = dir.to_string_lossy();
        if s == NETWORK || s == COMPUTER || s.starts_with(VOLUME) {
            return None;
        }
        let (scheme, rest) = s.split_once("://")?;
        let trimmed = rest.trim_end_matches('/');
        return match trimmed.rsplit_once('/') {
            Some((up, _)) => Some(PathBuf::from(format!("{scheme}://{up}/"))),
            None => Some(PathBuf::from(NETWORK)),
        };
    }
    if gvfs_root(dir).as_deref() == Some(dir) {
        return Some(PathBuf::from(NETWORK));
    }
    dir.parent().map(Path::to_path_buf)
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
    places.push(Place { label: "Network".into(), path: Some(NETWORK.into()), icon: "network-workgroup", waiting: None });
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

    #[test]
    fn places_by_uri() {
        use super::*;
        assert!(is_uri(Path::new("smb://nas.local/")));
        assert!(is_uri(Path::new(NETWORK)));
        assert!(!is_uri(Path::new("/home/chris/a://b")));
        assert_eq!(uri_label("smb://nas.local/"), "nas.local");
        assert_eq!(uri_label("smb://nas.local/My%20Media/"), "My Media");
        assert_eq!(uri_label(NETWORK), "Network");
        assert_eq!(parent(Path::new("smb://nas.local/media/")), Some(PathBuf::from("smb://nas.local/")));
        assert_eq!(parent(Path::new("smb://nas.local/")), Some(PathBuf::from(NETWORK)));
        assert_eq!(parent(Path::new(NETWORK)), None);
        assert_eq!(gvfs_label("smb-share:server=nas.local,share=media"), "media on nas.local");
        assert_eq!(gvfs_label("sftp:host=box,user=chris"), "box");
    }
}
