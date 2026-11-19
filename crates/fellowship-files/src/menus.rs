//! Old Nautilus's menus: File, Edit, View, Go, Bookmarks, Help. Items whose
//! feature isn't built yet are listed, greyed, and say which milestone
//! brings them when chosen.

use crate::folder::SortKey;
use crate::prefs::ViewKind;
use crate::{Files, MenuId, Message};

pub struct Item {
    pub label: String,
    pub shortcut: &'static str,
    pub message: Message,
    /// A check mark or radio dot, when the item is a choice.
    pub check: Option<bool>,
    pub enabled: bool,
    pub rule_before: bool,
}

fn item(label: impl Into<String>, shortcut: &'static str, message: Message) -> Item {
    Item { label: label.into(), shortcut, message, check: None, enabled: true, rule_before: false }
}

fn waiting(label: &'static str, shortcut: &'static str, why: &'static str) -> Item {
    Item { enabled: false, ..item(label, shortcut, Message::Waiting(why)) }
}

impl Item {
    fn check(mut self, on: bool) -> Self {
        self.check = Some(on);
        self
    }
    fn rule(mut self) -> Self {
        self.rule_before = true;
        self
    }
    fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
}

pub const TITLES: [(MenuId, &str); 6] = [
    (MenuId::File, "File"),
    (MenuId::Edit, "Edit"),
    (MenuId::View, "View"),
    (MenuId::Go, "Go"),
    (MenuId::Bookmarks, "Bookmarks"),
    (MenuId::Help, "Help"),
];

/// A title's width in the menu bar, so a dropdown can sit under it.
pub fn title_width(label: &str) -> f32 {
    label.len() as f32 * 8.0 + 24.0
}

const M2: &str = "This comes with milestone 2: moving, copying and deleting.";
const M3: &str = "This comes with milestone 3: drives and the network.";
const M4: &str = "This comes with milestone 4.";

pub fn items(id: MenuId, s: &Files) -> Vec<Item> {
    let any = s.selected.iter().any(|x| *x);
    let f = &s.folder;
    match id {
        MenuId::File => vec![
            item("New Window", "Ctrl+N", Message::NewWindow),
            waiting("Create Folder", "Shift+Ctrl+N", M2),
            item("Open", "Enter", Message::OpenSelection).enabled(any).rule(),
            waiting("Open With", "", M3),
            item("Open Location…", "Ctrl+L", Message::LocationOpen(s.dir.display().to_string())),
            waiting("Properties", "Alt+Enter", M2).rule(),
            item("Close", "Ctrl+W", Message::Close).rule(),
        ],
        MenuId::Edit => vec![
            waiting("Cut", "Ctrl+X", M2),
            waiting("Copy", "Ctrl+C", M2),
            waiting("Paste", "Ctrl+V", M2),
            item("Select All", "Ctrl+A", Message::SelectAll).rule(),
            item("Invert Selection", "Shift+Ctrl+I", Message::InvertSelection),
            waiting("Rename…", "F2", M2).rule(),
            waiting("Move to Trash", "Delete", M2),
            waiting("Preferences", "", M4).rule(),
        ],
        MenuId::View => vec![
            waiting("Stop", "", "Folders open at once for now, so there is nothing to stop."),
            item("Reload", "F5", Message::Reload),
            item("Side Pane", "F9", Message::ToggleSidePane).check(s.prefs.side_pane).rule(),
            item("Status Bar", "", Message::ToggleStatusBar).check(s.prefs.status_bar),
            item("Show Hidden Files", "Ctrl+H", Message::ToggleHidden).check(s.prefs.show_hidden).rule(),
            item("By Name", "", Message::SortBy(SortKey::Name)).check(f.sort == SortKey::Name).rule(),
            item("By Size", "", Message::SortBy(SortKey::Size)).check(f.sort == SortKey::Size),
            item("By Type", "", Message::SortBy(SortKey::Type)).check(f.sort == SortKey::Type),
            item("By Modification Date", "", Message::SortBy(SortKey::Modified)).check(f.sort == SortKey::Modified),
            item("Reversed Order", "", Message::ToggleReverse).check(f.reverse),
            item("Zoom In", "Ctrl++", Message::ZoomIn).rule(),
            item("Zoom Out", "Ctrl+-", Message::ZoomOut),
            item("Normal Size", "Ctrl+0", Message::ZoomNormal),
            item("View as Icons", "Ctrl+1", Message::SetView(ViewKind::Icons)).check(f.view == ViewKind::Icons).rule(),
            item("View as List", "Ctrl+2", Message::SetView(ViewKind::List)).check(f.view == ViewKind::List),
            waiting("View as Compact", "Ctrl+3", M4),
        ],
        MenuId::Go => vec![
            item("Back", "Alt+Left", Message::Back).enabled(!s.back.is_empty()),
            item("Forward", "Alt+Right", Message::Forward).enabled(!s.forward.is_empty()),
            item("Open Parent", "Alt+Up", Message::Up).enabled(s.dir.parent().is_some()),
            item("Home Folder", "Alt+Home", Message::Home).rule(),
            waiting("Computer", "", M3),
            waiting("Network", "", M3),
            item("Location…", "Ctrl+L", Message::LocationOpen(s.dir.display().to_string())),
            waiting("Search for Files…", "Ctrl+F", M4),
            item("Trash", "", Message::Go(crate::places::trash_files())).rule(),
        ],
        MenuId::Bookmarks => {
            let mut v = vec![
                waiting("Add Bookmark", "Ctrl+D", "Adding bookmarks waits on one question in the design: whether Files writes the shared bookmarks file."),
                waiting("Edit Bookmarks…", "Ctrl+B", "Editing bookmarks waits on the same question."),
            ];
            let mut first = true;
            for p in &s.places.1 {
                let msg = match (&p.path, p.waiting) {
                    (Some(path), None) => Message::Go(path.clone()),
                    (_, Some(why)) => Message::Waiting(why),
                    _ => continue,
                };
                let mut it = item(p.label.clone(), "", msg).enabled(p.waiting.is_none());
                if first {
                    it = it.rule();
                    first = false;
                }
                v.push(it);
            }
            v
        }
        MenuId::Help => vec![item("About Files", "", Message::About)],
    }
}
