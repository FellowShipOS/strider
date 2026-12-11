//! What the helper will and won't take, and mount's errors in plain words.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    Auto,
    Four,
    Three,
}

impl Version {
    pub fn parse(s: &str) -> Result<Version, String> {
        match s {
            "auto" => Ok(Version::Auto),
            "4" => Ok(Version::Four),
            "3" => Ok(Version::Three),
            _ => Err("The NFS version is Automatic, 4 or 3.".into()),
        }
    }

    /// Left to itself, mount.nfs tries version 4 and falls back to 3.
    pub fn options(self) -> &'static str {
        match self {
            Version::Auto => "nosuid,nodev,retry=0",
            Version::Four => "nosuid,nodev,retry=0,vers=4",
            Version::Three => "nosuid,nodev,retry=0,vers=3",
        }
    }

    fn tried(self) -> &'static str {
        match self {
            Version::Auto => "NFS versions 4 and 3",
            Version::Four => "NFS version 4",
            Version::Three => "NFS version 3",
        }
    }
}

/// A host name or address, as mount.nfs takes it (IPv6 in brackets).
pub fn server(s: &str) -> Result<String, String> {
    let bare = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')).unwrap_or(s);
    let address = bare.contains(':');
    let fine = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' || (address && (c == ':' || c == '%'));
    if bare.is_empty() || bare.len() > 255 || bare.starts_with(['-', '.']) || !bare.chars().all(fine) {
        return Err("That isn\u{2019}t a server\u{2019}s name or address.".into());
    }
    Ok(if address { format!("[{bare}]") } else { bare.to_string() })
}

pub fn share(s: &str) -> Result<(), String> {
    if !s.starts_with('/') || s.len() > 1024 || s.chars().any(char::is_control) || s.split('/').any(|p| p == "..") {
        return Err("The share is the path the server gives it, such as /mnt/tank/media.".into());
    }
    Ok(())
}

/// A full path, written the one way it can be.
pub fn place(s: &str) -> Result<PathBuf, String> {
    let s = if s.len() > 1 { s.trim_end_matches('/') } else { s };
    let plain = s.len() > 1 && s.len() < 1024 && s.starts_with('/') && !s.chars().any(char::is_control) && s[1..].split('/').all(|p| !p.is_empty() && p != "." && p != "..");
    if plain { Ok(PathBuf::from(s)) } else { Err("Mount at is a full path, such as /media/you/films.".into()) }
}

/// The NAME in `/media/USER/NAME`.
pub fn in_media<'a>(at: &'a Path, user: &str) -> Option<&'a str> {
    let rest = at.strip_prefix("/media").ok()?;
    let mut parts = rest.components();
    let (whose, leaf) = (parts.next()?, parts.next()?);
    if parts.next().is_some() || whose.as_os_str() != user || user.contains('/') {
        return None;
    }
    leaf.as_os_str().to_str()
}

/// Folders of the caller's own, but never the system's.
pub fn own_place(at: &Path) -> Result<(), String> {
    if ["/proc", "/sys", "/dev", "/run"].iter().any(|p| at.starts_with(p)) {
        return Err(format!("Nothing can be mounted at {}.", at.display()));
    }
    Ok(())
}

pub fn records(text: &str) -> Vec<(u32, PathBuf)> {
    text.lines().filter_map(|l| l.split_once('\t')).filter_map(|(uid, path)| Some((uid.parse().ok()?, PathBuf::from(path)))).collect()
}

/// mount's own words, or plainer ones for what people meet.
pub fn explain(said: &str, source: &str, version: Version) -> String {
    let low = said.to_lowercase();
    let has = |s: &str| low.contains(s);
    let (server, share) = source.rsplit_once(":/").map(|(h, p)| (h, format!("/{p}"))).unwrap_or((source, String::new()));
    let tried = version.tried();
    if has("statd") {
        return "The server\u{2019}s NFS version 3 needs file locking, and its service (rpc.statd) couldn\u{2019}t start on this computer.".into();
    }
    if has("resolve") || has("name or service not known") || has("resource temporarily unavailable") {
        return format!("There\u{2019}s no computer called {server}. Check the server\u{2019}s name.");
    }
    if has("access denied") || has("operation not permitted") || has("permission denied") {
        return format!("{server} refused {share} ({tried}). Check the share\u{2019}s path, and that the server lets this computer use it.");
    }
    if has("no such file") {
        return format!("{server} has no share at {share} ({tried}). Check the path; it can differ between versions 4 and 3.");
    }
    if has("not supported") || has("protonosupport") || has("version or transport") {
        return format!("{server} doesn\u{2019}t offer {tried}. Try another NFS version.");
    }
    if has("timed out") || has("no route") || has("unreachable") || has("host is down") {
        return format!("{server} didn\u{2019}t answer ({tried}).");
    }
    if has("refused") {
        return format!("{server} isn\u{2019}t sharing over {tried}.");
    }
    if has("bad option") || has("unknown filesystem") || has("helper program") {
        return "This computer needs the nfs-common package to use NFS.".into();
    }
    match said.lines().rev().find(|l| !l.trim().is_empty()) {
        Some(line) => format!("Couldn\u{2019}t connect to {source} with {tried}: {}", line.trim().trim_start_matches("mount.nfs: ").split(" on /run/").next().unwrap_or_default()),
        None => format!("Couldn\u{2019}t connect to {source} with {tried}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers() {
        assert_eq!(server("nas.local").unwrap(), "nas.local");
        assert_eq!(server("10.0.0.251").unwrap(), "10.0.0.251");
        assert_eq!(server("fe80::1%eth0").unwrap(), "[fe80::1%eth0]");
        assert_eq!(server("[fd00::2]").unwrap(), "[fd00::2]");
        // Nothing mount could take for an option, a list or a path.
        for bad in ["", "-o", "a b", "a,b", "a/b", "nas;rm", "nas\n", "..", "[]"] {
            assert!(server(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn shares() {
        for good in ["/", "/mnt/tank/My Media", "/a,b"] {
            assert!(share(good).is_ok(), "{good}");
        }
        for bad in ["", "media", "-o", "/a/../b", "/a\nb"] {
            assert!(share(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn places() {
        assert_eq!(place("/media/chris/films/").unwrap(), PathBuf::from("/media/chris/films"));
        for bad in ["", "/", "//", "films", "/a//b", "/a/./b", "/media/chris/../../etc", "/a\tb"] {
            assert!(place(bad).is_err(), "{bad:?}");
        }
        assert_eq!(in_media(Path::new("/media/chris/films"), "chris"), Some("films"));
        for other in ["/media/chris", "/media/sam/films", "/media/chris/a/b", "/home/chris/x"] {
            assert_eq!(in_media(Path::new(other), "chris"), None, "{other}");
        }
        assert!(own_place(Path::new("/proc/1/x")).is_err());
        assert!(own_place(Path::new("/home/chris/x")).is_ok());
    }

    #[test]
    fn errors_say_the_version() {
        let e = explain("mount.nfs: access denied by server while mounting nas:/x", "nas:/x", Version::Three);
        assert!(e.contains("version 3") && e.contains("refused /x"), "{e}");
        let e = explain("mount.nfs: mounting nas:/x failed, reason given by server: No such file or directory", "nas:/x", Version::Four);
        assert!(e.contains("no share at /x"), "{e}");
        assert!(explain("", "nas:/x", Version::Auto).contains("4 and 3"));
    }

    #[test]
    fn records_read_back() {
        assert_eq!(records("1000\t/media/chris/My Films\njunk\n"), vec![(1000, PathBuf::from("/media/chris/My Films"))]);
    }
}
