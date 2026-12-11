//! Bookmarks (Chris, 2026-11-19): the standard GTK bookmarks file,
//! `~/.config/gtk-3.0/bookmarks`, read **and written**, so the file dialogs,
//! Nemo and Strider show the same list. One bookmark a line: a URI, then
//! optionally a space and a name. Shares are bookmarked by their URI
//! (`smb://nas.local/media/`), never by the folder GVfs's FUSE bridge happens
//! to show them at, so a bookmark connects the share again later, asking for
//! the password if it isn't remembered.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::places;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub uri: String,
    /// The name the person gave it, if any.
    pub label: Option<String>,
}

impl Bookmark {
    /// Where it goes: a folder on disk, or the URI itself for a share.
    pub fn place(&self) -> PathBuf {
        match self.uri.strip_prefix("file://") {
            Some(path) => PathBuf::from(places::decode(path)),
            None => PathBuf::from(&self.uri),
        }
    }

    pub fn is_remote(&self) -> bool {
        !self.uri.starts_with("file://")
    }

    /// Its name: the one given, else the folder's or the share's own.
    pub fn name(&self) -> String {
        if let Some(l) = self.label.as_ref().filter(|l| !l.trim().is_empty()) {
            return l.clone();
        }
        if self.is_remote() {
            return places::uri_label(&self.uri);
        }
        let place = self.place();
        match place.file_name() {
            Some(n) => n.to_string_lossy().into_owned(),
            None => place.display().to_string(),
        }
    }

    fn line(&self) -> String {
        match self.label.as_ref().filter(|l| !l.trim().is_empty()) {
            Some(l) => format!("{} {}", self.uri, l.replace('\n', " ")),
            None => self.uri.clone(),
        }
    }
}

pub fn file() -> PathBuf {
    places::config_home().join("gtk-3.0/bookmarks")
}

/// When the file last changed, to notice edits made elsewhere.
pub fn stamp() -> Option<SystemTime> {
    std::fs::metadata(file()).and_then(|m| m.modified()).ok()
}

pub fn parse(text: &str) -> Vec<Bookmark> {
    text.lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .map(|line| match line.split_once(' ') {
            Some((uri, label)) => Bookmark { uri: uri.to_string(), label: Some(label.to_string()) },
            None => Bookmark { uri: line.to_string(), label: None },
        })
        .collect()
}

pub fn load() -> Vec<Bookmark> {
    load_from(&file())
}

fn load_from(path: &Path) -> Vec<Bookmark> {
    std::fs::read_to_string(path).map(|t| parse(&t)).unwrap_or_default()
}

/// Write the list whole, swapped into place so a reader never sees half.
pub fn save(list: &[Bookmark]) -> Result<(), String> {
    save_to(&file(), list)
}

fn save_to(path: &Path, list: &[Bookmark]) -> Result<(), String> {
    let path = path.to_path_buf();
    let dir = path.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(dir).map_err(|e| format!("The bookmarks folder couldn\u{2019}t be made: {e}"))?;
    let mut text = String::new();
    for b in list {
        text.push_str(&b.line());
        text.push('\n');
    }
    let tmp = dir.join(".bookmarks.strider");
    std::fs::write(&tmp, text)
        .and_then(|_| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("The bookmarks couldn\u{2019}t be saved: {e}"))
}

/// `/home/chris/Code Projects` → `file:///home/chris/Code%20Projects`, as
/// GTK writes it.
pub fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(b) {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The bookmark for a place shown in a window: a share's URI for a folder
/// inside a share GVfs mounted, the URI itself for a remote place, else the
/// folder.
pub fn for_place(dir: &Path) -> Bookmark {
    if places::is_uri(dir) {
        return Bookmark { uri: dir.to_string_lossy().into_owned(), label: None };
    }
    if let Some(uri) = places::gvfs_uri(dir) {
        return Bookmark { uri, label: Some(crate::view::folder_name(dir)) };
    }
    if let Some(uri) = crate::nfs::uri_of(dir) {
        return Bookmark { uri, label: Some(crate::view::folder_name(dir)) };
    }
    Bookmark { uri: file_uri(dir), label: None }
}

/// The same place, ignoring a trailing slash.
pub fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

#[derive(Debug, Clone)]
pub enum Mark {
    /// Ctrl+D: bookmark the place this window shows.
    Add,
    /// Ctrl+B: the Edit Bookmarks dialog.
    Edit,
    Pick(usize),
    Name(String),
    Location(String),
    /// Enter in the name or location field: keep the edit.
    Commit,
    Remove,
    /// Move the chosen bookmark up (true) or down.
    Move(bool),
    /// Remove the bookmark for this place (the side pane's right-click).
    RemovePlace(PathBuf),
    Close,
}

/// Old Nautilus's Edit Bookmarks window: the list, and the chosen one's
/// name and location, editable.
pub struct Editor {
    pub list: Vec<Bookmark>,
    pub chosen: Option<usize>,
    pub name: String,
    pub location: String,
}

pub const EDIT_NAME_ID: &str = "bookmark-name";

impl Editor {
    fn pick(&mut self, i: usize) {
        if let Some(b) = self.list.get(i) {
            self.chosen = Some(i);
            self.name = b.name();
            self.location = match b.is_remote() {
                true => b.uri.clone(),
                false => b.place().display().to_string(),
            };
        }
    }
}

/// A typed location as a bookmark URI: `~/Films` or `/srv/media` become
/// `file://` URIs, `smb://…` stays as typed.
fn typed_uri(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return None;
    }
    if places::is_uri(Path::new(typed)) {
        return Some(typed.to_string());
    }
    let path = match typed.strip_prefix('~') {
        Some(rest) => places::home().join(rest.trim_start_matches('/')),
        None => PathBuf::from(typed),
    };
    path.is_absolute().then(|| file_uri(&path))
}

impl crate::Files {
    /// Change the bookmarks file, remembering the change for undo.
    pub fn change_bookmarks(&mut self, after: Vec<Bookmark>, what: &'static str) -> bool {
        let before = load();
        if before == after {
            return true;
        }
        if let Err(e) = save(&after) {
            self.notice(e);
            return false;
        }
        tracing::info!(what, count = after.len(), "bookmarks saved");
        self.marks_stamp = stamp();
        self.remember_record(crate::ops::Record::Bookmarks { before, after: after.clone(), what });
        self.places = places::all();
        if let Some(ed) = &mut self.marks {
            ed.list = after;
        }
        true
    }

    /// Bookmark a place, unless it's there already. Says which.
    pub fn add_bookmark(&mut self, mark: Bookmark) {
        let mut list = load();
        let name = mark.name();
        if list.iter().any(|b| same(&b.uri, &mark.uri)) {
            self.notice(format!("\u{201c}{name}\u{201d} is already in your bookmarks."));
            return;
        }
        list.push(mark);
        if self.change_bookmarks(list, "Add Bookmark") {
            self.notice(format!("Added \u{201c}{name}\u{201d} to your bookmarks."));
        }
    }

    /// Bookmarks changed by another program (a file dialog) show here too.
    pub fn follow_bookmarks(&mut self) {
        let now = stamp();
        if now == self.marks_stamp {
            return;
        }
        self.marks_stamp = now;
        self.places = places::all();
        if let Some(ed) = &mut self.marks {
            ed.list = load();
            if ed.chosen.is_some_and(|i| i >= ed.list.len()) {
                ed.chosen = None;
            }
        }
    }

    pub fn mark(&mut self, m: Mark) -> iced::Task<crate::Message> {
        match m {
            Mark::Add => {
                if crate::trash::is_trash_folder(&self.dir) {
                    self.notice("The Trash is always in the side pane; it can\u{2019}t be bookmarked.");
                } else {
                    self.add_bookmark(for_place(&self.dir));
                }
                iced::Task::none()
            }
            Mark::Edit => {
                let mut ed = Editor { list: load(), chosen: None, name: String::new(), location: String::new() };
                if !ed.list.is_empty() {
                    ed.pick(0);
                }
                self.marks = Some(ed);
                iced::widget::operation::focus(EDIT_NAME_ID)
            }
            Mark::Pick(i) => {
                let _ = self.mark(Mark::Commit);
                if let Some(ed) = &mut self.marks {
                    ed.pick(i);
                }
                iced::Task::none()
            }
            Mark::Name(v) => {
                if let Some(ed) = &mut self.marks {
                    ed.name = v;
                }
                iced::Task::none()
            }
            Mark::Location(v) => {
                if let Some(ed) = &mut self.marks {
                    ed.location = v;
                }
                iced::Task::none()
            }
            Mark::Commit => {
                let Some(ed) = &self.marks else { return iced::Task::none() };
                let Some(i) = ed.chosen else { return iced::Task::none() };
                let Some(old) = ed.list.get(i).cloned() else { return iced::Task::none() };
                let Some(uri) = typed_uri(&ed.location) else {
                    self.notice("A bookmark\u{2019}s location is a folder such as /srv/media or ~/Films, or a share such as smb://nas.local/media.");
                    return iced::Task::none();
                };
                let mut new = Bookmark { uri, label: None };
                // A name that's only the folder's own stays unnamed, as GTK writes it.
                let typed = ed.name.trim().to_string();
                if !typed.is_empty() && typed != new.name() {
                    new.label = Some(typed);
                }
                if new == old {
                    return iced::Task::none();
                }
                let what = if new.uri == old.uri { "Rename Bookmark" } else { "Change Bookmark" };
                let mut list = ed.list.clone();
                list[i] = new;
                self.change_bookmarks(list, what);
                if let Some(ed) = &mut self.marks {
                    ed.pick(i);
                }
                iced::Task::none()
            }
            Mark::Remove => {
                let Some(ed) = &self.marks else { return iced::Task::none() };
                let Some(i) = ed.chosen else { return iced::Task::none() };
                let mut list = ed.list.clone();
                if i >= list.len() {
                    return iced::Task::none();
                }
                list.remove(i);
                let left = list.len();
                self.change_bookmarks(list, "Remove Bookmark");
                if let Some(ed) = &mut self.marks {
                    ed.chosen = None;
                    if left > 0 {
                        ed.pick(i.min(left - 1));
                    } else {
                        ed.name.clear();
                        ed.location.clear();
                    }
                }
                iced::Task::none()
            }
            Mark::Move(up) => {
                let Some(ed) = &self.marks else { return iced::Task::none() };
                let Some(i) = ed.chosen else { return iced::Task::none() };
                let j = if up { i.checked_sub(1) } else { (i + 1 < ed.list.len()).then_some(i + 1) };
                let Some(j) = j else { return iced::Task::none() };
                let mut list = ed.list.clone();
                list.swap(i, j);
                self.change_bookmarks(list, "Move Bookmark");
                if let Some(ed) = &mut self.marks {
                    ed.pick(j);
                }
                iced::Task::none()
            }
            Mark::RemovePlace(place) => {
                let mut list = load();
                let before = list.len();
                list.retain(|b| b.place() != place && !same(&b.uri, &place.to_string_lossy()));
                if list.len() != before && self.change_bookmarks(list, "Remove Bookmark") {
                    self.notice("Bookmark removed. Ctrl+Z puts it back.");
                }
                iced::Task::none()
            }
            Mark::Close => {
                let _ = self.mark(Mark::Commit);
                self.marks = None;
                iced::Task::none()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_gtk_lines() {
        let list = parse("file:///home/chris/Code%20Projects\nsmb://nas.local/media/ Films\n\n");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].place(), PathBuf::from("/home/chris/Code Projects"));
        assert_eq!(list[0].name(), "Code Projects");
        assert_eq!(list[1].name(), "Films");
        assert!(list[1].is_remote());
        assert_eq!(list[1].place(), PathBuf::from("smb://nas.local/media/"));
        assert_eq!(list[1].line(), "smb://nas.local/media/ Films");
        assert_eq!(file_uri(Path::new("/home/chris/Code Projects/café")), "file:///home/chris/Code%20Projects/caf%C3%A9");
        assert_eq!(Bookmark { uri: "smb://nas.local/media/".into(), label: None }.name(), "media");
    }

    #[test]
    fn typed_locations() {
        assert_eq!(typed_uri("/srv/my media"), Some("file:///srv/my%20media".into()));
        assert_eq!(typed_uri("smb://nas.local/media"), Some("smb://nas.local/media".into()));
        assert_eq!(typed_uri("films"), None);
    }

    #[test]
    fn saves_whole_file() {
        let dir = std::env::temp_dir().join(format!("strider-bookmarks-{}", std::process::id()));
        let file = dir.join("gtk-3.0/bookmarks");
        let list = vec![
            Bookmark { uri: file_uri(Path::new("/tmp/a b")), label: None },
            Bookmark { uri: "sftp://box/home/".into(), label: Some("Box".into()) },
        ];
        save_to(&file, &list).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "file:///tmp/a%20b\nsftp://box/home/ Box\n");
        assert_eq!(load_from(&file), list);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
