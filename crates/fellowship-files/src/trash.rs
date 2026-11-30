//! The Trash: the shared `freedesktop-trash` crate (also used by Westlight),
//! plus the one rule that is Strider's own: a share through GVfs has no Trash.

use std::path::Path;

pub use freedesktop_trash::{Trashed, delete, home_items, is_trash_folder, purge, record, restore, trash};

/// Whether an item can go to a Trash: a share through GVfs has none (its
/// FUSE folder can't hold one, and GVfs's SMB backend keeps none either), so
/// there Strider asks before deleting for good, as Nautilus does.
pub fn has_trash(path: &Path) -> bool {
    crate::places::gvfs_root(path).is_none() && freedesktop_trash::can_trash(path)
}

/// Tests that point `XDG_DATA_HOME` at a scratch trash take turns.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
