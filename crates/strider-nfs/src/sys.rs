//! The system calls the helper is made of.

use std::ffi::{CStr, CString, OsStr};
use std::io::{Error, Result};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

fn c(s: &OsStr) -> Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| Error::from_raw_os_error(libc::EINVAL))
}

fn ok(r: libc::c_int) -> Result<()> {
    if r < 0 { Err(Error::last_os_error()) } else { Ok(()) }
}

/// A person's name and group.
pub fn person(uid: u32) -> Option<(String, u32)> {
    // SAFETY: one thread; the entry is copied before anything else is asked.
    unsafe {
        let p = libc::getpwuid(uid);
        if p.is_null() {
            return None;
        }
        Some((CStr::from_ptr((*p).pw_name).to_str().ok()?.to_string(), (*p).pw_gid))
    }
}

/// Do something with a person's own rights, then go back to being root.
pub fn as_person<T>(uid: u32, gid: u32, name: &str, f: impl FnOnce() -> T) -> std::result::Result<T, String> {
    let name = CString::new(name).map_err(|e| e.to_string())?;
    // SAFETY: plain calls; this process has one thread.
    unsafe {
        if libc::initgroups(name.as_ptr(), gid) != 0 || libc::setegid(gid) != 0 || libc::seteuid(uid) != 0 {
            return Err(format!("Couldn\u{2019}t look with your rights: {}.", Error::last_os_error()));
        }
        let out = f();
        if libc::seteuid(0) != 0 || libc::setegid(0) != 0 || libc::setgroups(0, std::ptr::null()) != 0 {
            return Err("Couldn\u{2019}t go back to the system\u{2019}s rights.".into());
        }
        Ok(out)
    }
}

/// Open a folder, from `dir` or else the root, following no links at all.
pub fn open_dir(dir: Option<&OwnedFd>, path: &Path, resolve: u64) -> Result<OwnedFd> {
    let root;
    let from = match dir {
        Some(d) => d.as_raw_fd(),
        None => {
            // SAFETY: a fixed string; the descriptor is owned at once.
            let fd = unsafe { libc::open(c"/".as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) };
            ok(fd)?;
            root = unsafe { OwnedFd::from_raw_fd(fd) };
            root.as_raw_fd()
        }
    };
    let path = c(path.as_os_str())?;
    // SAFETY: all-zero is a valid open_how.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_BENEATH | resolve;
    // SAFETY: the pointers outlive the call and the size is the struct's.
    let fd = unsafe { libc::syscall(libc::SYS_openat2, from, path.as_ptr(), &how, size_of::<libc::open_how>()) };
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: just opened, and nobody else's.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// Whether it had to be made.
pub fn mkdir_at(dir: &OwnedFd, name: &str, mode: u32) -> Result<bool> {
    let name = c(OsStr::new(name))?;
    // SAFETY: valid descriptor and string.
    match ok(unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), mode) }) {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == Some(libc::EEXIST) => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn own_at(dir: &OwnedFd, name: &str, uid: u32, gid: u32) -> Result<()> {
    let name = c(OsStr::new(name))?;
    // SAFETY: valid descriptor and string.
    ok(unsafe { libc::fchownat(dir.as_raw_fd(), name.as_ptr(), uid, gid, libc::AT_SYMLINK_NOFOLLOW) })
}

/// Who owns an open folder, and its permissions.
pub fn owner(dir: &OwnedFd) -> Result<(u32, u32)> {
    // SAFETY: all-zero is a valid stat to be filled in.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    ok(unsafe { libc::fstat(dir.as_raw_fd(), &mut st) })?;
    Ok((st.st_uid, st.st_mode & 0o7777))
}

pub fn is_empty(dir: &OwnedFd) -> Result<bool> {
    // The folder itself, by descriptor: not looked up again by name.
    Ok(std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))?.next().is_none())
}

pub fn enter(dir: &OwnedFd) -> Result<()> {
    // SAFETY: valid descriptor.
    ok(unsafe { libc::fchdir(dir.as_raw_fd()) })
}

const OPEN_TREE_CLONE: libc::c_uint = 1;
const MOVE_MOUNT_F_EMPTY_PATH: libc::c_uint = 0x4;
const MOVE_MOUNT_T_EMPTY_PATH: libc::c_uint = 0x40;

/// Put what's mounted at `from` on the open folder `to` as well.
pub fn move_mount(from: &Path, to: &OwnedFd) -> Result<()> {
    let from = c(from.as_os_str())?;
    // SAFETY: valid strings and descriptors throughout.
    unsafe {
        let tree = libc::syscall(libc::SYS_open_tree, libc::AT_FDCWD, from.as_ptr(), OPEN_TREE_CLONE | libc::O_CLOEXEC as libc::c_uint);
        if tree < 0 {
            return Err(Error::last_os_error());
        }
        let tree = OwnedFd::from_raw_fd(tree as i32);
        let r = libc::syscall(libc::SYS_move_mount, tree.as_raw_fd(), c"".as_ptr(), to.as_raw_fd(), c"".as_ptr(), MOVE_MOUNT_F_EMPTY_PATH | MOVE_MOUNT_T_EMPTY_PATH);
        ok(r as libc::c_int)
    }
}

pub fn detach(at: &Path) {
    if let Ok(at) = c(at.as_os_str()) {
        // SAFETY: valid string.
        unsafe { libc::umount2(at.as_ptr(), libc::MNT_DETACH | libc::UMOUNT_NOFOLLOW) };
    }
}

/// Unmount a name in the current folder; `now`, even if it's in use.
pub fn unmount(leaf: &OsStr, now: bool) -> Result<()> {
    let leaf = c(leaf)?;
    // SAFETY: valid string.
    ok(unsafe { libc::umount2(leaf.as_ptr(), libc::UMOUNT_NOFOLLOW | if now { libc::MNT_DETACH } else { 0 }) })
}

/// Held until it's dropped.
pub fn lock(path: &Path) -> Result<std::fs::File> {
    let f = std::fs::File::options().create(true).truncate(false).write(true).open(path)?;
    // SAFETY: valid descriptor.
    ok(unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) })?;
    Ok(f)
}

pub fn kill_children(pid: u32) {
    let list = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
    for child in list.split_whitespace().filter_map(|p| p.parse::<i32>().ok()) {
        kill_children(child as u32);
        // SAFETY: a plain signal.
        unsafe { libc::kill(child, libc::SIGKILL) };
    }
}

pub struct Mounted {
    pub at: PathBuf,
    pub kind: String,
}

pub fn mounts() -> Vec<Mounted> {
    let text = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
    text.split(|b| *b == b'\n').filter_map(mount_line).collect()
}

fn mount_line(line: &[u8]) -> Option<Mounted> {
    let mut words = line.split(|b| *b == b' ');
    let at = unescape(words.nth(4)?);
    let kind = words.skip_while(|w| *w != b"-").nth(1)?;
    Some(Mounted { at: PathBuf::from(std::ffi::OsString::from_vec(at)), kind: String::from_utf8_lossy(kind).into_owned() })
}

/// `\040` is a space.
fn unescape(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let octal = (s[i] == b'\\').then(|| s.get(i + 1..i + 4)).flatten().and_then(|o| u8::from_str_radix(std::str::from_utf8(o).ok()?, 8).ok());
        match octal {
            Some(b) => {
                out.push(b);
                i += 4;
            }
            None => {
                out.push(s[i]);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mountinfo() {
        let m = mount_line(b"36 35 0:50 / /media/chris/My\\040Films rw,nosuid shared:1 - nfs4 nas:/x rw,vers=4.2").unwrap();
        assert_eq!((m.at, m.kind.as_str()), (PathBuf::from("/media/chris/My Films"), "nfs4"));
    }
}
