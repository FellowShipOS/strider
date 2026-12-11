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
pub fn gvfs_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("gvfs"))
}

/// For a folder inside a share mounted through GVfs: the share's own folder
/// (`/run/user/1000/gvfs/smb-share:server=nas.local,share=media`).
pub fn gvfs_root(dir: &Path) -> Option<PathBuf> {
    let base = gvfs_dir()?;
    // Reached through its folder in ~/Network, it's still GVfs's.
    let real = crate::links::real(dir);
    let dir = real.as_deref().unwrap_or(dir);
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

/// For a folder inside a share GVfs mounted, the share's own URI:
/// `/run/user/1000/gvfs/smb-share:server=nas.local,share=media,user=chris/Films`
/// → `smb://chris@nas.local/media/Films/`. Bookmarks keep this, so they
/// connect the share again instead of naming a folder that's gone once the
/// share is disconnected.
pub fn gvfs_uri(dir: &Path) -> Option<String> {
    let real = crate::links::real(dir);
    gvfs_uri_in(&gvfs_dir()?, real.as_deref().unwrap_or(dir))
}

fn gvfs_uri_in(base: &Path, dir: &Path) -> Option<String> {
    let first = dir.strip_prefix(base).ok()?.components().next()?;
    let root = base.join(first);
    let folder = root.file_name()?.to_string_lossy().into_owned();
    let (kind, keys) = folder.split_once(':')?;
    let get = |k: &str| keys.split(',').find_map(|kv| kv.strip_prefix(k).and_then(|v| v.strip_prefix('='))).map(decode);
    let who = |user: Option<String>, domain: Option<String>| match (domain, user) {
        (Some(d), Some(u)) => format!("{};{}@", esc(&d), esc(&u)),
        (None, Some(u)) => format!("{}@", esc(&u)),
        _ => String::new(),
    };
    let port = get("port").map(|p| format!(":{p}")).unwrap_or_default();
    let mut uri = match kind {
        "smb-share" => format!("smb://{}{}{port}/{}/", who(get("user"), get("domain")), get("server")?, esc(&get("share")?)),
        "smb-server" => format!("smb://{}/", get("server")?),
        "sftp" | "ftp" | "afp-volume" => format!("{kind}://{}{}{port}/", who(get("user"), None), get("host")?),
        "dav" => {
            let scheme = if get("ssl").as_deref() == Some("true") { "davs" } else { "dav" };
            let prefix = get("prefix").unwrap_or_default();
            let prefix = prefix.trim_matches('/');
            let mut u = format!("{scheme}://{}{}{port}/", who(get("user"), None), get("host")?);
            if !prefix.is_empty() {
                u.push_str(prefix);
                u.push('/');
            }
            u
        }
        _ => return None,
    };
    if let Ok(rest) = dir.strip_prefix(&root) {
        for part in rest.components() {
            uri.push_str(&esc(&part.as_os_str().to_string_lossy()));
            uri.push('/');
        }
    }
    Some(uri)
}

fn esc(part: &str) -> String {
    let mut out = String::new();
    for b in part.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,=:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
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
    // An NFS share's address goes on to say where it's mounted.
    let rest = if uri.starts_with(crate::nfs::SCHEME) { rest.split('?').next().unwrap_or(rest) } else { rest };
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

pub fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| home().join(".config"))
}

pub fn trash_files() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| home().join(".local/share"))
        .join("Trash/files")
}

/// A template file or folder discovered in the configured XDG Templates dir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub name: String,
    pub path: PathBuf,
}

/// Parse `user-dirs.dirs` lines of the form `XDG_<KEY>_DIR="..."`.
fn parse_user_dirs(text: &str, home: &Path) -> Vec<(String, PathBuf)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            let key = key.trim().strip_prefix("XDG_")?.strip_suffix("_DIR")?.to_string();
            let value = value.trim().trim_matches('"');
            let path = if let Some(rest) = value.strip_prefix("$HOME").or_else(|| value.strip_prefix("${HOME}")) {
                let rest = rest.trim_start_matches('/');
                if rest.is_empty() { home.to_path_buf() } else { home.join(rest) }
            } else {
                PathBuf::from(value)
            };
            Some((key, path))
        })
        .collect()
}

/// `XDG_DESKTOP_DIR="$HOME/Desktop"` lines, in the file's order.
fn user_dirs() -> Vec<(String, PathBuf)> {
    let Ok(text) = std::fs::read_to_string(config_home().join("user-dirs.dirs")) else { return Vec::new() };
    let home = home();
    parse_user_dirs(&text, &home).into_iter().filter(|(_, p)| *p != home).collect()
}

/// The configured XDG Templates directory, or `~/Templates` when unconfigured.
/// If `XDG_TEMPLATES_DIR` is explicitly set to `$HOME`, Templates are disabled
/// per the xdg-user-dirs specification.
pub fn templates_dir() -> Option<PathBuf> {
    templates_dir_in(&config_home(), &home())
}

fn templates_dir_in(config: &Path, home: &Path) -> Option<PathBuf> {
    if let Ok(text) = std::fs::read_to_string(config.join("user-dirs.dirs")) {
        if let Some((_, path)) = parse_user_dirs(&text, home).into_iter().rev().find(|(k, _)| k == "TEMPLATES") {
            return (path != home && path.is_dir()).then_some(path);
        }
    }
    let fallback = home.join("Templates");
    fallback.is_dir().then_some(fallback)
}

/// Templates in the configured XDG Templates directory, sorted by name.
pub fn templates() -> Vec<Template> {
    match templates_dir() {
        Some(dir) => templates_in(&dir),
        None => Vec::new(),
    }
}

fn templates_in(dir: &Path) -> Vec<Template> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.ends_with('~') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() && !meta.is_dir() {
            continue;
        }
        out.push(Template { name, path });
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.name.cmp(&b.name)));
    out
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
    let marks = crate::bookmarks::load()
        .into_iter()
        .map(|b| {
            let path = b.place();
            let remote = b.is_remote();
            let waiting = (!remote && !path.is_dir()).then_some("This bookmark\u{2019}s folder isn\u{2019}t there.");
            Place { label: b.name(), path: Some(path), icon: if remote { "folder-remote" } else { "folder" }, waiting }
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

    #[test]
    fn share_uris_from_fuse_folders() {
        use super::*;
        let g = |p: &str| gvfs_uri_in(Path::new("/run/user/1000/gvfs"), Path::new(p));
        assert_eq!(g("/run/user/1000/gvfs/smb-share:server=nas.local,share=media"), Some("smb://nas.local/media/".into()));
        assert_eq!(g("/run/user/1000/gvfs/smb-share:domain=HOME,server=nas.local,share=my%20media,user=chris/Films/2024"),
            Some("smb://HOME;chris@nas.local/my%20media/Films/2024/".into()));
        assert_eq!(g("/run/user/1000/gvfs/sftp:host=box,port=2222,user=chris/home"), Some("sftp://chris@box:2222/home/".into()));
        assert_eq!(g("/run/user/1000/gvfs/dav:host=cloud,ssl=true,prefix=%2Fremote.php"), Some("davs://cloud/remote.php/".into()));
        assert_eq!(g("/home/chris"), None);
    }

    #[test]
    fn xdg_templates_dir_and_listing() {
        use super::*;
        let root = std::env::temp_dir().join(format!("strider-places-tpl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let cfg = home.join(".config");
        let default_tpl = home.join("Templates");
        let custom_tpl = home.join("CustomTemplates");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&default_tpl).unwrap();
        std::fs::create_dir_all(&custom_tpl).unwrap();

        // Fallback to ~/Templates when user-dirs.dirs doesn't configure it.
        assert_eq!(templates_dir_in(&cfg, &home), Some(default_tpl.clone()));

        // Configured XDG_TEMPLATES_DIR overrides fallback.
        std::fs::write(cfg.join("user-dirs.dirs"), "# comment\nXDG_TEMPLATES_DIR=\"$HOME/CustomTemplates\"\n").unwrap();
        assert_eq!(templates_dir_in(&cfg, &home), Some(custom_tpl.clone()));

        // Explicitly disabled ($HOME) returns None even if ~/Templates exists.
        std::fs::write(cfg.join("user-dirs.dirs"), "XDG_TEMPLATES_DIR=\"$HOME/\"\n").unwrap();
        assert_eq!(templates_dir_in(&cfg, &home), None);

        // Listing skips hidden files, backups, and broken symlinks, and sorts by name.
        std::fs::write(custom_tpl.join("README.md"), "# Title\n").unwrap();
        std::fs::write(custom_tpl.join("letter.odt"), "odt").unwrap();
        std::fs::write(custom_tpl.join(".hidden"), "x").unwrap();
        std::fs::write(custom_tpl.join("draft.txt~"), "x").unwrap();
        let _ = std::os::unix::fs::symlink(custom_tpl.join("missing"), custom_tpl.join("broken"));
        let names: Vec<String> = templates_in(&custom_tpl).into_iter().map(|t| t.name).collect();
        assert_eq!(names, vec!["letter.odt", "README.md"]);

        let _ = std::fs::remove_dir_all(&root);
    }
}
