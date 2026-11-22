//! The Permissions tab (milestone 3), as old Nautilus laid it out: owner,
//! group and others each get an access level in words ("Read and write",
//! "Create and delete files"), a file can be allowed to run as a program,
//! and a folder can pass its settings on to everything inside it.
//!
//! Every change can be undone (Chris: "Ctrl+Z is my super power"): it
//! leaves a `Record::Permissions` with each item's mode and group before
//! and after.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Who a setting is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Owner,
    Group,
    Others,
}

impl Class {
    pub const ALL: [Class; 3] = [Class::Owner, Class::Group, Class::Others];

    /// How far the class's three bits sit from the right.
    fn shift(self) -> u32 {
        match self {
            Class::Owner => 6,
            Class::Group => 3,
            Class::Others => 0,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Class::Owner => 0,
            Class::Group => 1,
            Class::Others => 2,
        }
    }
}

/// An access level in old Nautilus's words, and the read/write/execute bits
/// it stands for.
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    None,
    // Files
    ReadOnly,
    ReadWrite,
    // Folders
    ListOnly,
    AccessFiles,
    CreateDelete,
}

impl Access {
    pub const FILE: [Access; 3] = [Access::None, Access::ReadOnly, Access::ReadWrite];
    pub const FOLDER: [Access; 4] = [Access::None, Access::ListOnly, Access::AccessFiles, Access::CreateDelete];

    /// The bits, rwx as 4/2/1. A file's execute bit is set apart.
    pub fn bits(self) -> u32 {
        match self {
            Access::None => 0,
            Access::ReadOnly => 4,
            Access::ReadWrite => 6,
            Access::ListOnly => 4,
            Access::AccessFiles => 5,
            Access::CreateDelete => 7,
        }
    }

    /// The level three bits make, if it's one of the named ones.
    pub fn of(bits: u32, folder: bool) -> Option<Access> {
        if folder {
            Access::FOLDER.into_iter().find(|a| a.bits() == bits)
        } else {
            // A file's execute bit has its own checkbox.
            Access::FILE.into_iter().find(|a| a.bits() == bits & 6)
        }
    }
}

impl std::fmt::Display for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Access::None => "None",
            Access::ReadOnly => "Read-only",
            Access::ReadWrite => "Read and write",
            Access::ListOnly => "List files only",
            Access::AccessFiles => "Access files",
            Access::CreateDelete => "Create and delete files",
        })
    }
}

pub fn class_bits(mode: u32, class: Class) -> u32 {
    (mode >> class.shift()) & 7
}

/// `mode` with one class's level changed. For a file, the class's execute
/// bit is kept as it was while the class can still read it.
pub fn with_access(mode: u32, class: Class, access: Access, folder: bool) -> u32 {
    let shift = class.shift();
    let keep = if folder || access.bits() & 4 == 0 { 0 } else { (mode >> shift) & 1 };
    (mode & !(7 << shift)) | ((access.bits() | keep) << shift)
}

/// A file allowed (or not) to run as a program: execute for everyone who
/// can read it, as old Nautilus did.
pub fn with_exec(mode: u32, on: bool) -> u32 {
    let mut mode = mode & !0o111;
    if on {
        for c in Class::ALL {
            if class_bits(mode, c) & 4 != 0 {
                mode |= 1 << c.shift();
            }
        }
    }
    mode
}

pub fn executable(mode: u32) -> bool {
    mode & 0o111 != 0
}

/// One item's permissions before and after a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    pub before: (u32, u32),
    pub after: (u32, u32),
}

/// Set an item's mode (the permission bits) and group.
pub fn apply(path: &Path, mode: u32, gid: u32) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.gid() != gid {
        std::os::unix::fs::chown(path, None, Some(gid)).map_err(|e| format!("Couldn\u{2019}t change the group of \u{201c}{}\u{201d}: {e}", name(path)))?;
    }
    let keep = meta.mode() & 0o7000;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(keep | (mode & 0o777))).map_err(|e| format!("Couldn\u{2019}t change the permissions of \u{201c}{}\u{201d}: {e}", name(path)))
}

fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// What the tab shows about one item.
#[derive(Debug, Clone)]
pub struct Facts {
    pub mode: u32,
    pub gid: u32,
    pub owner: String,
    pub group: String,
    pub folder: bool,
    /// The person running Strider owns it (or is root), so may change it.
    pub mine: bool,
    pub changed: Option<std::time::SystemTime>,
}

pub fn facts(path: &Path) -> Option<Facts> {
    let meta = std::fs::metadata(path).ok()?;
    let me = unsafe { libc::geteuid() };
    Some(Facts {
        mode: meta.mode() & 0o777,
        gid: meta.gid(),
        owner: user_name(meta.uid()),
        group: group_name(meta.gid()),
        folder: meta.is_dir(),
        mine: me == 0 || me == meta.uid(),
        changed: std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(meta.ctime().max(0) as u64)),
    })
}

fn c_name(ptr: *const libc::c_char) -> Option<String> {
    (!ptr.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(ptr) }.to_string_lossy().into_owned())
}

pub fn user_name(uid: u32) -> String {
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut out = std::ptr::null_mut();
    let found = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if found == 0 && !out.is_null() {
        let login = c_name(pw.pw_name).unwrap_or_default();
        // "Chris - chris", as old Nautilus wrote it, when there's a full name.
        let full = c_name(pw.pw_gecos).map(|g| g.split(',').next().unwrap_or("").to_string()).unwrap_or_default();
        return if full.is_empty() || full == login { login } else { format!("{full} - {login}") };
    }
    uid.to_string()
}

pub fn group_name(gid: u32) -> String {
    let mut gr: libc::group = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut out = std::ptr::null_mut();
    let found = unsafe { libc::getgrgid_r(gid, &mut gr, buf.as_mut_ptr(), buf.len(), &mut out) };
    if found == 0 && !out.is_null() {
        return c_name(gr.gr_name).unwrap_or_else(|| gid.to_string());
    }
    gid.to_string()
}

/// The groups an item can be given: those the person belongs to.
pub fn my_groups() -> Vec<(u32, String)> {
    let n = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    let mut ids = vec![0 as libc::gid_t; n.max(0) as usize];
    let got = unsafe { libc::getgroups(ids.len() as i32, ids.as_mut_ptr()) };
    ids.truncate(got.max(0) as usize);
    ids.push(unsafe { libc::getegid() });
    ids.sort_unstable();
    ids.dedup();
    let mut out: Vec<(u32, String)> = ids.into_iter().map(|g| (g, group_name(g))).collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// A group in a pick list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupChoice(pub u32, pub String);

impl std::fmt::Display for GroupChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

/// "Apply Permissions to Enclosed Files": folders inside get the folder
/// levels, files the file levels (a class left as `None` keeps its bits).
/// Returns every change made, for undo, and what couldn't be changed.
pub fn apply_enclosed(root: &Path, folders: [Option<Access>; 3], files: [Option<Access>; 3], gid: u32) -> (Vec<Change>, Vec<String>) {
    let mut changes = Vec::new();
    let mut errors = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            errors.push(format!("Couldn\u{2019}t look inside \u{201c}{}\u{201d}.", name(&dir)));
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.file_type().is_symlink() {
                continue;
            }
            let folder = meta.is_dir();
            let before = (meta.mode() & 0o777, meta.gid());
            let mut mode = before.0;
            for c in Class::ALL {
                let level = if folder { folders[c.index()] } else { files[c.index()] };
                if let Some(level) = level {
                    mode = with_access(mode, c, level, folder);
                }
            }
            let after = (mode, gid);
            if after != before {
                match apply(&path, after.0, after.1) {
                    Ok(()) => changes.push(Change { path: path.clone(), before, after }),
                    Err(e) => errors.push(e),
                }
            }
            if folder {
                stack.push(path);
            }
        }
    }
    (changes, errors)
}

/// Put things back as `before` says (undo), returning the record that
/// redoes it.
pub fn reverse(changes: Vec<Change>) -> (Vec<Change>, Vec<String>) {
    let mut back = Vec::new();
    let mut errors = Vec::new();
    for c in changes.into_iter().rev() {
        match apply(&c.path, c.before.0, c.before.1) {
            Ok(()) => back.push(Change { path: c.path, before: c.after, after: c.before }),
            Err(e) => errors.push(e),
        }
    }
    (back, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_in_words() {
        assert_eq!(Access::of(class_bits(0o754, Class::Owner), true), Some(Access::CreateDelete));
        assert_eq!(Access::of(class_bits(0o754, Class::Group), true), Some(Access::AccessFiles));
        assert_eq!(Access::of(class_bits(0o754, Class::Others), true), Some(Access::ListOnly));
        assert_eq!(Access::of(class_bits(0o640, Class::Owner), false), Some(Access::ReadWrite));
        assert_eq!(Access::of(class_bits(0o751, Class::Others), false), Some(Access::None));
        // -wx on a folder has no name.
        assert_eq!(Access::of(3, true), None);
    }

    #[test]
    fn changing_a_level_keeps_the_rest() {
        assert_eq!(with_access(0o644, Class::Group, Access::ReadWrite, false), 0o664);
        // A program stays a program when its group may now write it.
        assert_eq!(with_access(0o755, Class::Group, Access::ReadWrite, false), 0o775);
        assert_eq!(with_access(0o755, Class::Others, Access::None, true), 0o750);
        assert_eq!(with_exec(0o640, true), 0o750);
        assert_eq!(with_exec(0o755, false), 0o644);
    }

    #[test]
    fn enclosed_and_undone() {
        let dir = std::env::temp_dir().join(format!("strider-perms-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join("inner/run.sh"), "#!/bin/sh").unwrap();
        std::fs::set_permissions(dir.join("a.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(dir.join("inner/run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(dir.join("inner"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let gid = std::fs::metadata(&dir).unwrap().gid();
        let mode = |p: &str| std::fs::metadata(dir.join(p)).unwrap().mode() & 0o777;
        let (changes, errors) = apply_enclosed(&dir, [None, None, Some(Access::None)], [None, None, Some(Access::None)], gid);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(changes.len(), 3);
        assert_eq!(mode("a.txt"), 0o640);
        assert_eq!(mode("inner"), 0o750);
        // Others lose read, and with it the execute they had.
        assert_eq!(mode("inner/run.sh"), 0o750);
        let (redo, errors) = reverse(changes);
        assert!(errors.is_empty());
        assert_eq!((mode("a.txt"), mode("inner"), mode("inner/run.sh")), (0o644, 0o755, 0o755));
        let (_, errors) = reverse(redo);
        assert!(errors.is_empty());
        assert_eq!(mode("a.txt"), 0o640);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
