//! Strider's root helper for NFS shares, run through pkexec
//! (`org.fellowship.strider.nfs`):
//!
//!   strider-nfs-helper mount SERVER /SHARE /MOUNT/AT auto|4|3
//!   strider-nfs-helper unmount /MOUNT/AT
//!
//! and by systemd when somebody's last session ends
//! (`user-runtime-dir@.service.d`), to disconnect what they connected:
//!
//!   strider-nfs-helper logout UID
//!
//! Everything it is given comes from an ordinary program, so:
//! - it mounts only NFS, always `nosuid,nodev`, with no option of the
//!   caller's beyond the version;
//! - it mounts only at `/media/USER/NAME`, or on an empty folder the caller
//!   owns. The share is mounted in a private place first and then moved onto
//!   the folder that was checked, by file descriptor, so swapping the folder
//!   for a link in between changes nothing;
//! - it disconnects only what the same person connected, from the list in
//!   `/run/strider-nfs/mounts` ("UID<tab>PATH" lines).
//!
//! What goes wrong is said on stderr, in words Strider shows as they are.

mod check;
mod sys;

use std::fs;
use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use check::Version;

const RUN: &str = "/run/strider-nfs";
const MOUNT: &str = "/usr/bin/mount";
/// How long a server gets to answer.
const PATIENCE: Duration = Duration::from_secs(60);

struct Caller {
    uid: u32,
    gid: u32,
    name: String,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["mount", server, share, at, version] => caller().and_then(|c| mount(&c, server, share, at, version)),
        ["unmount", at] => caller().and_then(|c| unmount(&c, at)),
        ["logout", uid] => logout(uid),
        _ => {
            eprintln!("usage: strider-nfs-helper mount SERVER /SHARE /MOUNT/AT auto|4|3\n       strider-nfs-helper unmount /MOUNT/AT");
            std::process::exit(2);
        }
    };
    if let Err(why) = done {
        eprintln!("{why}");
        std::process::exit(1);
    }
}

/// Who asked: pkexec says.
fn caller() -> Result<Caller, String> {
    // SAFETY: takes nothing, changes nothing.
    if unsafe { libc::geteuid() } != 0 {
        return Err("strider-nfs-helper runs through pkexec.".into());
    }
    let uid: u32 = std::env::var("PKEXEC_UID").ok().and_then(|u| u.parse().ok()).ok_or("strider-nfs-helper runs through pkexec.")?;
    let (name, gid) = sys::person(uid).ok_or("Who is asking isn\u{2019}t known on this computer.")?;
    Ok(Caller { uid, gid, name })
}

fn mount(who: &Caller, server: &str, share: &str, at: &str, version: &str) -> Result<(), String> {
    let server = check::server(server)?;
    check::share(share)?;
    let at = check::place(at)?;
    let version = Version::parse(version)?;

    prepare()?;
    let _lock = sys::lock(&Path::new(RUN).join("lock")).map_err(|e| e.to_string())?;
    if sys::mounts().iter().any(|m| m.at == at) {
        return Err(format!("Something is already mounted at {}.", at.display()));
    }
    let (folder, made) = target(who, &at)?;
    let done = mount_onto(&folder, &format!("{server}:{share}"), version).and_then(|()| {
        let mut list = recorded();
        list.retain(|(_, path)| *path != at);
        list.push((who.uid, at.clone()));
        // Without its record nobody could disconnect it again.
        record(&list).inspect_err(|_| {
            let _ = leave(who, &at, true);
        })
    });
    if done.is_err() {
        if let Some(made) = made {
            let _ = fs::remove_dir(made);
        }
    }
    done
}

/// The folder to mount on, opened, and the one made for it if one was.
fn target(who: &Caller, at: &Path) -> Result<(OwnedFd, Option<PathBuf>), String> {
    if let Some(leaf) = check::in_media(at, &who.name) {
        let media = sys::open_dir(None, Path::new("media"), 0).map_err(|e| format!("Couldn\u{2019}t use /media: {e}."))?;
        // Where USB sticks go too (udisks makes the same folder).
        if sys::mkdir_at(&media, &who.name, 0o750).map_err(|e| format!("Couldn\u{2019}t make /media/{}: {e}.", who.name))? {
            sys::own_at(&media, &who.name, 0, who.gid).map_err(|e| e.to_string())?;
        }
        let own = sys::open_dir(Some(&media), Path::new(&who.name), 0).map_err(|e| format!("Couldn\u{2019}t use /media/{}: {e}.", who.name))?;
        let (owner, mode) = sys::owner(&own).map_err(|e| e.to_string())?;
        if owner != 0 || mode & 0o022 != 0 {
            return Err(format!("/media/{} isn\u{2019}t the system\u{2019}s own folder, so nothing can be mounted in it.", who.name));
        }
        let made = sys::mkdir_at(&own, leaf, 0o755).map_err(|e| format!("Couldn\u{2019}t make {}: {e}.", at.display()))?;
        let made = made.then(|| at.to_path_buf());
        let folder = match sys::open_dir(Some(&own), Path::new(leaf), libc::RESOLVE_NO_XDEV) {
            Ok(f) => f,
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => return Err(format!("Something is already mounted at {}.", at.display())),
            Err(e) => return Err(format!("Couldn\u{2019}t use {}: {e}.", at.display())),
        };
        usable(who, &folder, at, true)?;
        return Ok((folder, made));
    }
    check::own_place(at)?;
    let rel = at.strip_prefix("/").unwrap_or(at);
    // Looked up with the caller's own rights: nothing is learned about, or
    // reached through, a folder they can't open themselves.
    let folder = sys::as_person(who.uid, who.gid, &who.name, || sys::open_dir(None, rel, 0))?.map_err(|e| match e.raw_os_error() {
        Some(libc::ENOENT) => format!("{} doesn\u{2019}t exist. Make the folder first, or use one in /media/{}.", at.display(), who.name),
        Some(libc::ELOOP) => format!("{} goes through a link. Choose the folder it leads to.", at.display()),
        Some(libc::ENOTDIR) => format!("{} isn\u{2019}t a folder.", at.display()),
        _ => format!("Couldn\u{2019}t use {}: {e}.", at.display()),
    })?;
    usable(who, &folder, at, false)?;
    Ok((folder, None))
}

fn usable(who: &Caller, folder: &OwnedFd, at: &Path, roots_too: bool) -> Result<(), String> {
    let (owner, _) = sys::owner(folder).map_err(|e| e.to_string())?;
    if owner != who.uid && !(roots_too && owner == 0) {
        return Err(format!("{} isn\u{2019}t yours. Choose an empty folder of your own, or one in /media/{}.", at.display(), who.name));
    }
    match sys::is_empty(folder) {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!("{} has files in it, which would be hidden. Choose an empty folder.", at.display())),
        Err(e) => Err(format!("Couldn\u{2019}t look in {}: {e}.", at.display())),
    }
}

/// Mount in a private place, then put the mount on the folder.
fn mount_onto(folder: &OwnedFd, source: &str, version: Version) -> Result<(), String> {
    let staging = Path::new(RUN).join("staging");
    let stage = staging.join(std::process::id().to_string());
    let log = staging.join(format!("{}.log", std::process::id()));
    fs::create_dir(&stage).map_err(|e| format!("Couldn\u{2019}t get ready to connect: {e}."))?;
    let done = run_mount(source, &stage, &log, version).and_then(|()| {
        let moved = sys::move_mount(&stage, folder).map_err(|e| format!("Connected, but couldn\u{2019}t show it there: {e}."));
        sys::detach(&stage);
        moved
    });
    let _ = fs::remove_dir(&stage);
    let _ = fs::remove_file(&log);
    done
}

fn run_mount(source: &str, stage: &Path, log: &Path, version: Version) -> Result<(), String> {
    // To a file, not a pipe: rpc.statd, which version 3 may start, keeps it.
    let err = fs::File::create(log).map_err(|e| e.to_string())?;
    let mut child = Command::new(MOUNT)
        .args(["-t", "nfs", "-o", version.options(), "--", source])
        .arg(stage)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(err)
        .spawn()
        .map_err(|e| format!("Couldn\u{2019}t start mount: {e}."))?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if started.elapsed() > PATIENCE {
            // mount itself waits on mount.nfs: end both.
            sys::kill_children(child.id());
            let _ = child.kill();
            let _ = child.wait();
            sys::detach(stage);
            return Err(check::explain("timed out", source, version));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if status.success() {
        return Ok(());
    }
    Err(check::explain(&fs::read_to_string(log).unwrap_or_default(), source, version))
}

fn unmount(who: &Caller, at: &str) -> Result<(), String> {
    let at = check::place(at)?;
    prepare()?;
    let _lock = sys::lock(&Path::new(RUN).join("lock")).map_err(|e| e.to_string())?;
    let list = recorded();
    if !list.iter().any(|(uid, path)| *uid == who.uid && *path == at) {
        return Err(format!("{} isn\u{2019}t a share you connected from Strider.", at.display()));
    }
    let there = sys::mounts().iter().rev().find(|m| m.at == at).map(|m| m.kind.clone());
    match there.as_deref() {
        Some("nfs" | "nfs4") => leave(who, &at, false)?,
        Some(_) => return Err(format!("Something else is mounted at {} now.", at.display())),
        None => {}
    }
    record(&list.into_iter().filter(|(_, path)| *path != at).collect::<Vec<_>>())?;
    if check::in_media(&at, &who.name).is_some() {
        let _ = fs::remove_dir(&at);
    }
    Ok(())
}

/// Disconnect everything somebody connected, in use or not: they've gone.
fn logout(uid: &str) -> Result<(), String> {
    // SAFETY: takes nothing, changes nothing.
    if unsafe { libc::geteuid() } != 0 || std::env::var_os("PKEXEC_UID").is_some() {
        return Err("Only the system does this, at logout.".into());
    }
    if !Path::new(RUN).join("mounts").exists() {
        return Ok(());
    }
    let uid: u32 = uid.parse().map_err(|_| "Who logged out?".to_string())?;
    let (name, gid) = sys::person(uid).ok_or("Who logged out isn\u{2019}t known on this computer.")?;
    let who = Caller { uid, gid, name };
    prepare()?;
    let _lock = sys::lock(&Path::new(RUN).join("lock")).map_err(|e| e.to_string())?;
    let (theirs, others): (Vec<_>, Vec<_>) = recorded().into_iter().partition(|(u, _)| *u == uid);
    for (_, at) in &theirs {
        let nfs = sys::mounts().iter().rev().find(|m| m.at == *at).is_some_and(|m| matches!(m.kind.as_str(), "nfs" | "nfs4"));
        if nfs {
            if let Err(why) = leave(&who, at, true) {
                eprintln!("{why}");
                continue;
            }
        }
        if check::in_media(at, &who.name).is_some() {
            let _ = fs::remove_dir(at);
        }
    }
    let mounted = sys::mounts();
    let mut list = others;
    list.extend(theirs.into_iter().filter(|(_, at)| mounted.iter().any(|m| m.at == *at)));
    record(&list)
}

/// Unmount from inside the folder that holds it, opened without following
/// links, so a swapped link can't make this unmount something else.
fn leave(who: &Caller, at: &Path, now: bool) -> Result<(), String> {
    let (Some(parent), Some(leaf)) = (at.parent(), at.file_name()) else { return Err("That isn\u{2019}t a share.".into()) };
    let rel = parent.strip_prefix("/").unwrap_or(parent);
    let rel = if rel.as_os_str().is_empty() { Path::new(".") } else { rel };
    let dir = if check::in_media(at, &who.name).is_some() {
        sys::open_dir(None, rel, 0)
    } else {
        sys::as_person(who.uid, who.gid, &who.name, || sys::open_dir(None, rel, 0))?
    };
    let dir = dir.map_err(|e| format!("Couldn\u{2019}t reach {}: {e}.", at.display()))?;
    sys::enter(&dir).map_err(|e| e.to_string())?;
    let done = sys::unmount(leaf, now);
    let _ = std::env::set_current_dir("/");
    done.map_err(|e| match e.raw_os_error() {
        Some(libc::EBUSY) => format!("{} is in use. Close the files and programs using it, then try again.", at.display()),
        _ => format!("Couldn\u{2019}t disconnect {}: {e}.", at.display()),
    })
}

fn prepare() -> Result<(), String> {
    let make = |path: &Path, mode: u32| match fs::DirBuilder::new().mode(mode).create(path) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(format!("Couldn\u{2019}t make {}: {e}.", path.display())),
        _ => Ok(()),
    };
    // SAFETY: sets this process's own mask.
    unsafe { libc::umask(0o022) };
    make(Path::new(RUN), 0o755)?;
    make(&Path::new(RUN).join("staging"), 0o700)?;
    let meta = fs::symlink_metadata(RUN).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.uid() != 0 {
        return Err(format!("{RUN} isn\u{2019}t the system\u{2019}s own folder."));
    }
    Ok(())
}

fn recorded() -> Vec<(u32, PathBuf)> {
    let text = fs::read(Path::new(RUN).join("mounts")).unwrap_or_default();
    check::records(&String::from_utf8_lossy(&text))
}

fn record(list: &[(u32, PathBuf)]) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        let new = Path::new(RUN).join("mounts.new");
        let mut f = fs::File::create(&new)?;
        for (uid, path) in list {
            f.write_all(format!("{uid}\t").as_bytes())?;
            f.write_all(path.as_os_str().as_bytes())?;
            f.write_all(b"\n")?;
        }
        // SAFETY: the descriptor is open for as long as `f` is.
        unsafe { libc::fsync(f.as_raw_fd()) };
        fs::rename(new, Path::new(RUN).join("mounts"))
    };
    write().map_err(|e| format!("Couldn\u{2019}t note the share: {e}."))
}
