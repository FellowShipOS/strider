//! Old Nautilus's menus: File, Edit, View, Go, Bookmarks, Help. Items whose
//! feature isn't built yet are listed, greyed, and say which milestone
//! brings them when chosen.

use crate::folder::SortKey;
use crate::prefs::ViewKind;
use crate::actions::Action;
use crate::net::Net;
use crate::{Files, MenuId, Message, places, terminal};

pub struct Item {
    pub label: String,
    pub shortcut: &'static str,
    pub message: Message,
    /// A check mark or radio dot, when the item is a choice.
    pub check: Option<bool>,
    pub enabled: bool,
    pub rule_before: bool,
    /// Child items shown in a flyout submenu beside this row.
    pub submenu: Vec<Item>,
}

fn item(label: impl Into<String>, shortcut: &'static str, message: Message) -> Item {
    Item { label: label.into(), shortcut, message, check: None, enabled: true, rule_before: false, submenu: Vec::new() }
}

fn submenu(label: impl Into<String>, children: Vec<Item>) -> Item {
    Item {
        label: label.into(),
        shortcut: "\u{25b8}",
        message: Message::Act(Action::CloseContext),
        check: None,
        enabled: true,
        rule_before: false,
        submenu: children,
    }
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
    fn rule_if(mut self, on: bool) -> Self {
        self.rule_before |= on;
        self
    }
    fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
}

fn act(label: impl Into<String>, shortcut: &'static str, action: Action) -> Item {
    item(label, shortcut, Message::Act(action))
}

/// "Undo Rename", "Redo Move to Trash", or just "Undo".
fn undo_label(verb: &str, record: Option<&crate::ops::Record>) -> String {
    match record {
        Some(r) => format!("{verb} {}", r.label()),
        None => verb.to_string(),
    }
}

/// Open in Terminal for a folder. Listed even where it can't be, greyed.
fn folder_terminal(dir: &std::path::Path) -> Item {
    let can = terminal::available() && terminal::local(dir).is_some_and(|d| d.is_dir());
    act("Open in Terminal", "", Action::Terminal(dir.to_path_buf())).enabled(can)
}

/// For one file, what a terminal can do with it: open it in an editor, run
/// it, both, or neither.
fn file_terminal(entry: &crate::folder::Entry) -> Vec<Item> {
    let Some(path) = terminal::local(&entry.path).filter(|_| terminal::available()) else { return Vec::new() };
    let can = terminal::for_file(&path, &entry.mime);
    let mut v = Vec::new();
    if can.open {
        v.push(act("Open in Terminal", "", Action::TerminalOpen(path.clone())));
    }
    if can.run {
        v.push(act("Run in Terminal", "", Action::TerminalRun(path)));
    }
    v
}

/// "Open with Ristretto" (the default, Enter), up to three other apps that
/// say they open the type, and "Open with Other Application…". Folders
/// open here.
fn open_items(s: &Files) -> Vec<Item> {
    let picked: Vec<&crate::folder::Entry> = s.visible.iter().zip(&s.selected).filter(|(_, x)| **x).map(|(e, _)| e).collect();
    let Some(first) = picked.first() else { return vec![item("Open", "Enter", Message::OpenSelection)] };
    if first.is_dir && picked.len() == 1 {
        return vec![
            item("Open", "Enter", Message::OpenSelection),
            item("Open in New Tab", "", Message::Tab(crate::tabs::TabMsg::New(Some(first.path.clone())))),
            item("Open in New Window", "", Message::OpenInWindow(first.path.clone())),
            folder_terminal(&first.path),
        ];
    }
    if first.is_dir || picked.iter().any(|e| e.mime != first.mime) {
        return vec![item("Open", "Enter", Message::OpenSelection)];
    }
    let apps = s.apps.for_type(&first.mime);
    let mut v = Vec::new();
    match &apps.default {
        Some(app) => v.push(item(format!("Open with {}", app.name), "Enter", Message::OpenSelection)),
        None => v.push(item("Open", "Enter", Message::OpenSelection)),
    }
    for app in apps.others.iter().take(3) {
        v.push(act(format!("Open with {}", app.name), "", Action::OpenWith(app.id.clone())));
    }
    v.push(act("Open with Other Application\u{2026}", "", Action::OpenWithOther));
    if picked.len() == 1 {
        v.extend(file_terminal(first));
    }
    v
}

fn create_new_items(templates: &[places::Template]) -> Vec<Item> {
    let mut create = vec![
        act("Folder\u{2026}", "Shift+Ctrl+N", Action::NewFolder),
        act("Empty File", "", Action::NewFile { stem: "untitled document", ext: "" }),
        act("Text File", "", Action::NewFile { stem: "untitled document", ext: ".txt" }),
    ];
    for (idx, tpl) in templates.iter().enumerate() {
        create.push(act(tpl.name.clone(), "", Action::NewFromTemplate(tpl.path.clone())).rule_if(idx == 0));
    }
    create
}

/// The right-click menu: for an item (and whatever else is selected with
/// it), or for empty space in the folder.
pub fn context(s: &Files, on_item: bool) -> Vec<Item> {
    let trash = s.in_trash();
    if s.is_remote() {
        let place = s.dir == std::path::Path::new(places::COMPUTER) || s.dir == std::path::Path::new(places::NETWORK);
        return match on_item {
            true if place => vec![item("Open", "Enter", Message::OpenSelection), act("Properties", "Alt+Enter", Action::Properties).rule()],
            true => vec![item("Open", "Enter", Message::OpenSelection)],
            false => vec![
                item("Reload", "F5", Message::Reload),
                folder_terminal(&s.dir),
                item("Connect to Server\u{2026}", "", Message::Net(Net::ConnectOpen)).rule(),
            ],
        };
    }
    match (on_item, trash) {
        (true, false) => {
            let picked: Vec<&crate::folder::Entry> = s.visible.iter().zip(&s.selected).filter(|(_, x)| **x).map(|(e, _)| e).collect();
            let mut v = open_items(s);
            let archives = !picked.is_empty() && picked.iter().all(|e| !e.is_dir && crate::archive::is_archive(&e.name));
            if archives {
                v.push(act("Extract Here", "", Action::ExtractHere).rule());
            }
            v.push(act("Compress\u{2026}", "", Action::CompressOpen).rule_if(!archives));
            v.push(act("Cut", "Ctrl+X", Action::Cut).rule());
            v.push(act("Copy", "Ctrl+C", Action::Copy));
            if let [only] = picked.as_slice() {
                if only.is_dir {
                    v.push(act("Paste into Folder", "", Action::PasteInto(only.path.clone())));
                }
            }
            v.push(act("Duplicate", "", Action::Duplicate));
            v.push(act("Make Link", "", Action::MakeLink));
            v.push(act("Copy Path", "", Action::CopyPath));
            v.extend([
                act("Rename\u{2026}", "F2", Action::StartRename).enabled(picked.len() == 1).rule(),
                act("Move to Trash", "Delete", Action::Trash),
                act("Delete Permanently", "Shift+Delete", Action::Delete),
                act("Properties", "Alt+Enter", Action::Properties).rule(),
            ]);
            v
        }
        (true, true) => vec![
            act("Restore", "", Action::Restore),
            act("Delete Permanently", "Shift+Delete", Action::Delete),
            act("Properties", "Alt+Enter", Action::Properties).rule(),
        ],
        (false, false) => {
            let f = &s.folder;
            let create = create_new_items(&s.templates);
            let sort = vec![
                item("Name", "", Message::SetSort(SortKey::Name)).check(f.sort == SortKey::Name),
                item("Size", "", Message::SetSort(SortKey::Size)).check(f.sort == SortKey::Size),
                item("Type", "", Message::SetSort(SortKey::Type)).check(f.sort == SortKey::Type),
                item("Modification Date", "", Message::SetSort(SortKey::Modified)).check(f.sort == SortKey::Modified),
                item("Reversed Order", "", Message::ToggleReverse).check(f.reverse).rule(),
            ];
            let view_mode = vec![
                item("Icons", "Ctrl+1", Message::SetView(ViewKind::Icons)).check(f.view == ViewKind::Icons),
                item("List", "Ctrl+2", Message::SetView(ViewKind::List)).check(f.view == ViewKind::List),
                item("Zoom In", "Ctrl++", Message::ZoomIn).rule(),
                item("Zoom Out", "Ctrl+-", Message::ZoomOut),
                item("Normal Size", "Ctrl+0", Message::ZoomNormal),
            ];
            vec![
                submenu("Create New", create),
                act("Paste", "Ctrl+V", Action::Paste),
                folder_terminal(&s.dir).rule(),
                item("Reload", "F5", Message::Reload),
                item("Add Bookmark", "Ctrl+D", Message::Mark(crate::bookmarks::Mark::Add)),
                submenu("Sort By", sort).rule(),
                submenu("View Mode", view_mode),
                item("Show Hidden Files", "Ctrl+H", Message::ToggleHidden).check(s.prefs.show_hidden),
                item("Select All", "Ctrl+A", Message::SelectAll).rule(),
                item("Invert Selection", "Shift+Ctrl+I", Message::InvertSelection),
                act(undo_label("Undo", s.undo.last()), "Ctrl+Z", Action::Undo).enabled(!s.undo.is_empty()).rule(),
                act(undo_label("Redo", s.redo.last()), "Shift+Ctrl+Z", Action::Redo).enabled(!s.redo.is_empty()),
                act("Properties", "Alt+Enter", Action::Properties).rule(),
            ]
        }
        (false, true) => vec![act("Empty Trash", "", Action::EmptyTrash), item("Select All", "Ctrl+A", Message::SelectAll)],
    }
}

/// The side pane's right-click menu, for a place or a bookmark, as old
/// Nautilus had it.
pub fn place_menu(_s: &Files, path: &std::path::Path, mark: bool) -> Vec<Item> {
    let p = path.to_path_buf();
    let mut v = vec![
        item("Open", "", Message::Go(p.clone())),
        item("Open in New Tab", "", Message::Tab(crate::tabs::TabMsg::New(Some(p.clone())))),
        item("Open in New Window", "", Message::OpenInWindow(p.clone())),
        folder_terminal(path),
    ];
    if mark {
        v.push(item("Remove Bookmark", "", Message::Mark(crate::bookmarks::Mark::RemovePlace(p.clone()))).rule());
        v.push(item("Edit Bookmarks\u{2026}", "Ctrl+B", Message::Mark(crate::bookmarks::Mark::Edit)));
    }
    if !places::is_uri(path) && path.is_dir() {
        v.push(act("Properties", "", Action::PropertiesOf(p)).rule());
    }
    v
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
    label.len() as f32 * 8.0 * fellowship_theme::fonts::scale() + 24.0
}

const M4: &str = "This comes with milestone 4.";

pub fn items(id: MenuId, s: &Files) -> Vec<Item> {
    let any = s.selected.iter().any(|x| *x);
    let f = &s.folder;
    match id {
        MenuId::File => {
            let mut v = vec![
                item("New Window", "Ctrl+N", Message::NewWindow),
                item("New Tab", "Ctrl+T", Message::Tab(crate::tabs::TabMsg::New(None))),
                act("Create Folder", "Shift+Ctrl+N", Action::NewFolder).enabled(!s.in_trash()),
                item("Open", "Enter", Message::OpenSelection).enabled(any).rule(),
                act("Open with Other Application\u{2026}", "", Action::OpenWithOther).enabled(any && !s.is_remote()),
                folder_terminal(&s.dir).enabled(terminal::available() && !s.in_trash() && terminal::local(&s.dir).is_some()),
                act("Compress\u{2026}", "", Action::CompressOpen).enabled(any && !s.is_remote() && !s.in_trash()),
                item("Open Location…", "Ctrl+L", Message::LocationOpen(s.dir.display().to_string())),
                item("Connect to Server\u{2026}", "", Message::Net(Net::ConnectOpen)),
                act("Properties", "Alt+Enter", Action::Properties).rule(),
            ];
            if s.in_trash() {
                v.push(act("Restore", "", Action::Restore).enabled(any).rule());
                v.push(act("Empty Trash", "", Action::EmptyTrash));
            }
            if s.tab_count() > 1 {
                v.push(item("Close Tab", "Ctrl+W", Message::Tab(crate::tabs::TabMsg::Close(s.tab))).rule());
                v.push(item("Close Window", "Ctrl+Q", Message::Close));
            } else {
                v.push(item("Close", "Ctrl+W", Message::Close).rule());
            }
            v
        }
        MenuId::Edit => vec![
            act(undo_label("Undo", s.undo.last()), "Ctrl+Z", Action::Undo).enabled(!s.undo.is_empty()),
            act(undo_label("Redo", s.redo.last()), "Shift+Ctrl+Z", Action::Redo).enabled(!s.redo.is_empty()),
            act("Cut", "Ctrl+X", Action::Cut).enabled(any && !s.in_trash()).rule(),
            act("Copy", "Ctrl+C", Action::Copy).enabled(any),
            act("Paste", "Ctrl+V", Action::Paste).enabled(!s.in_trash()),
            item("Select All", "Ctrl+A", Message::SelectAll).rule(),
            item("Invert Selection", "Shift+Ctrl+I", Message::InvertSelection),
            act("Rename…", "F2", Action::StartRename).enabled(any && !s.in_trash()).rule(),
            act("Move to Trash", "Delete", Action::Trash).enabled(any && !s.in_trash()),
            act("Delete Permanently", "Shift+Delete", Action::Delete).enabled(any),
            waiting("Preferences", "", M4).rule(),
        ],
        MenuId::View => vec![
            item("Stop", "Esc", Message::Stop).enabled(s.loading()),
            item("Reload", "F5", Message::Reload),
            item("Side Pane", "F9", Message::ToggleSidePane).check(s.prefs.side_pane).rule(),
            item("Status Bar", "", Message::ToggleStatusBar).check(s.prefs.status_bar),
            item("Show Hidden Files", "Ctrl+H", Message::ToggleHidden).check(s.prefs.show_hidden).rule(),
            item("Search Sort and Filters", "Shift+Ctrl+F", Message::Find(crate::search::Find::ToggleRow)).check(s.prefs.search_filters),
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
            item("Open Parent", "Alt+Up", Message::Up).enabled(s.parent().is_some()),
            item("Home Folder", "Alt+Home", Message::Home).rule(),
            item("Computer", "", Message::Go(places::COMPUTER.into())),
            item("Network", "", Message::Go(places::NETWORK.into())),
            item("Location…", "Ctrl+L", Message::LocationOpen(s.dir.display().to_string())),
            item("Search for Files\u{2026}", "Ctrl+F", Message::Find(crate::search::Find::Open)).enabled(!s.is_remote()),
            item("Trash", "", Message::Go(crate::places::trash_files())).rule(),
        ],
        MenuId::Bookmarks => {
            let mut v = vec![
                item("Add Bookmark", "Ctrl+D", Message::Mark(crate::bookmarks::Mark::Add)).enabled(!s.in_trash()),
                item("Edit Bookmarks\u{2026}", "Ctrl+B", Message::Mark(crate::bookmarks::Mark::Edit)),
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
        MenuId::Help => vec![item("About Strider", "", Message::About)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_new_lists_templates_after_builtin_entries() {
        let tpls = vec![
            places::Template { name: "Letter.odt".into(), path: "/tmp/Letter.odt".into() },
            places::Template { name: "Script.sh".into(), path: "/tmp/Script.sh".into() },
        ];
        let items = create_new_items(&tpls);
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["Folder\u{2026}", "Empty File", "Text File", "Letter.odt", "Script.sh"]);
        assert!(items[3].rule_before);
        assert!(!items[4].rule_before);
    }
}
