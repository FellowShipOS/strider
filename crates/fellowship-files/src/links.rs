//! Where a network share shows on this computer (Chris, 2026-12-10: the same
//! for every kind of share). Each has a folder, `~/Network/NAME` unless
//! somebody chose another. An NFS share is mounted there. GVfs keeps the
//! others in its own hidden folder, so there it's a link, made when the share
//! opens and taken away when it's disconnected.
//!
//! The list is `$XDG_STATE_HOME/fellowship/network.json`. GVfs's shares end
//! at logout, so `fellowship-files --tidy-network` runs at login and logout
//! (`strider-network.service`) to clear what's left.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use crate::places;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Link {
    pub at: PathBuf,
    /// Where GVfs has it; none for an NFS share, which is there itself.
    pub target: Option<PathBuf>,
    /// An empty folder stood there before: leave one behind.
    pub keep_folder: bool,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct State {
    links: Vec<Link>,
    /// Where somebody chose to have a share, by its address.
    chosen: BTreeMap<String, PathBuf>,
}

/// The links, as last read: asked about for every folder shown.
static LINKS: RwLock<Vec<Link>> = RwLock::new(Vec::new());

fn file() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| places::home().join(".local/state")).join("fellowship/network.json")
}

fn read() -> State {
    std::fs::read(file()).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

fn change(f: impl FnOnce(&mut State)) {
    let mut state = read();
    f(&mut state);
    let path = file();
    let new = path.with_extension(format!("{}.new", std::process::id()));
    let wrote = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&new, serde_json::to_vec_pretty(&state).unwrap_or_default())).and_then(|()| std::fs::rename(&new, &path));
    if let Err(e) = wrote {
        tracing::warn!("couldn't note the network folders: {e}");
    }
    if let Ok(mut l) = LINKS.write() {
        *l = state.links;
    }
}

/// Read the list again: another window may have changed it.
pub fn reload() {
    let links = read().links;
    if let Ok(mut l) = LINKS.write() {
        *l = links;
    }
}

pub fn all() -> Vec<Link> {
    LINKS.read().map(|l| l.clone()).unwrap_or_default()
}

/// The folder GVfs has, for one reached through a link.
pub fn real(dir: &Path) -> Option<PathBuf> {
    LINKS.read().ok()?.iter().find_map(|l| Some(l.target.as_ref()?.join(dir.strip_prefix(&l.at).ok()?)))
}

pub fn network_dir() -> PathBuf {
    places::home().join("Network")
}

fn safe(name: &str) -> String {
    let name = name.trim().replace('/', "-");
    if matches!(name.as_str(), "" | "." | "..") { "Share".into() } else { name }
}

/// `~/Network/data`, or `~/Network/data on nas.local` when that's taken.
pub fn usual_place(name: &str, server: &str) -> PathBuf {
    let dir = network_dir();
    let (name, server) = (safe(name), safe(server));
    // Never looked at itself: a share whose server has gone wouldn't answer.
    let held: Vec<PathBuf> = all().into_iter().map(|l| l.at).chain(crate::nfs::mounted().into_iter().filter_map(|s| s.at)).collect();
    let free = |at: &PathBuf| !held.contains(at) && vacant(at);
    let mut names = vec![name.clone(), format!("{name} on {server}")];
    names.extend((2..100).map(|n| format!("{name} on {server} {n}")));
    names.iter().map(|n| dir.join(n)).find(free).unwrap_or_else(|| dir.join(name))
}

/// Nothing there, or an empty folder.
fn vacant(at: &Path) -> bool {
    match std::fs::symlink_metadata(at) {
        Ok(m) => m.is_dir() && std::fs::read_dir(at).is_ok_and(|mut d| d.next().is_none()),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Make the folder a share goes in, if it's only that that's missing. Says
/// whether it did.
pub fn make_folder(at: &Path) -> bool {
    make_parent(at);
    std::fs::create_dir(at).is_ok()
}

fn make_parent(at: &Path) {
    if at.parent() == Some(&network_dir()) {
        let _ = std::fs::create_dir(network_dir());
    }
}

pub fn drop_folder(at: &Path) {
    let _ = std::fs::remove_dir(at);
    // Only if it's empty.
    let _ = std::fs::remove_dir(network_dir());
}

/// Show GVfs's folder `target` at `at` too.
pub fn add(at: &Path, target: &Path) -> Result<(), String> {
    make_parent(at);
    let before = all();
    let keep_folder = match before.iter().find(|l| l.at == at) {
        Some(l) => l.keep_folder && l.target.is_some(),
        None => false,
    };
    let was_folder = put(at, target)?;
    let link = Link { at: at.into(), target: Some(target.into()), keep_folder: keep_folder || was_folder };
    change(|s| {
        s.links.retain(|l| l.at != at);
        s.links.push(link);
    });
    tracing::info!(at = %at.display(), target = %target.display(), "share linked");
    Ok(())
}

/// Make the link; says whether an empty folder made way for it.
fn put(at: &Path, target: &Path) -> Result<bool, String> {
    let shown = at.display();
    let mut was_folder = false;
    match std::fs::symlink_metadata(at) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Couldn\u{2019}t use {shown}: {e}.")),
        Ok(m) if m.is_symlink() => {
            let leads = std::fs::read_link(at).unwrap_or_default();
            if leads == target {
                return Ok(false);
            }
            // One of ours, left from another share or another day.
            if !all().iter().any(|l| l.at == at && l.target.as_ref() == Some(&leads) && !leads.exists()) {
                return Err(format!("{shown} is a link to somewhere else. Choose another folder."));
            }
            std::fs::remove_file(at).map_err(|e| format!("Couldn\u{2019}t use {shown}: {e}."))?;
        }
        Ok(m) if m.is_dir() => {
            // Refuses unless it's empty, and unless it's one's own to change.
            std::fs::remove_dir(at).map_err(|e| match e.kind() {
                std::io::ErrorKind::DirectoryNotEmpty => format!("{shown} has files in it, which would be hidden. Choose an empty folder."),
                std::io::ErrorKind::ResourceBusy => format!("Something is already mounted at {shown}."),
                std::io::ErrorKind::PermissionDenied => format!("{shown} isn\u{2019}t yours. Choose an empty folder of your own."),
                _ => format!("Couldn\u{2019}t use {shown}: {e}."),
            })?;
            was_folder = true;
        }
        Ok(_) => return Err(format!("{shown} isn\u{2019}t a folder.")),
    }
    std::os::unix::fs::symlink(target, at).map_err(|e| {
        if was_folder {
            let _ = std::fs::create_dir(at);
        }
        match e.kind() {
            std::io::ErrorKind::NotFound => format!("The folder {shown} would be in doesn\u{2019}t exist."),
            std::io::ErrorKind::PermissionDenied => format!("{shown} isn\u{2019}t yours. Choose an empty folder of your own."),
            _ => format!("Couldn\u{2019}t use {shown}: {e}."),
        }
    })?;
    Ok(was_folder)
}

/// An NFS share is mounted at `at`; `made` if its folder was made for it.
pub fn note_mount(at: &Path, made: bool) {
    let link = Link { at: at.into(), target: None, keep_folder: !made };
    change(|s| {
        s.links.retain(|l| l.at != at);
        s.links.push(link);
    });
}

/// Take away the folders this says to.
pub fn forget(gone: impl Fn(&Link) -> bool) {
    let going: Vec<Link> = read().links.into_iter().filter(|l| gone(l)).collect();
    if going.is_empty() {
        return;
    }
    for l in &going {
        clear(l);
    }
    change(|s| s.links.retain(|l| !going.contains(l)));
}

fn clear(l: &Link) {
    match &l.target {
        // Only the link made here, never something put in its place.
        Some(target) if std::fs::read_link(&l.at).is_ok_and(|t| t == *target) => {
            let _ = std::fs::remove_file(&l.at);
            if l.keep_folder {
                let _ = std::fs::create_dir(&l.at);
            }
            let _ = std::fs::remove_dir(network_dir());
        }
        None if !l.keep_folder => drop_folder(&l.at),
        _ => {}
    }
}

/// Clear what belongs to shares that are no longer connected; at logout
/// (`all`), GVfs's that are about to go too.
pub fn tidy(everything: bool) {
    let gvfs = places::gvfs_dir();
    // The list of shares, not the shares: one that's gone can't hold this up.
    let names: Option<Vec<std::ffi::OsString>> = match gvfs.as_ref().map(std::fs::read_dir) {
        Some(Ok(list)) => Some(list.flatten().map(|e| e.file_name()).collect()),
        Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => None,
        _ => Some(Vec::new()),
    };
    let mounted: Vec<PathBuf> = crate::nfs::mounted().into_iter().filter_map(|s| s.at).collect();
    forget(|l| match &l.target {
        None => !mounted.contains(&l.at),
        Some(_) if everything => true,
        Some(t) => match (&names, gvfs.as_ref().and_then(|g| t.strip_prefix(g).ok()).and_then(|r| r.components().next())) {
            (Some(names), Some(first)) => !names.iter().any(|n| n == first.as_os_str()),
            (Some(_), None) => true,
            (None, _) => false,
        },
    });
}

pub fn chosen(uri: &str) -> Option<PathBuf> {
    read().chosen.get(uri.trim_end_matches('/')).cloned()
}

/// So that a bookmark brings it back to the same folder.
pub fn remember(uri: &str, at: Option<&Path>) {
    let uri = uri.trim_end_matches('/').to_string();
    if at.is_none() && chosen(&uri).is_none() {
        return;
    }
    change(|s| {
        match at {
            Some(at) => s.chosen.insert(uri, at.into()),
            None => s.chosen.remove(&uri),
        };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_comes_and_goes() {
        let dir = std::env::temp_dir().join(format!("strider-links-{}", std::process::id()));
        let target = dir.join("gvfs/share");
        std::fs::create_dir_all(&target).unwrap();
        let at = dir.join("data");

        assert_eq!(put(&at, &target), Ok(false));
        assert_eq!(put(&at, &target), Ok(false), "already there");
        assert!(put(&at, &dir).is_err(), "somebody else's link");
        clear(&Link { at: at.clone(), target: Some(dir.clone()), keep_folder: false });
        assert!(at.is_symlink(), "not the link it knew");
        clear(&Link { at: at.clone(), target: Some(target.clone()), keep_folder: false });
        assert!(!at.is_symlink());
        assert!(target.is_dir(), "the share itself is left alone");

        std::fs::create_dir(&at).unwrap();
        assert_eq!(put(&at, &target), Ok(true));
        clear(&Link { at: at.clone(), target: Some(target.clone()), keep_folder: true });
        assert!(at.is_dir() && !at.is_symlink(), "the folder that was there is back");
        std::fs::write(at.join("file"), "").unwrap();
        assert!(put(&at, &target).is_err_and(|e| e.contains("has files in it")));
        assert!(at.join("file").exists());
        assert!(put(&dir.join("no/such"), &target).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_are_names() {
        assert_eq!(safe("a/b"), "a-b");
        assert_eq!(safe(".."), "Share");
    }
}
