//! The Trash, as the freedesktop Trash specification defines it, so Strider,
//! Nemo, the file dialogs and anything built on GIO share one Trash.
//!
//! An item on the home disk goes to `$XDG_DATA_HOME/Trash`; an item on
//! another disk to `.Trash-$UID` at the top of that disk (the spec's "per
//! disk" trash), because moving it home would mean copying it. Each trashed
//! item has an `.trashinfo` file recording where it came from and when, which
//! is what Restore reads.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// One item in a trash: the file in `files/` and its record in `info/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trashed {
    pub original: PathBuf,
    pub file: PathBuf,
    pub info: PathBuf,
}

/// The home trash's folder of items, the one Places shows.
pub fn home_files() -> PathBuf {
    home_trash().join("files")
}

fn home_trash() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| crate::places::home().join(".local/share"))
        .join("Trash")
}

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

/// The top of the disk a path is on: the highest folder still on its device.
fn top_of_disk(path: &Path) -> Option<PathBuf> {
    let dev = std::fs::symlink_metadata(path).ok()?.dev();
    let mut top = path.parent()?.to_path_buf();
    while let Some(up) = top.parent() {
        match std::fs::metadata(up) {
            Ok(m) if m.dev() == dev => top = up.to_path_buf(),
            _ => break,
        }
    }
    Some(top)
}

/// Where an item goes, and how its record names its old place: home items
/// by absolute path, per-disk items relative to the disk's top.
fn trash_for(path: &Path) -> Result<(PathBuf, PathBuf), String> {
    let home = home_trash();
    let _ = std::fs::create_dir_all(home.join("files"));
    let _ = std::fs::create_dir_all(home.join("info"));
    let item_dev = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.dev();
    if std::fs::metadata(&home).map(|m| m.dev()).ok() == Some(item_dev) {
        return Ok((home, path.to_path_buf()));
    }
    let top = top_of_disk(path).ok_or_else(|| format!("{} can't be moved to the Trash.", path.display()))?;
    let trash = top.join(format!(".Trash-{}", uid()));
    for sub in ["files", "info"] {
        std::fs::create_dir_all(trash.join(sub)).map_err(|_| no_trash(path))?;
    }
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o700));
    }
    let relative = path.strip_prefix(&top).map(Path::to_path_buf).unwrap_or_else(|_| path.to_path_buf());
    Ok((trash, relative))
}

/// Whether an item can go to a Trash: a share through GVfs has none (its
/// FUSE folder can't hold one, and GVfs's SMB backend keeps none either), so
/// there Strider asks before deleting for good, as Nautilus does.
pub fn has_trash(path: &Path) -> bool {
    crate::places::gvfs_root(path).is_none() && trash_for(path).is_ok()
}

fn no_trash(path: &Path) -> String {
    format!("The disk holding \u{201c}{}\u{201d} has no Trash Strider can use.", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())
}

/// `%`-encode a path for a `.trashinfo` file, as the spec asks.
fn encode(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~!$&'()*+,;=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Move an item to the Trash.
pub fn trash(path: &Path) -> Result<Trashed, String> {
    let (trash, recorded) = trash_for(path)?;
    let name = path.file_name().ok_or_else(|| format!("{} can't be moved to the Trash.", path.display()))?.to_string_lossy().into_owned();
    let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    // Claim a name by creating its record first, exclusively; then move the
    // item into place under the same name.
    for n in 1.. {
        let candidate = if n == 1 { name.clone() } else { format!("{name}.{n}") };
        let info = trash.join("info").join(format!("{candidate}.trashinfo"));
        let file = trash.join("files").join(&candidate);
        if file.symlink_metadata().is_ok() {
            continue;
        }
        let claimed = std::fs::OpenOptions::new().write(true).create_new(true).open(&info);
        let mut f = match claimed {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(no_trash(path)),
        };
        use std::io::Write;
        let body = format!("[Trash Info]\nPath={}\nDeletionDate={date}\n", encode(&recorded));
        if f.write_all(body.as_bytes()).is_err() {
            let _ = std::fs::remove_file(&info);
            return Err(no_trash(path));
        }
        return match std::fs::rename(path, &file) {
            Ok(()) => Ok(Trashed { original: path.to_path_buf(), file, info }),
            Err(e) => {
                let _ = std::fs::remove_file(&info);
                Err(format!("\u{201c}{name}\u{201d} couldn't be moved to the Trash: {e}"))
            }
        };
    }
    unreachable!()
}

/// What a trashed file's record says about it.
pub fn record(file: &Path) -> Option<Trashed> {
    let trash = file.parent()?.parent()?;
    let info = trash.join("info").join(format!("{}.trashinfo", file.file_name()?.to_string_lossy()));
    let text = std::fs::read_to_string(&info).ok()?;
    let recorded = text.lines().find_map(|l| l.strip_prefix("Path="))?;
    let recorded = PathBuf::from(crate::places::decode(recorded));
    let original = if recorded.is_absolute() {
        recorded
    } else {
        // A per-disk trash records paths from the top of its disk.
        trash.parent()?.join(recorded)
    };
    Some(Trashed { original, file: file.to_path_buf(), info })
}

/// Put an item back where it came from. Refuses if something new is there.
pub fn restore(item: &Trashed) -> Result<PathBuf, String> {
    if item.original.symlink_metadata().is_ok() {
        return Err(format!(
            "\u{201c}{}\u{201d} can't be restored: something with that name is already in {}.",
            item.original.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
            item.original.parent().map(|p| p.display().to_string()).unwrap_or_default()
        ));
    }
    if let Some(parent) = item.original.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::rename(&item.file, &item.original).map_err(|e| format!("Couldn't restore {}: {e}", item.original.display()))?;
    let _ = std::fs::remove_file(&item.info);
    Ok(item.original.clone())
}

/// Delete something for good, folders and all.
pub fn delete(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let done = if meta.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
    done.map_err(|e| format!("\u{201c}{}\u{201d} couldn't be deleted: {e}", path.display()))
}

/// Delete a trashed item and its record.
pub fn purge(file: &Path) -> Result<(), String> {
    delete(file)?;
    if let Some(item) = record(file) {
        let _ = std::fs::remove_file(item.info);
    }
    Ok(())
}

/// Everything in the home trash, for Empty Trash.
pub fn home_items() -> Vec<PathBuf> {
    std::fs::read_dir(home_files()).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

/// Whether a folder is a trash's `files` folder.
pub fn is_trash_folder(dir: &Path) -> bool {
    dir == home_files() || (dir.ends_with("files") && dir.parent().and_then(|p| p.file_name()).is_some_and(|n| n.to_string_lossy().starts_with(".Trash-")))
}

/// Tests that point `XDG_DATA_HOME` at a scratch trash take turns.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("strider-trash-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn trash_and_restore_round_trip_with_records() {
        let _turn = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = scratch("roundtrip");
        // A home trash inside the scratch folder, on the same disk.
        unsafe { std::env::set_var("XDG_DATA_HOME", d.join("data")) };
        std::fs::create_dir_all(d.join("data")).unwrap();
        let a = d.join("My notes.txt");
        std::fs::write(&a, "x").unwrap();
        let t = trash(&a).unwrap();
        assert!(!a.exists() && t.file.exists());
        let info = std::fs::read_to_string(&t.info).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath=") && info.contains("My%20notes.txt") && info.contains("DeletionDate="), "{info}");
        assert_eq!(record(&t.file).unwrap(), t);
        // A second item with the same name gets its own slot.
        std::fs::write(&a, "y").unwrap();
        let t2 = trash(&a).unwrap();
        assert_ne!(t.file, t2.file);
        assert!(restore(&t2).is_ok() && a.exists());
        assert!(restore(&t).is_err(), "restoring over a newer file is refused");
        std::fs::remove_dir_all(d).ok();
    }
}
