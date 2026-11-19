//! Everything that floats over the window: the right-click menu, the
//! "delete for good?" question, the "name already taken" dialog, Properties,
//! and the panel showing copies and moves in progress.

use iced::widget::{button, checkbox, column, container, mouse_area, progress_bar, row, space, stack, text, text_input};
use iced::{Alignment, Element, Length};

use crate::actions::{Action, Confirm};
use crate::folder;
use crate::ops::Answer;
use crate::{Files, Message, menus, style};

fn menu_list(items: Vec<menus::Item>) -> Element<'static, Message> {
    let mut list = column![].spacing(1);
    for it in items {
        if it.rule_before {
            list = list.push(container(container(space()).height(1).width(Length::Fill).style(style::rule)).padding([4, 6]));
        }
        let mark = if it.check == Some(true) { "\u{2713}" } else { "" };
        let label = if it.enabled { text(it.label).size(14) } else { text(it.label).size(14).style(style::muted) };
        let line = row![text(mark).size(14).width(18), label.width(Length::Fill), text(it.shortcut).size(12).style(style::muted)]
            .spacing(6)
            .align_y(Alignment::Center);
        let msg = if it.enabled { it.message } else { Message::Act(Action::CloseContext) };
        list = list.push(button(line).width(Length::Fill).padding([6, 10]).style(style::menu_item(it.enabled)).on_press(Message::Pick(Box::new(msg))));
    }
    container(list).width(260).padding(6).style(style::menu).into()
}

/// The right-click menu, where the pointer was, kept inside the window.
pub fn context_menu(s: &Files) -> Option<Element<'_, Message>> {
    let (item, at) = s.context?;
    let items = menus::context(s, item.is_some());
    let height = items.len() as f32 * 31.0 + items.iter().filter(|i| i.rule_before).count() as f32 * 9.0 + 12.0;
    let x = at.x.min(s.width - 270.0).max(0.0);
    let y = at.y.min(s.height - height - 8.0).max(0.0);
    let closer = mouse_area(space().width(Length::Fill).height(Length::Fill))
        .on_press(Message::Act(Action::CloseContext))
        .on_right_press(Message::Act(Action::CloseContext));
    Some(stack![closer, column![space().height(y), row![space().width(x), menu_list(items)]]].into())
}

fn primary<'a>(label: &'a str, msg: Message) -> Element<'a, Message> {
    button(text(label).size(14)).padding([7, 16]).style(style::crumb(true)).on_press(msg).into()
}

fn secondary<'a>(label: &'a str, msg: Message) -> Element<'a, Message> {
    button(text(label).size(14)).padding([7, 16]).style(style::crumb(false)).on_press(msg).into()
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

pub fn confirm(s: &Files) -> Option<Element<'_, Message>> {
    let (title, detail, yes) = match s.confirm.as_ref()? {
        Confirm::Delete(paths) => (
            format!("Delete {} permanently?", names(paths)),
            "Items deleted permanently don\u{2019}t go to the Trash, and this can\u{2019}t be undone.".to_string(),
            "Delete",
        ),
        Confirm::EmptyTrash(items) => (
            "Empty all items from the Trash?".to_string(),
            format!("{} will be deleted permanently. This can\u{2019}t be undone.", if items.len() == 1 { "1 item".into() } else { format!("All {} items", items.len()) }),
            "Empty Trash",
        ),
    };
    let body = column![
        text(title).size(18),
        text(detail).size(14).style(style::muted),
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
    let icon = if path.is_dir() { s.icons.folder(40.0) } else { s.icons.view(&s.mime.icon_names(&s.mime.guess(&path.to_string_lossy(), false)), 40.0) };
    row![icon, column![text(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).size(14), text(format!("{size} \u{b7} modified {when}")).size(12).style(style::muted)].spacing(2)]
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
        text(format!("A {what} named \u{201c}{name}\u{201d} is already here")).size(18),
        text(if c.both_folders { "Merging puts the items you're copying into the folder that's here." } else { "Replacing moves the one that's here to the Trash." }).size(13).style(style::muted),
        row![text("Here now").size(12).style(style::heading).width(90), describe(s, &c.target)].align_y(Alignment::Center),
        row![text("Incoming").size(12).style(style::heading).width(90), describe(s, &c.source)].align_y(Alignment::Center),
        row![
            text("Rename to").size(13).width(90),
            text_input("New name", &p.name).on_input(|v| Message::Act(Action::ConflictName(v))).style(style::location_input).padding([5, 8]).size(14),
        ]
        .align_y(Alignment::Center),
        checkbox(p.all).label("Do this for every name that\u{2019}s taken").on_toggle(|v| Message::Act(Action::ConflictAll(v))).size(16).text_size(13),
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
    let fact = |label: &'static str, value: String| row![text(label).size(13).style(style::muted).width(120), text(value).size(13)].spacing(10);
    let icon = if is_dir { s.icons.folder(64.0) } else { s.icons.view(&s.mime.icon_names(&mime), 64.0) };
    let name = p.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    let tabs = row![
        container(text("Basic").size(13)).padding([5, 12]).style(style::tab(true)),
        container(text("Permissions").size(13).style(style::muted)).padding([5, 12]).style(style::tab(false)),
        container(text("Open With").size(13).style(style::muted)).padding([5, 12]).style(style::tab(false)),
        text("Permissions and Open With come with milestone 3.").size(11).style(style::muted),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let body = column![
        tabs,
        row![icon, text(name).size(18)].spacing(14).align_y(Alignment::Center),
        fact("Type", s.mime.describe(&mime)),
        fact(if is_dir { "Contents" } else { "Size" }, size),
        fact("Location", p.path.parent().map(|d| d.display().to_string()).unwrap_or_default()),
        fact("Volume", crate::actions::mount_point(&p.path)),
        fact("Modified", folder::date_text(meta.as_ref().and_then(|m| m.modified().ok()))),
        fact("Accessed", folder::date_text(meta.as_ref().and_then(|m| m.accessed().ok()))),
        fact("Free space", folder::free_space(&p.path).map(folder::size_text).unwrap_or_default()),
        row![space().width(Length::Fill), primary("Close", Message::Act(Action::CloseProperties))],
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
    let mut list = column![text("File Operations").size(13).style(style::heading)].spacing(10);
    for r in slow {
        let fraction = if r.total > 0 { r.done as f32 / r.total as f32 } else { 0.0 };
        let detail = if r.total > 1000 { format!("{} of {}", folder::size_text(r.done), folder::size_text(r.total)) } else { String::new() };
        list = list.push(
            column![
                row![text(r.title.clone()).size(13).width(Length::Fill), button(text("Cancel").size(12)).padding([3, 10]).style(style::crumb(false)).on_press(Message::Act(Action::CancelOp(r.id)))]
                    .align_y(Alignment::Center),
                progress_bar(0.0..=1.0, fraction).girth(6),
                text(format!("{} {detail}", r.now)).size(11).style(style::muted),
            ]
            .spacing(4),
        );
    }
    let panel = container(list).width(340).padding(12).style(style::menu);
    Some(column![space().height(Length::Fill), row![space().width(Length::Fill), panel].padding(14)].into())
}

/// While dragging: what's being dragged, and what a drop would do, by the
/// pointer.
pub fn drag_label(s: &Files) -> Option<Element<'_, Message>> {
    let d = s.dragging()?;
    let what = match d.paths.as_slice() {
        [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        many => format!("{} items", many.len()),
    };
    let into = s.drop_target().map(|t| crate::view::folder_name(&t)).unwrap_or_else(|| "nowhere".into());
    let verb = if s.modifiers.alt() { "Drop on" } else if s.modifiers.control() { "Copy to" } else { "Move to" };
    let label = container(text(format!("{what} \u{2192} {verb} {into}")).size(12)).padding([4, 10]).style(style::menu);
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
    };
    let items = vec![item("Move Here", Some(Choice::Move)), item("Copy Here", Some(Choice::Copy)), item("Link Here", Some(Choice::Link)), item("Cancel", None)];
    let x = ask.at.x.min(s.width - 270.0).max(0.0);
    let y = ask.at.y.min(s.height - 150.0).max(0.0);
    let closer = mouse_area(space().width(Length::Fill).height(Length::Fill)).on_press(Message::Dnd(Dnd::Choose(None)));
    Some(stack![closer, column![space().height(y), row![space().width(x), menu_list(items)]]].into())
}
