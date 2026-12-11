//! Everything that floats over the window: the right-click menu, the
//! "delete for good?" question, the "name already taken" dialog, Properties
//! (Basic, Permissions, Open With), the panel showing copies and moves in
//! progress, and milestone 3's questions: a share's password, a server's
//! question, Connect to Server, and Open with Other Application.

use fellowship_theme::fonts::px;
use fellowship_focus::{button, text_input};
use iced::widget::{checkbox, column, container, mouse_area, pick_list, progress_bar, radio, row, scrollable, space, stack, text};
use iced::{Alignment, Element, Length};

use crate::actions::{Action, Confirm, PermEdit, Tab};
use crate::net::{Field, Net, Service};
use crate::perms::{self, Access, Class};
use crate::folder;
use crate::ops::Answer;
use crate::{Files, Message, menus, style};

const MENU_WIDTH: f32 = 300.0;
const SUBMENU_WIDTH: f32 = 260.0;

fn menu_height(items: &[menus::Item]) -> f32 {
    items.len() as f32 * 31.0 + items.iter().filter(|i| i.rule_before).count() as f32 * 9.0 + 12.0
}

fn menu_list(items: Vec<menus::Item>) -> Element<'static, Message> {
    menu_list_width(items, MENU_WIDTH, None, false, None)
}

fn menu_list_width(
    items: Vec<menus::Item>,
    width: f32,
    open_sub: Option<usize>,
    track_hover: bool,
    max_height: Option<f32>,
) -> Element<'static, Message> {
    let mut list = column![].spacing(1);
    for (idx, it) in items.into_iter().enumerate() {
        if it.rule_before {
            list = list.push(container(container(space()).height(1).width(Length::Fill).style(style::rule)).padding([4, 6]));
        }
        let has_sub = !it.submenu.is_empty();
        let is_open = has_sub && open_sub == Some(idx);
        let mark = if it.check == Some(true) { "\u{2713}" } else { "" };
        let label = if it.enabled { text(it.label).size(px(14.0)) } else { text(it.label).size(px(14.0)).style(style::muted) };
        let line = row![text(mark).size(px(14.0)).width(18), label.width(Length::Fill), text(it.shortcut).size(px(12.0)).style(style::muted)]
            .spacing(6)
            .align_y(Alignment::Center);
        let on_press = if has_sub {
            Message::Act(Action::ContextSubmenu(Some(idx)))
        } else if it.enabled {
            Message::Pick(Box::new(it.message))
        } else {
            Message::Pick(Box::new(Message::Act(Action::CloseContext)))
        };
        let row_btn = button(line)
            .width(Length::Fill)
            .padding([6, 10])
            .style(style::menu_item_active(it.enabled, is_open))
            .on_press(on_press);
        if track_hover {
            let hover_msg = if has_sub {
                Message::Act(Action::ContextSubmenu(Some(idx)))
            } else {
                Message::Act(Action::ContextSubmenu(None))
            };
            list = list.push(mouse_area(row_btn).on_enter(hover_msg));
        } else {
            list = list.push(row_btn);
        }
    }
    let inner: Element<'static, Message> = match max_height {
        Some(h) => scrollable(list).height(h).into(),
        None => list.into(),
    };
    container(inner).width(width).padding(6).style(style::menu).into()
}

/// The right-click menu, where the pointer was, kept inside the window.
pub fn context_menu(s: &Files) -> Option<Element<'_, Message>> {
    let (item, at) = s.context?;
    let mut items = menus::context(s, item.is_some());
    let raw_main_h = menu_height(&items);
    let max_h = (s.height - 16.0).max(80.0);
    let main_clamp = (raw_main_h > max_h).then_some(max_h - 12.0);
    let height = raw_main_h.min(max_h);
    let x = at.x.min(s.width - MENU_WIDTH - 10.0).max(0.0);
    let y = at.y.min(s.height - height - 8.0).max(0.0);
    let active_sub = s.context_submenu.filter(|&i| items.get(i).is_some_and(|it| !it.submenu.is_empty()));
    let sub_layer = active_sub.map(|idx| {
        let row_offset = 6.0 + idx as f32 * 31.0 + items[..=idx].iter().filter(|i| i.rule_before).count() as f32 * 9.0;
        let sub_items = std::mem::take(&mut items[idx].submenu);
        let raw_h = menu_height(&sub_items);
        let clamp_h = (raw_h > max_h).then_some(max_h - 12.0);
        let sub_h = raw_h.min(max_h);
        let sub_x = if x + MENU_WIDTH - 4.0 + SUBMENU_WIDTH <= s.width - 8.0 {
            x + MENU_WIDTH - 4.0
        } else {
            (x - SUBMENU_WIDTH + 4.0).max(4.0)
        };
        let sub_y = (y + row_offset - 6.0).min(s.height - sub_h - 8.0).max(4.0);
        // Keep a placeholder so `has_sub` remains true on the parent row.
        items[idx].submenu.push(menus::Item {
            label: String::new(),
            shortcut: "",
            message: Message::Act(Action::CloseContext),
            check: None,
            enabled: false,
            rule_before: false,
            submenu: Vec::new(),
        });
        column![space().height(sub_y), row![space().width(sub_x), menu_list_width(sub_items, SUBMENU_WIDTH, None, false, clamp_h)]]
    });
    let closer = mouse_area(space().width(Length::Fill).height(Length::Fill))
        .on_press(Message::Act(Action::CloseContext))
        .on_right_press(Message::Act(Action::CloseContext));
    let mut layers = stack![
        closer,
        column![
            space().height(y),
            row![
                space().width(x),
                container(menu_list_width(items, MENU_WIDTH, active_sub, true, main_clamp))
                    .id(iced::widget::Id::new("strider-context-menu"))
            ]
        ],
    ];
    if let Some(sub) = sub_layer {
        layers = layers.push(sub);
    }
    Some(layers.into())
}

/// The side pane's right-click menu, where the pointer was.
pub fn place_menu(s: &Files) -> Option<Element<'_, Message>> {
    let (path, mark, at) = s.place_menu.as_ref()?;
    let items = menus::place_menu(s, path, *mark);
    let height = items.len() as f32 * 31.0 + items.iter().filter(|i| i.rule_before).count() as f32 * 9.0 + 12.0;
    let x = at.x.min(s.width - 310.0).max(0.0);
    let y = at.y.min(s.height - height - 8.0).max(0.0);
    let closer = mouse_area(space().width(Length::Fill).height(Length::Fill))
        .on_press(Message::Act(Action::CloseContext))
        .on_right_press(Message::Act(Action::CloseContext));
    Some(
        stack![
            closer,
            column![
                space().height(y),
                row![
                    space().width(x),
                    container(menu_list(items)).id(iced::widget::Id::new("strider-place-menu"))
                ]
            ]
        ]
        .into(),
    )
}

fn primary<'a>(label: &'a str, msg: Message) -> Element<'a, Message> {
    button(text(label).size(px(14.0))).padding([7, 16]).style(style::crumb(true)).on_press(msg).into()
}

fn secondary<'a>(label: &'a str, msg: Message) -> Element<'a, Message> {
    button(text(label).size(px(14.0))).padding([7, 16]).style(style::crumb(false)).on_press(msg).into()
}

/// A dialog in the middle of a dimmed window.
fn modal<'a>(body: Element<'a, Message>, width: f32) -> Element<'a, Message> {
    let scrim = mouse_area(container(space()).width(Length::Fill).height(Length::Fill).style(style::scrim)).on_press(Message::Act(Action::CloseContext));
    stack![scrim, container(container(body).width(width).padding(22).style(style::menu)).center(Length::Fill)].into()
}

fn names(paths: &[std::path::PathBuf]) -> String {
    match paths {
        [one] => format!("\u{201c}{}\u{201d}", one.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
        many => format!("these {} items", many.len()),
    }
}

fn confirm_text(c: &Confirm) -> (String, String, &'static str) {
    match c {
        Confirm::Delete(paths) => {
            let count = if paths.len() == 1 { "1 item".to_string() } else { format!("{} items", paths.len()) };
            (
                format!("Delete {} permanently?", names(paths)),
                format!("{count} will be deleted permanently. Items deleted permanently don\u{2019}t go to the Trash, and this can\u{2019}t be undone."),
                "Delete",
            )
        }
        Confirm::NoTrash(paths) => (
            format!("{} can\u{2019}t go to the Trash. Delete permanently?", names(paths)),
            "This share has no Trash, so items deleted here are gone for good. This can\u{2019}t be undone.".to_string(),
            "Delete",
        ),
        Confirm::UndoNoTrash(snaps, what) => {
            let paths: Vec<std::path::PathBuf> = snaps.iter().map(|s| s.path.clone()).collect();
            (
                format!("Undo \u{201c}{what}\u{201d} by deleting {} permanently?", names(&paths)),
                "What it made is on a share with no Trash, so undoing deletes it for good; what it was made from stays as it is. This can\u{2019}t be redone.".to_string(),
                "Delete",
            )
        }
        Confirm::EmptyTrash(items) => (
            "Empty all items from the Trash?".to_string(),
            format!("{} will be deleted permanently. This can\u{2019}t be undone.", if items.len() == 1 { "1 item".into() } else { format!("All {} items", items.len()) }),
            "Empty Trash",
        ),
    }
}

pub fn confirm(s: &Files) -> Option<Element<'_, Message>> {
    let (title, detail, yes) = confirm_text(s.confirm.as_ref()?);
    let body = column![
        text(title).size(px(18.0)),
        text(detail).size(px(14.0)).style(style::muted),
        row![space().width(Length::Fill), secondary("Cancel", Message::Act(Action::Confirm(false))), primary(yes, Message::Act(Action::Confirm(true)))].spacing(10),
    ]
    .spacing(14);
    Some(modal(body.into(), 460.0))
}

fn describe(s: &Files, path: &std::path::Path) -> Element<'static, Message> {
    let meta = std::fs::metadata(path).ok();
    let size = match &meta {
        Some(m) if m.is_dir() => "Folder".to_string(),
        Some(m) => folder::size_text(m.len()),
        None => "—".into(),
    };
    let when = folder::date_text(meta.and_then(|m| m.modified().ok()));
    let icon = if path.is_dir() { s.icons.folder(40.0) } else { s.icons.view_mime(&s.mime.icon_names(&s.mime.guess(&path.to_string_lossy(), false)), 40.0) };
    row![icon, column![text(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).size(px(14.0)), text(format!("{size} \u{b7} modified {when}")).size(px(12.0)).style(style::muted)].spacing(2)]
        .spacing(12)
        .align_y(Alignment::Center)
        .into()
}

pub fn conflict(s: &Files) -> Option<Element<'_, Message>> {
    let p = s.conflict.as_ref()?;
    let c = &p.conflict;
    let what = if c.both_folders { "folder" } else { "file" };
    let name = c.target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut buttons = row![space().width(Length::Fill), secondary("Cancel", Message::Act(Action::ConflictAnswer(Answer::Cancel))), secondary("Skip", Message::Act(Action::ConflictAnswer(Answer::Skip)))].spacing(8);
    buttons = buttons.push(secondary("Rename", Message::Act(Action::ConflictAnswer(Answer::Rename(String::new())))));
    buttons = if c.both_folders {
        buttons.push(primary("Merge", Message::Act(Action::ConflictAnswer(Answer::Merge))))
    } else {
        buttons.push(primary("Replace", Message::Act(Action::ConflictAnswer(Answer::Replace))))
    };
    let body = column![
        text(format!("A {what} named \u{201c}{name}\u{201d} is already here")).size(px(18.0)),
        text(if c.both_folders { "Merging puts the items you're copying into the folder that's here." } else { "Replacing moves the one that's here to the Trash." }).size(px(13.0)).style(style::muted),
        row![text("Here now").size(px(12.0)).style(style::heading).width(px(90.0)), describe(s, &c.target)].align_y(Alignment::Center),
        row![text("Incoming").size(px(12.0)).style(style::heading).width(px(90.0)), describe(s, &c.source)].align_y(Alignment::Center),
        row![
            text("Rename to").size(px(13.0)).width(px(90.0)),
            text_input("New name", &p.name).on_input(|v| Message::Act(Action::ConflictName(v))).style(style::location_input).padding([5, 8]).size(px(14.0)),
        ]
        .align_y(Alignment::Center),
        checkbox(p.all).label("Do this for every name that\u{2019}s taken").on_toggle(|v| Message::Act(Action::ConflictAll(v))).size(16).text_size(px(13.0)),
        buttons,
    ]
    .spacing(14);
    Some(modal(body.into(), 560.0))
}

pub fn properties(s: &Files) -> Option<Element<'_, Message>> {
    let p = s.properties.as_ref()?;
    let meta = std::fs::metadata(&p.path).ok();
    let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
    let mime = if is_dir { crate::mime::DIRECTORY.to_string() } else { s.mime.guess(&p.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), false) };
    let size = if is_dir {
        match p.total {
            Some((items, bytes)) => crate::actions::totals(items, bytes),
            None => "Counting\u{2026}".into(),
        }
    } else {
        meta.as_ref().map(|m| format!("{} ({} bytes)", folder::size_text(m.len()), m.len())).unwrap_or_default()
    };
    let icon = if is_dir { s.icons.folder(64.0) } else { s.icons.view_mime(&s.mime.icon_names(&mime), 64.0) };
    let name = p.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    let tab = |label: &'static str, t: Tab| -> Element<'_, Message> {
        let words = if p.tab == t { text(label).size(px(13.0)) } else { text(label).size(px(13.0)).style(style::muted) };
        mouse_area(container(words).padding([5, 12]).style(style::tab(p.tab == t))).on_press(Message::Act(Action::PropertiesTab(t))).into()
    };
    let tabs = row![tab("Basic", Tab::Basic), tab("Permissions", Tab::Permissions), tab("Open With", Tab::OpenWith)].spacing(6).align_y(Alignment::Center);
    let page: Element<'_, Message> = match p.tab {
        Tab::Basic => column![
            fact("Type", s.mime.describe(&mime)),
            fact(if is_dir { "Contents" } else { "Size" }, size),
            fact("Location", p.path.parent().map(|d| d.display().to_string()).unwrap_or_default()),
            fact("Volume", crate::actions::mount_point(&p.path)),
            fact("Modified", folder::date_text(meta.as_ref().and_then(|m| m.modified().ok()))),
            fact("Accessed", folder::date_text(meta.as_ref().and_then(|m| m.accessed().ok()))),
            fact("Free space", folder::free_space(&p.path).map(folder::size_text).unwrap_or_default()),
        ]
        .spacing(12)
        .into(),
        Tab::Permissions => permissions_page(p),
        Tab::OpenWith => open_with_page(s, &p.path, &mime, is_dir),
    };
    let body = column![
        tabs,
        row![icon, text(name).size(px(18.0))].spacing(14).align_y(Alignment::Center),
        page,
        row![space().width(Length::Fill), primary("Close", Message::Act(Action::CloseProperties))],
    ]
    .spacing(12);
    Some(modal(body.into(), 560.0))
}

fn fact<'a>(label: &'a str, value: String) -> iced::widget::Row<'a, Message> {
    row![text(label).size(px(13.0)).style(style::muted).width(px(120.0)), text(value).size(px(13.0))].spacing(10).align_y(Alignment::Center)
}

/// A level as a choice when it can be changed, as words when it can't.
fn level<'a>(folder: bool, now: Option<Access>, enabled: bool, on: impl Fn(Access) -> Message + 'a) -> Element<'a, Message> {
    let shown = now.map(|a| a.to_string()).unwrap_or_else(|| "Special".into());
    if !enabled {
        return text(shown).size(px(13.0)).into();
    }
    let options: &'static [Access] = if folder { &Access::FOLDER } else { &Access::FILE };
    pick_list(options, now, on).placeholder("Special").text_size(px(13.0)).padding([4, 8]).width(px(230.0)).into()
}

fn permissions_page(p: &crate::actions::Properties) -> Element<'_, Message> {
    let Some(f) = perms::facts(&p.path) else {
        return text("This item\u{2019}s permissions can\u{2019}t be read.").size(px(13.0)).style(style::muted).into();
    };
    let mine = f.mine;
    let access = |c: Class| -> Element<'_, Message> {
        let now = Access::of(perms::class_bits(f.mode, c), f.folder);
        let label = if f.folder { "Folder access" } else { "Access" };
        let mut lines = column![row![text(label).size(px(13.0)).style(style::muted).width(px(120.0)), level(f.folder, now, mine, move |a| Message::Act(Action::Perm(PermEdit::Access(c, a))))].spacing(10).align_y(Alignment::Center)].spacing(6);
        if f.folder {
            let files = p.file_access[c.index()];
            lines = lines.push(
                row![text("File access").size(px(13.0)).style(style::muted).width(px(120.0)), level(false, files, mine, move |a| Message::Act(Action::Perm(PermEdit::FileAccess(c, a))))]
                    .spacing(10)
                    .align_y(Alignment::Center),
            );
        }
        lines.into()
    };
    let groups: Vec<perms::GroupChoice> = perms::my_groups().into_iter().map(|(g, n)| perms::GroupChoice(g, n)).collect();
    let current = perms::GroupChoice(f.gid, f.group.clone());
    let group: Element<'_, Message> = if mine && groups.len() > 1 {
        pick_list(groups, Some(current), |g: perms::GroupChoice| Message::Act(Action::Perm(PermEdit::Group(g.0)))).text_size(px(13.0)).padding([4, 8]).width(px(230.0)).into()
    } else {
        text(f.group.clone()).size(px(13.0)).into()
    };
    let mut page = column![
        fact("Owner", f.owner.clone()),
        access(Class::Owner),
        row![text("Group").size(px(13.0)).style(style::muted).width(px(120.0)), group].spacing(10).align_y(Alignment::Center),
        access(Class::Group),
        text("Others").size(px(13.0)).style(style::heading),
        access(Class::Others),
    ]
    .spacing(8);
    if !f.folder {
        let exec = checkbox(perms::executable(f.mode)).label("Allow executing file as program").size(16).text_size(px(13.0));
        page = page.push(if mine { exec.on_toggle(|on| Message::Act(Action::Perm(PermEdit::Exec(on)))) } else { exec });
    }
    if f.folder {
        let apply = button(text("Apply Permissions to Enclosed Files").size(px(13.0))).padding([5, 12]).style(style::crumb(false));
        page = page.push(if mine { apply.on_press(Message::Act(Action::Perm(PermEdit::ApplyEnclosed))) } else { apply });
    }
    page = page.push(fact("Last changed", folder::date_text(f.changed)));
    if !mine {
        page = page.push(text("You are not the owner, so you can\u{2019}t change these permissions. Only an administrator can change an item\u{2019}s owner.").size(px(12.0)).style(style::muted));
    } else {
        page = page.push(text("Changes are made at once; Ctrl+Z undoes them. Only an administrator can change an item\u{2019}s owner.").size(px(12.0)).style(style::muted));
    }
    page.into()
}

fn open_with_page<'a>(s: &'a Files, path: &std::path::Path, mime: &str, is_dir: bool) -> Element<'a, Message> {
    if is_dir {
        return text("Folders open in Strider.").size(px(13.0)).style(style::muted).into();
    }
    let apps = s.apps.for_type(mime);
    let what = s.mime.describe(mime);
    let mut list = column![text(format!("Open \u{201c}{}\u{201d} and other \u{201c}{what}\u{201d} files with:", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())).size(px(13.0))].spacing(6);
    let default = apps.default.as_ref().map(|a| a.id.clone());
    let all: Vec<crate::apps::App> = apps.default.iter().cloned().chain(apps.others.iter().cloned()).collect();
    if all.is_empty() {
        list = list.push(text("No app says it opens this kind of file.").size(px(13.0)).style(style::muted));
    }
    let chosen = all.iter().position(|a| Some(&a.id) == default.as_ref());
    for (i, app) in all.iter().enumerate().take(8) {
        let id = app.id.clone();
        list = list.push(
            row![radio("", i, chosen, move |_| Message::Act(Action::SetDefaultApp(id.clone()))).size(px(15.0)), s.icons.view(&app.icon, 20.0), text(app.name.clone()).size(px(13.0))]
                .spacing(8)
                .align_y(Alignment::Center),
        );
    }
    list = list.push(button(text("Open with Other Application\u{2026}").size(px(13.0))).padding([5, 12]).style(style::crumb(false)).on_press(Message::Act(Action::OpenWithOther)));
    list.into()
}

/// A share asks for a password.
pub fn password(s: &Files) -> Option<Element<'_, Message>> {
    let p = s.password.as_ref()?;
    let field = |label: &'static str, value: &str, f: fn(String) -> Message| {
        row![text(label).size(px(13.0)).width(px(100.0)), text_input("", value).on_input(f).style(style::location_input).padding([5, 8]).size(px(14.0))].spacing(10).align_y(Alignment::Center)
    };
    let is_volume = p.ask.server.starts_with("volume:");
    let heading = if is_volume {
        "Unlock drive".to_string()
    } else {
        format!("Connect to {}", p.ask.server)
    };
    let mut body = column![text(heading).size(px(18.0)), text(p.ask.message.clone()).size(px(13.0)).style(style::muted)].spacing(12);
    if p.ask.anonymous_ok {
        body = body.push(
            column![
                radio("Connect anonymously", true, Some(p.anonymous), |v| Message::Net(Net::PasswordAnonymous(v))).size(px(15.0)).text_size(px(13.0)),
                radio("Connect as user:", false, Some(p.anonymous), |v| Message::Net(Net::PasswordAnonymous(v))).size(px(15.0)).text_size(px(13.0)),
            ]
            .spacing(6),
        );
    }
    if !p.anonymous {
        if p.ask.need_user {
            body = body.push(field("Username", &p.user, |v| Message::Net(Net::PasswordUser(v))));
        }
        if p.ask.need_domain {
            body = body.push(field("Domain", &p.domain, |v| Message::Net(Net::PasswordDomain(v))));
        }
        body = body.push(
            row![
                text("Password").size(px(13.0)).width(px(100.0)),
                text_input("", &p.password)
                    .id(crate::net::PASSWORD_ID)
                    .secure(true)
                    .on_input(|v| Message::Net(Net::PasswordText(v)))
                    .on_submit(Message::Net(Net::PasswordAnswer(true)))
                    .style(style::location_input)
                    .padding([5, 8])
                    .size(px(14.0)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
        let session = crate::gvfs::passwords::available();
        let until_logout: Element<'_, Message> = if session {
            radio("Remember password until you log out", true, Some(p.remember), |v| Message::Net(Net::PasswordRemember(v))).size(px(15.0)).text_size(px(13.0)).into()
        } else {
            text("\u{25cb}  Remember password until you log out (this session has no private runtime folder)").size(px(13.0)).style(style::muted).into()
        };
        body = body.push(
            column![
                radio("Don\u{2019}t remember password", false, Some(p.remember), |v| Message::Net(Net::PasswordRemember(v))).size(px(15.0)).text_size(px(13.0)),
                until_logout,
                text("\u{25cb}  Remember forever \u{2014} needs the login keyring, which isn\u{2019}t built yet").size(px(13.0)).style(style::muted),
            ]
            .spacing(6),
        );
    }
    let confirm_label = if is_volume { "Unlock" } else { "Connect" };
    body = body.push(row![space().width(Length::Fill), secondary("Cancel", Message::Net(Net::PasswordAnswer(false))), primary(confirm_label, Message::Net(Net::PasswordAnswer(true)))].spacing(10));
    Some(modal(body.into(), 500.0))
}

/// A mount's question: a server's unknown key, a drive in use.
pub fn question(s: &Files) -> Option<Element<'_, Message>> {
    let q = s.question.as_ref()?;
    let (title, rest) = q.message.split_once('\n').unwrap_or((q.message.as_str(), ""));
    let mut buttons = row![space().width(Length::Fill)].spacing(10);
    for (i, choice) in q.choices.iter().enumerate() {
        let msg = Message::Net(Net::Choose(Some(i as i32)));
        buttons = buttons.push(if i == 0 { primary(choice, msg) } else { secondary(choice, msg) });
    }
    if q.choices.is_empty() {
        buttons = buttons.push(primary("Close", Message::Net(Net::Choose(None))));
    }
    let body = column![text(title.to_string()).size(px(18.0)), text(rest.trim().to_string()).size(px(13.0)).style(style::muted), buttons].spacing(14);
    Some(modal(body.into(), 520.0))
}

/// Old Nautilus's "Connect to Server", with one form for every kind of
/// server: a field a kind doesn't use is grayed out and says why.
pub fn connect(s: &Files) -> Option<Element<'_, Message>> {
    let f = s.connect.as_ref()?;
    let service = f.service;
    let label = |words: &'static str| text(words).size(px(13.0)).width(px(110.0));
    let input = |hint: &'static str, value: &str, which: Field| {
        text_input(hint, value).on_input(move |v| Message::Net(Net::ConnectField(which, v))).on_submit(Message::Net(Net::ConnectSubmit)).style(style::location_input).padding([5, 8]).size(px(14.0))
    };
    let off = |why: &'static str| text_input(why, "").style(style::input_off).padding([5, 8]).size(px(14.0));
    // What was typed for another kind is kept, not shown, while it's off.
    let maybe = |no: Option<&'static str>, hint: &'static str, value: &str, which: Field| match no {
        Some(why) => off(why),
        None => input(hint, value, which),
    };
    let version: Element<'_, Message> = match service.no_version() {
        Some(why) => off(why).into(),
        None => pick_list(crate::nfs::Version::ALL, Some(f.nfs_version), |v| Message::Net(Net::ConnectVersion(v))).text_size(px(13.0)).padding([5, 8]).into(),
    };
    let webdav = service == Service::WebDav;
    let secure = checkbox(webdav && !f.plain)
        .label(if webdav { "Secure connection (HTTPS)" } else { "Secure connection (HTTPS): only for WebDAV" })
        .on_toggle_maybe(webdav.then_some(|v| Message::Net(Net::ConnectSecure(v))))
        .style(move |t: &iced::Theme, status| {
            let usual = iced::widget::checkbox::primary(t, status);
            let faint = style::mix(style::c(style::colours().muted), style::c(style::colours().surface), 0.35);
            iced::widget::checkbox::Style { text_color: if webdav { usual.text_color } else { Some(faint) }, ..usual }
        })
        .size(16)
        .text_size(px(13.0));
    let browse = button(text("Browse\u{2026}").size(px(13.0))).padding([5, 12]).style(style::crumb(false)).on_press(Message::Net(Net::ConnectBrowse));
    let field = |words: &'static str, what: Element<'static, Message>| row![label(words), what].spacing(10).align_y(Alignment::Center);
    let user_hint = if service == Service::Ftp { "Leave empty for a public server" } else { "" };
    let mut body = column![
        text("Connect to Server").size(px(18.0)),
        field("Service type", pick_list(Service::ALL, Some(service), |v| Message::Net(Net::ConnectService(v))).text_size(px(13.0)).padding([4, 8]).width(px(185.0)).into()),
        field("Server", input("nas.local", &f.server, Field::Server).id(crate::net::CONNECT_SERVER_ID).into()),
        field("Remote folder", input(service.remote_hint(), &f.remote, Field::Remote).into()),
        row![label("Mount at"), input("A folder on this computer", &f.mount_at, Field::MountAt), browse].spacing(10).align_y(Alignment::Center),
        field("User name", maybe(service.no_user(), user_hint, &f.user, Field::User).into()),
        text("Options").size(px(13.0)).style(style::heading),
        field("Domain", maybe(service.no_domain(), "", &f.domain, Field::Domain).into()),
        field("Port", maybe(service.no_port(), "", &f.port, Field::Port).into()),
        row![label("NFS version"), version].spacing(10).align_y(Alignment::Center),
        secure,
    ]
    .spacing(10);
    if let Some(why) = &f.error {
        body = body.push(text(why.clone()).size(px(13.0)).style(iced::widget::text::danger));
    }
    // Old Nautilus's "Add bookmark": the share is in the side pane and the
    // Bookmarks menu from then on, and connects again from there.
    body = body.push(checkbox(f.bookmark).label("Add bookmark").on_toggle(|v| Message::Net(Net::ConnectBookmark(v))).size(16).text_size(px(13.0)));
    if f.bookmark {
        body = body.push(field("Bookmark name", input("", &f.bookmark_name, Field::BookmarkName).into()));
    }
    body = body.push(row![space().width(Length::Fill), secondary("Cancel", Message::Net(Net::ConnectCancel)), primary("Connect", Message::Net(Net::ConnectSubmit))].spacing(10));
    // In a small window, the form scrolls.
    let room = (s.height - 110.0).max(200.0);
    Some(modal(container(scrollable(container(body).padding(iced::Padding { right: 12.0, ..Default::default() }))).max_height(room).into(), 520.0))
}

/// Edit Bookmarks (Ctrl+B): the list on the left, the chosen one's name and
/// location on the right, Remove and moving up or down. Every change is
/// saved at once and can be undone.
pub fn bookmarks(s: &Files) -> Option<Element<'_, Message>> {
    use crate::bookmarks::{EDIT_NAME_ID, Mark};
    let ed = s.marks.as_ref()?;
    let mut list = column![].spacing(1);
    for (i, b) in ed.list.iter().enumerate() {
        let chosen = ed.chosen == Some(i);
        let icon = if b.is_remote() { "folder-remote" } else { "folder" };
        let line = container(row![s.icons.view(&[icon.to_string()], 18.0), text(b.name()).size(px(13.0))].spacing(8).align_y(Alignment::Center))
            .padding([5, 10])
            .width(Length::Fill)
            .style(style::item(chosen));
        list = list.push(mouse_area(line).on_press(Message::Mark(Mark::Pick(i))));
    }
    if ed.list.is_empty() {
        list = list.push(container(text("No bookmarks yet. Press Ctrl+D in a folder to add one.").size(px(13.0)).style(style::muted)).padding(10));
    }
    let any = ed.chosen.is_some();
    let small = |label: &'static str, msg: Message, on: bool| {
        let b = button(text(label).size(px(13.0))).padding([5, 12]).style(style::crumb(false));
        if on { b.on_press(msg) } else { b }
    };
    let first = ed.chosen == Some(0);
    let last = ed.chosen.is_some_and(|i| i + 1 >= ed.list.len());
    let field = |label: &'static str, value: &str, id: Option<&'static str>, on: fn(String) -> Message| {
        let mut input = text_input("", value).on_input(on).on_submit(Message::Mark(Mark::Commit)).style(style::location_input).padding([5, 8]).size(px(14.0));
        if let Some(id) = id {
            input = input.id(id);
        }
        column![text(label).size(px(13.0)), input].spacing(4)
    };
    let detail = if any {
        column![
            field("Name", &ed.name, Some(EDIT_NAME_ID), |v| Message::Mark(Mark::Name(v))),
            field("Location", &ed.location, None, |v| Message::Mark(Mark::Location(v))),
            text("Press Enter to keep a change.").size(px(12.0)).style(style::muted),
        ]
        .spacing(12)
    } else {
        column![text("Choose a bookmark to change it.").size(px(13.0)).style(style::muted)]
    };
    let body = column![
        text("Edit Bookmarks").size(px(18.0)),
        row![
            container(scrollable(list)).width(260).height(300).style(style::view_area),
            column![detail, space().height(Length::Fill), row![small("Up", Message::Mark(Mark::Move(true)), any && !first), small("Down", Message::Mark(Mark::Move(false)), any && !last), small("Remove", Message::Mark(Mark::Remove), any)].spacing(8)]
                .spacing(12)
                .width(Length::Fill)
                .height(300),
        ]
        .spacing(16),
        row![text("Bookmarks are shared with the file dialogs. Ctrl+Z undoes a change.").size(px(12.0)).style(style::muted), space().width(Length::Fill), primary("Close", Message::Mark(Mark::Close))].spacing(10).align_y(Alignment::Center),
    ]
    .spacing(14);
    Some(modal(body.into(), 640.0))
}

/// "Open with Other Application": every app, a filter, and "remember".
pub fn open_with(s: &Files) -> Option<Element<'_, Message>> {
    let c = s.open_with.as_ref()?;
    let what = s.mime.describe(&c.mime);
    let name = match c.paths.as_slice() {
        [one] => format!("\u{201c}{}\u{201d}", one.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
        many => format!("{} items", many.len()),
    };
    let mut list = column![].spacing(1);
    for app in c.shown() {
        let chosen = c.chosen.as_deref() == Some(app.id.as_str());
        let line = container(row![s.icons.view(&app.icon, 22.0), text(app.name.clone()).size(px(13.0))].spacing(10).align_y(Alignment::Center))
            .padding([5, 10])
            .width(Length::Fill)
            .style(style::item(chosen));
        list = list.push(mouse_area(line).on_press(Message::Act(Action::OpenWithPick(app.id.clone()))).on_double_click(Message::Act(Action::OpenWithChosen)));
    }
    let open = button(text("Open").size(px(14.0))).padding([7, 16]).style(style::crumb(true));
    let open = if c.chosen.is_some() { open.on_press(Message::Act(Action::OpenWithChosen)) } else { open };
    let body = column![
        text("Open with Other Application").size(px(18.0)),
        text(format!("Choose an app to open {name}")).size(px(13.0)).style(style::muted),
        text_input("Type to find an app", &c.filter).id(crate::actions::OPEN_WITH_ID).on_input(|v| Message::Act(Action::OpenWithFilter(v))).style(style::location_input).padding([5, 8]).size(px(14.0)),
        container(scrollable(list)).height(300).style(style::view_area),
        checkbox(c.remember).label(format!("Remember this application for \u{201c}{what}\u{201d} files")).on_toggle(|v| Message::Act(Action::OpenWithRemember(v))).size(16).text_size(px(13.0)),
        row![space().width(Length::Fill), secondary("Cancel", Message::Act(Action::OpenWithCancel)), open].spacing(10),
    ]
    .spacing(12);
    Some(modal(body.into(), 520.0))
}

/// Copies and moves still going after half a second, with Cancel.
pub fn progress(s: &Files) -> Option<Element<'_, Message>> {
    let slow: Vec<_> = s.running.iter().filter(|r| r.started.elapsed().as_millis() >= 500).collect();
    if slow.is_empty() {
        return None;
    }
    let mut list = column![text("File Operations").size(px(13.0)).style(style::heading)].spacing(10);
    for r in slow {
        let fraction = if r.total > 0 { r.done as f32 / r.total as f32 } else { 0.0 };
        let detail = if r.total > 1000 { format!("{} of {}", folder::size_text(r.done), folder::size_text(r.total)) } else { String::new() };
        list = list.push(
            column![
                row![text(r.title.clone()).size(px(13.0)).width(Length::Fill), button(text("Cancel").size(px(12.0))).padding([3, 10]).style(style::crumb(false)).on_press(Message::Act(Action::CancelOp(r.id)))]
                    .align_y(Alignment::Center),
                progress_bar(0.0..=1.0, fraction).girth(6),
                text(format!("{} {detail}", r.now)).size(px(11.0)).style(style::muted),
            ]
            .spacing(4),
        );
    }
    let panel = container(list).width(340).padding(12).style(style::menu);
    Some(column![space().height(Length::Fill), row![space().width(Length::Fill), panel].padding(14)].into())
}

/// While dragging (non-Wayland fallback): what's being dragged, and what a drop
/// would do, by the pointer. On Wayland the compositor draws the drag card.
pub fn drag_label(s: &Files) -> Option<Element<'_, Message>> {
    if s.incoming || crate::crossdrag::attached() {
        return None;
    }
    let d = s.dragging()?;
    let what = match d.paths.as_slice() {
        [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        many => format!("{} items", many.len()),
    };
    let into = s.drop_target().map(|t| crate::view::folder_name(&t)).unwrap_or_else(|| "nowhere".into());
    let verb = if s.modifiers.alt() { "Drop on" } else if s.modifiers.control() { "Copy to" } else { "Move to" };
    let label = container(text(format!("{what} \u{2192} {verb} {into}")).size(px(12.0))).padding([4, 10]).style(style::menu);
    Some(column![space().height(s.cursor.y + 18.0), row![space().width(s.cursor.x + 14.0), label]].into())
}

/// Alt-drop's question: Move Here, Copy Here, Link Here, Cancel.
pub fn drop_menu(s: &Files) -> Option<Element<'_, Message>> {
    use crate::dnd::{Choice, Dnd};
    let ask = s.drop_ask.as_ref()?;
    let item = |label: &'static str, c: Option<Choice>| menus::Item {
        label: label.into(),
        shortcut: "",
        message: Message::Dnd(Dnd::Choose(c)),
        check: None,
        enabled: true,
        rule_before: c.is_none(),
        submenu: Vec::new(),
    };
    let items = vec![item("Move Here", Some(Choice::Move)), item("Copy Here", Some(Choice::Copy)), item("Link Here", Some(Choice::Link)), item("Cancel", None)];
    let x = ask.at.x.min(s.width - 270.0).max(0.0);
    let y = ask.at.y.min(s.height - 150.0).max(0.0);
    let closer = mouse_area(space().width(Length::Fill).height(Length::Fill)).on_press(Message::Dnd(Dnd::Choose(None)));
    Some(
        stack![
            closer,
            column![
                space().height(y),
                row![
                    space().width(x),
                    container(menu_list(items)).id(iced::widget::Id::new("strider-place-menu"))
                ]
            ]
        ]
        .into(),
    )
}

/// Properties of a drive or share: what and where it is, and how full.
pub fn place_properties(s: &Files) -> Option<Element<'_, Message>> {
    let p = s.place_props.as_ref()?;
    let mut facts = column![fact("Type", p.kind.clone()), fact(if p.network { "Address" } else { "Location" }, p.location.clone())].spacing(12);
    if let Some(dev) = &p.device {
        facts = facts.push(fact("Device", dev.clone()));
    }
    if let Some(drive) = &p.drive {
        facts = facts.push(fact("Drive", drive.clone()));
    }
    let room: Element<'_, Message> = match (&p.fs, &p.target) {
        (Some(fs), _) if fs.error.is_none() && fs.size > 0 => {
            if !fs.kind.is_empty() {
                facts = facts.push(fact("File system", if fs.readonly { format!("{} (read-only)", fs.kind) } else { fs.kind.clone() }));
            }
            let share = fs.used as f32 / fs.size as f32;
            column![
                progress_bar(0.0..=1.0, share).girth(14),
                row![
                    text(format!("Used: {}", folder::size_text(fs.used))).size(px(13.0)).width(Length::Fill),
                    text(format!("Free: {}", folder::size_text(fs.free))).size(px(13.0)).width(Length::Fill),
                    text(format!("Total: {}", folder::size_text(fs.size))).size(px(13.0)),
                ],
            ]
            .spacing(8)
            .into()
        }
        (Some(fs), _) => text(match &fs.error {
            Some(why) => format!("How full it is can\u{2019}t be read: {why}"),
            None => "It doesn\u{2019}t say how big it is.".to_string(),
        })
        .size(px(13.0))
        .style(style::muted)
        .into(),
        (None, Some(_)) => text("Reading how full it is\u{2026}").size(px(13.0)).style(style::muted).into(),
        (None, None) if p.network => text("Open one of its shares to see how much space it has.").size(px(13.0)).style(style::muted).into(),
        (None, None) => text("Open it to see how much space it has.").size(px(13.0)).style(style::muted).into(),
    };
    let mut buttons = row![space().width(Length::Fill)].spacing(10);
    if let (Some(key), true) = (&p.key, p.can_eject) {
        let verb = if p.network { "Disconnect" } else { "Eject" };
        buttons = buttons.push(secondary(verb, Message::Pick(Box::new(Message::Net(Net::Eject(key.clone()))))));
    }
    buttons = buttons.push(secondary("Open", Message::Pick(Box::new(Message::Go(p.open.clone())))));
    buttons = buttons.push(primary("Close", Message::Net(Net::ClosePlaceProps)));
    let body = column![
        row![s.icons.view(&p.icon, 64.0), column![text(p.name.clone()).size(px(18.0)), text(if p.mounted { "Connected" } else { "Not connected" }).size(px(13.0)).style(style::muted)].spacing(4)]
            .spacing(14)
            .align_y(Alignment::Center),
        facts,
        text("Space").size(px(13.0)).style(style::heading),
        room,
        buttons,
    ]
    .spacing(14);
    Some(modal(body.into(), 520.0))
}

/// Compress…: the archive's name and kind.
pub fn compress(s: &Files) -> Option<Element<'_, Message>> {
    use crate::archive::{COMPRESS_ID, Format};
    let f = s.compress.as_ref()?;
    let what = match f.sources.as_slice() {
        [one] => format!("\u{201c}{}\u{201d}", one.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
        many => format!("{} items", many.len()),
    };
    let mut body = column![
        text("Compress").size(px(18.0)),
        text(format!("Make an archive of {what} in this folder.")).size(px(13.0)).style(style::muted),
        row![
            text("Name").size(px(13.0)).width(px(80.0)),
            text_input("Archive", &f.name).id(COMPRESS_ID).on_input(|v| Message::Act(Action::CompressName(v))).on_submit(Message::Act(Action::CompressCreate)).style(style::location_input).padding([5, 8]).size(px(14.0)),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        row![text("Kind").size(px(13.0)).width(px(80.0)), pick_list(Format::ALL, Some(f.format), |v| Message::Act(Action::CompressFormat(v))).text_size(px(13.0)).padding([4, 8])]
            .spacing(10)
            .align_y(Alignment::Center),
    ]
    .spacing(12);
    if let Some(why) = &f.error {
        body = body.push(text(why.clone()).size(px(13.0)).style(style::muted));
    }
    body = body.push(row![space().width(Length::Fill), secondary("Cancel", Message::Act(Action::CompressCancel)), primary("Create", Message::Act(Action::CompressCreate))].spacing(10));
    Some(modal(body.into(), 480.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn delete_confirmation_reports_item_count() {
        let (title1, detail1, _) = confirm_text(&Confirm::Delete(vec![PathBuf::from("/tmp/a.txt")]));
        assert!(title1.contains("a.txt"), "{title1}");
        assert!(detail1.contains("1 item"), "{detail1}");

        let (title3, detail3, _) = confirm_text(&Confirm::Delete(vec![
            PathBuf::from("/tmp/a.txt"),
            PathBuf::from("/tmp/b.txt"),
            PathBuf::from("/tmp/c.txt"),
        ]));
        assert!(title3.contains("3 items"), "{title3}");
        assert!(detail3.contains("3 items"), "{detail3}");
    }
}
