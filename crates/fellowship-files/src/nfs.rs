//! NFS shares (Chris, 2026-12-10). GVfs's own NFS speaks only version 3 and
//! from an ordinary port, which a FellowshipNAS refuses, so these are mounted
//! by Linux itself: Strider's root helper (`strider-nfs`) does it through
//! pkexec, and the share is then a folder like any other.
//!
//! A share is named `nfs://nas.local/mnt/tank/media`, with `?at=/home/me/films`
//! or `?version=3` when somebody chose those, for the location bar and for bookmarks, which connect
//! it again.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::gvfs::Device;
use crate::{links, places};

const HELPER: &str = "/usr/libexec/strider-nfs-helper";
/// What the helper has mounted: "UID<tab>PATH" lines.
const RECORDS: &str = "/run/strider-nfs/mounts";
pub const SCHEME: &str = "nfs://";
/// A mounted share's key as a `Device`.
pub const KEY: &str = "nfs:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Version {
    #[default]
    Auto,
    Four,
    Three,
}

impl Version {
    pub const ALL: [Version; 3] = [Version::Auto, Version::Four, Version::Three];

    fn word(self) -> &'static str {
        match self {
            Version::Auto => "auto",
            Version::Four => "4",
            Version::Three => "3",
        }
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Version::Auto => "Automatic",
            Version::Four => "Version 4",
            Version::Three => "Version 3",
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Share {
    pub server: String,
    /// The path the server gives it.
    pub path: String,
    /// Where somebody chose to have it, or where it is.
    pub at: Option<PathBuf>,
    pub version: Version,
}

fn escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Share {
    pub fn uri(&self) -> String {
        let host = if self.server.contains(':') && !self.server.starts_with('[') { format!("[{}]", self.server) } else { self.server.clone() };
        let mut asked = Vec::new();
        if let Some(at) = &self.at {
            asked.push(format!("at={}", escape(&at.to_string_lossy())));
        }
        if self.version != Version::Auto {
            asked.push(format!("version={}", self.version.word()));
        }
        let asked = if asked.is_empty() { String::new() } else { format!("?{}", asked.join("&")) };
        format!("{SCHEME}{host}{}{asked}", escape(&self.path))
    }

    pub fn parse(uri: &str) -> Option<Share> {
        let rest = uri.strip_prefix(SCHEME)?;
        let (place, asked) = rest.split_once('?').unwrap_or((rest, ""));
        let (server, path) = place.split_once('/').unwrap_or((place, ""));
        if server.is_empty() {
            return None;
        }
        let path = places::decode(path);
        let path = format!("/{}", path.trim_matches('/'));
        let get = |k: &str| asked.split('&').find_map(|kv| kv.strip_prefix(k)?.strip_prefix('=')).map(places::decode);
        Some(Share {
            at: get("at").map(PathBuf::from),
            version: Version::ALL.into_iter().find(|v| get("version").as_deref() == Some(v.word())).unwrap_or_default(),
            server: server.to_string(),
            path,
        })
    }

    /// Mount it, unless it's there already; then say where it is. `Err("")`
    /// means it was called off at the password prompt.
    pub fn connect(&self) -> Result<PathBuf, String> {
        let same = |m: &Share| m.server == self.server && m.path == self.path && (self.at.is_none() || m.at == self.at);
        if let Some(at) = mounted().into_iter().find(same).and_then(|m| m.at) {
            return Ok(at);
        }
        let name = self.path.split('/').rfind(|p| !p.is_empty()).unwrap_or(&self.server);
        let at = self.at.clone().unwrap_or_else(|| links::usual_place(name, &self.server));
        let made = links::make_folder(&at);
        tracing::info!(server = %self.server, share = %self.path, at = %at.display(), version = self.version.word(), "connecting an NFS share");
        let done = helper(&["mount", &self.server, &self.path, &at.to_string_lossy(), self.version.word()]);
        match done {
            Ok(()) => links::note_mount(&at, made),
            Err(_) if made => links::drop_folder(&at),
            Err(_) => {}
        }
        done.map(|()| at)
    }
}

pub fn disconnect(at: &Path) -> Result<(), String> {
    tracing::info!(at = %at.display(), "disconnecting an NFS share");
    helper(&["unmount", &at.to_string_lossy()])?;
    links::forget(|l| l.target.is_none() && l.at == at);
    Ok(())
}

fn helper(args: &[&str]) -> Result<(), String> {
    let out = Command::new("pkexec").arg(HELPER).args(args).output().map_err(|e| format!("NFS needs pkexec, which couldn\u{2019}t start: {e}."))?;
    outcome(out.status.code(), &String::from_utf8_lossy(&out.stderr))
}

fn outcome(code: Option<i32>, said: &str) -> Result<(), String> {
    match code {
        Some(0) => Ok(()),
        // Dismissed at the password prompt.
        Some(126) => Err(String::new()),
        Some(127) if said.contains("No such file") => Err("NFS needs Strider\u{2019}s helper, which isn\u{2019}t installed.".into()),
        Some(127) => Err("An administrator\u{2019}s password is needed to connect to NFS from here.".into()),
        _ => Err(match said.trim() {
            "" => "The NFS share couldn\u{2019}t be connected or disconnected.".into(),
            said => said.to_string(),
        }),
    }
}

/// The shares this person connected that are still mounted. Read from lists,
/// never from the shares: a server that's gone can't hold this up.
pub fn mounted() -> Vec<Share> {
    let Ok(list) = std::fs::read_to_string(RECORDS) else { return Vec::new() };
    // SAFETY: only asks who this is.
    let uid = unsafe { libc::getuid() };
    let own: Vec<PathBuf> = list.lines().filter_map(|l| l.split_once('\t')).filter(|(u, _)| u.parse() == Ok(uid)).map(|(_, p)| PathBuf::from(p)).collect();
    if own.is_empty() {
        return Vec::new();
    }
    let info = String::from_utf8_lossy(&std::fs::read("/proc/self/mountinfo").unwrap_or_default()).into_owned();
    info.lines().filter_map(mount_line).filter(|s| s.at.as_ref().is_some_and(|at| own.contains(at))).collect()
}

fn mount_line(line: &str) -> Option<Share> {
    let (before, after) = line.split_once(" - ")?;
    let at = octal(before.split(' ').nth(4)?);
    let mut after = after.split(' ');
    if !matches!(after.next()?, "nfs" | "nfs4") {
        return None;
    }
    let source = octal(after.next()?);
    let (server, path) = source.split_once(":/").map(|(s, p)| (s.to_string(), format!("/{p}")))?;
    let version = match after.next().unwrap_or("").split(',').find_map(|o| o.strip_prefix("vers=")) {
        Some(v) if v.starts_with('3') => Version::Three,
        Some(_) => Version::Four,
        None => Version::Auto,
    };
    Some(Share { server, path, at: Some(PathBuf::from(at)), version })
}

/// mountinfo writes a space as `\040`.
pub fn octal(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match (b[i] == b'\\').then(|| s.get(i + 1..i + 4)).flatten().and_then(|o| u8::from_str_radix(o, 8).ok()) {
            Some(c) => {
                out.push(c);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Inside a share connected here.
pub fn holds(dir: &Path) -> bool {
    mounted().iter().any(|s| s.at.as_ref().is_some_and(|at| dir.starts_with(at)))
}

/// The bookmark URI of a folder that is a connected share.
pub fn uri_of(dir: &Path) -> Option<String> {
    mounted().into_iter().find(|s| s.at.as_deref() == Some(dir)).map(|s| Share { version: Version::Auto, ..s }.uri())
}

pub fn devices() -> Vec<Device> {
    mounted()
        .into_iter()
        .filter_map(|s| s.at.clone().map(|at| (s, at)))
        .map(|(s, at)| Device {
            key: format!("{KEY}{}", at.display()),
            name: format!("{} on {}", s.path.split('/').rfind(|p| !p.is_empty()).unwrap_or(&s.path), s.server),
            icon: vec!["folder-remote".into()],
            uri: Some(s.uri()),
            root: Some(at),
            mounted: true,
            can_mount: false,
            can_eject: false,
            can_unmount: true,
            network: true,
            unix_device: None,
            drive: None,
        })
        .collect()
}

/// Browse\u{2026}: the desktop's own folder chooser. `None` when cancelled.
pub async fn choose_folder() -> Result<Option<PathBuf>, String> {
    ask_portal().await.map_err(|e| format!("The folder chooser couldn\u{2019}t open: {e}"))
}

async fn ask_portal() -> zbus::Result<Option<PathBuf>> {
    use iced::futures::StreamExt;
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
    let conn = zbus::Connection::session().await?;
    let me = conn.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    let token = format!("strider_{}", std::process::id());
    let path = format!("/org/freedesktop/portal/desktop/request/{me}/{token}");
    // Listening before asking, so the answer can't come first.
    let request = zbus::Proxy::new(&conn, "org.freedesktop.portal.Desktop", path, "org.freedesktop.portal.Request").await?;
    let mut answers = request.receive_signal("Response").await?;
    let portal = zbus::Proxy::new(&conn, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.FileChooser").await?;
    let options = HashMap::from([("handle_token", Value::from(token.as_str())), ("directory", Value::from(true)), ("modal", Value::from(true))]);
    let _: OwnedObjectPath = portal.call("OpenFile", &("", "Choose an empty folder", options)).await?;
    let Some(answer) = answers.next().await else { return Ok(None) };
    let (code, mut found): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize()?;
    if code != 0 {
        return Ok(None);
    }
    let uris: Vec<String> = found.remove("uris").and_then(|v| v.try_into().ok()).unwrap_or_default();
    Ok(uris.first().and_then(|u| u.strip_prefix("file://")).map(|p| PathBuf::from(places::decode(p))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share() -> Share {
        Share { server: "nas.local".into(), path: "/mnt/tank/My Media".into(), at: Some("/home/chris/a&b".into()), version: Version::Three }
    }

    #[test]
    fn a_share_survives_its_uri() {
        let uri = share().uri();
        assert_eq!(uri, "nfs://nas.local/mnt/tank/My%20Media?at=/home/chris/a%26b&version=3");
        assert_eq!(Share::parse(&uri), Some(share()));
        assert!(places::is_uri(Path::new(&uri)));
        assert_eq!(places::uri_label(&uri), "My Media");
    }

    #[test]
    fn typed_addresses() {
        let s = Share::parse("nfs://nas.local/mnt/media/").unwrap();
        assert_eq!((s.path.as_str(), s.version), ("/mnt/media", Version::Auto));
        assert_eq!((s.at.as_ref(), s.uri().as_str()), (None, "nfs://nas.local/mnt/media"));
        assert_eq!(Share::parse("nfs://nas.local").unwrap().path, "/");
        assert!(Share::parse("nfs:///x").is_none());
        assert!(Share::parse("smb://nas/x").is_none());
    }

    #[test]
    fn mountinfo_lines() {
        let s = mount_line("36 35 0:50 / /media/chris/My\\040Films rw,nosuid shared:1 - nfs4 nas:/mnt/x rw,vers=4.2,hard").unwrap();
        assert_eq!(s, Share { server: "nas".into(), path: "/mnt/x".into(), at: Some("/media/chris/My Films".into()), version: Version::Four });
        let s = mount_line("36 35 0:50 / /m rw - nfs [fd00::2]:/x rw,vers=3").unwrap();
        assert_eq!((s.server.as_str(), s.version), ("[fd00::2]", Version::Three));
        assert!(mount_line("36 35 8:1 / /home rw - ext4 /dev/sda1 rw").is_none());
    }

    #[test]
    fn outcomes_in_words() {
        assert_eq!(outcome(Some(0), ""), Ok(()));
        assert_eq!(outcome(Some(126), "Request dismissed"), Err(String::new()));
        assert_eq!(outcome(Some(1), "It isn't sharing.\n"), Err("It isn't sharing.".into()));
        assert!(outcome(Some(1), "").is_err_and(|e| !e.is_empty()));
        assert!(outcome(None, "").is_err_and(|e| !e.is_empty()));
    }
}
