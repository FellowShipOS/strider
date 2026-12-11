//! Drawing the browser window, top to bottom as old Nautilus laid it out:
//! menu bar, toolbar, location bar, side pane and view, status bar.

use fellowship_theme::fonts::px;
use std::path::{Path, PathBuf};

use fellowship_focus::{button, text_input};
use iced::widget::{column, container, mouse_area, pick_list, row, scrollable, space, stack, text};
use iced::{Alignment, Element, Length};

use crate::folder::{self, Entry, SortKey};
use crate::prefs::{ViewKind, ZOOMS};
use crate::actions::{Action, RENAME_ID};
use crate::dnd::{Dnd, Spot};
use crate::net::Net;
use crate::{Files, LOCATION_ID, MenuId, Message, VIEW_ID, dialogs, icons, menus, places, style};

const MENU_BAR_HEIGHT: f32 = 32.0;

pub fn cell_width(zoom: usize) -> f32 {
    (ZOOMS[zoom].1 + 60.0).max(110.0)
}

/// Every item has a fixed height, so the view can draw only what's in sight
/// and still know how tall the whole folder is.
pub const GRID_PAD: f32 = 12.0;
pub const GRID_GAP: f32 = 6.0;
pub const BOTTOM_PAD: f32 = 32.0;
const LIST_GUTTER: f32 = 12.0;
const NAME_LINE: f32 = 17.0;
const CAPTION_LINE: f32 = 15.0;

pub fn cell_height(zoom: usize) -> f32 {
    let captions = (zoom >= 4) as u8 as f32 + (zoom >= 5) as u8 as f32;
    12.0 + ZOOMS[zoom].1 + 4.0 + 3.0 * NAME_LINE + captions * (CAPTION_LINE + 4.0)
}

pub fn list_row_height(zoom: usize) -> f32 {
    ZOOMS[zoom].2.max(18.0) + 10.0
}

/// Where item `i` sits in the scrolled view: its top and its height.
pub fn item_span(s: &Files, i: usize) -> (f32, f32) {
    match s.folder.view {
        ViewKind::Icons => {
            let step = cell_height(s.folder.zoom) + GRID_GAP;
            (GRID_PAD + (i / s.columns()) as f32 * step, cell_height(s.folder.zoom))
        }
        ViewKind::List => {
            let h = list_row_height(s.folder.zoom);
            (i as f32 * h, h)
        }
    }
}

/// The items drawn now, by index: the rows in sight and one either side.
pub fn items_in_sight(s: &Files) -> std::ops::Range<usize> {
    match s.folder.view {
        ViewKind::Icons => {
            let cols = s.columns();
            let rows = s.visible.len().div_ceil(cols);
            let r = rows_in_sight(s, rows, GRID_PAD, cell_height(s.folder.zoom) + GRID_GAP);
            (r.start * cols).min(s.visible.len())..(r.end * cols).min(s.visible.len())
        }
        ViewKind::List => rows_in_sight(s, s.visible.len(), 0.0, list_row_height(s.folder.zoom)),
    }
}

/// The rows to draw: those in sight, and one either side.
fn rows_in_sight(s: &Files, rows: usize, top: f32, step: f32) -> std::ops::Range<usize> {
    let first = ((s.scroll_y - top) / step).floor().max(0.0) as usize;
    let last = ((s.scroll_y + s.viewport_h - top) / step).ceil().max(0.0) as usize + 1;
    first.saturating_sub(1).min(rows)..last.min(rows)
}

/// A folder as a window title or crumb: "chris", "File System", "Trash".
pub fn folder_name(dir: &Path) -> String {
    if places::is_uri(dir) {
        return places::uri_label(&dir.to_string_lossy());
    }
    if places::gvfs_root(dir).as_deref() == Some(dir) {
        return places::gvfs_label(&dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    }
    if dir == Path::new("/") {
        return "File System".into();
    }
    if dir == places::trash_files() {
        return "Trash".into();
    }
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string())
}

/// In the icon view, a picture shows itself once its thumbnail is ready and
/// current; until then, or if it can't be read, it shows its type icon.
fn picture_or_icon<'a>(s: &Files, e: &Entry, size: f32) -> Element<'a, Message> {
    if let Some(crate::Thumb::Ready { mtime, handle, .. }) = s.thumbs.get(&e.path) {
        if *mtime == folder::secs(e.modified) {
            return container(iced::widget::image(handle.clone()).width(size).height(size).content_fit(iced::ContentFit::Contain))
                .width(size)
                .height(size)
                .center(size)
                .into();
        }
    }
    entry_icon(s, e, size)
}

/// An item's icon: the one Fellowship folder for every folder, the icon
/// theme's for files.
fn entry_icon<'a>(s: &Files, e: &Entry, size: f32) -> Element<'a, Message> {
    if !e.icon.is_empty() {
        return s.icons.view(&e.icon, size);
    }
    if e.is_dir {
        s.icons.folder(size)
    } else {
        s.icons.view_mime(&s.mime.icon_names(&e.mime), size)
    }
}

fn menu_bar(s: &Files) -> Element<'_, Message> {
    let mut bar = row![].spacing(0).align_y(Alignment::Center);
    for (id, label) in menus::TITLES {
        let open = s.menu == Some(id);
        let title = button(text(label).size(px(14.0)))
            .padding([5, 12])
            .width(menus::title_width(label))
            .style(style::bar_button(open))
            .on_press(Message::Menu(Some(id)));
        bar = bar.push(mouse_area(title).on_enter(Message::MenuHover(id)));
    }
    container(bar).padding([0, 6]).height(MENU_BAR_HEIGHT).align_y(Alignment::Center).width(Length::Fill).style(style::chrome).into()
}

fn tool<'a>(icon: &str, label: &'a str, on_press: Option<Message>, looks_enabled: bool) -> Element<'a, Message> {
    let p = style::colours();
    let colour = if looks_enabled { icons::toolbar_gold() } else { p.muted };
    let body = column![icons::line(icon, 22.0, colour), text(label).size(px(12.0))].spacing(3).align_x(Alignment::Center);
    button(body)
        .padding([5, 10])
        .style(style::bar_button(false))
        .on_press_maybe(on_press)
        .into()
}

fn toolbar(s: &Files) -> Element<'_, Message> {
    let sep = || container(space()).width(1).height(36).style(style::rule);
    let has_parent = places::parent(&s.dir).is_some();
    let bar = row![
        tool("back", "Back", (!s.back.is_empty()).then_some(Message::Back), !s.back.is_empty()),
        tool("forward", "Forward", (!s.forward.is_empty()).then_some(Message::Forward), !s.forward.is_empty()),
        tool("up", "Up", has_parent.then_some(Message::Up), has_parent),
        tool("stop", "Stop", s.loading().then_some(Message::Stop), s.loading()),
        tool("reload", "Reload", Some(Message::Reload), true),
        sep(),
        tool("home", "Home", Some(Message::Home), true),
        tool("computer", "Computer", Some(Message::Go(places::COMPUTER.into())), true),
        sep(),
        tool("search", "Search", (!s.is_remote()).then_some(Message::Find(crate::search::Find::Open)), s.search.is_some()),
    ]
    .spacing(2)
    .align_y(Alignment::Center);
    container(bar).padding([4, 8]).width(Length::Fill).style(style::chrome).into()
}

/// The folders from home (or the root) down to the one shown.
fn crumbs(dir: &Path) -> Vec<PathBuf> {
    if places::is_uri(dir) {
        // A share's server, then the share: smb://nas.local/ › media.
        let mut chain = vec![dir.to_path_buf()];
        while let Some(up) = places::parent(chain.last().unwrap()) {
            chain.push(up);
        }
        chain.reverse();
        return chain;
    }
    let home = places::home();
    let stop = match places::gvfs_root(dir).filter(|root| dir.starts_with(root)) {
        Some(root) => root,
        None if dir.starts_with(&home) => home,
        None => PathBuf::from("/"),
    };
    let mut chain = vec![];
    let mut at = Some(dir);
    while let Some(d) = at {
        chain.push(d.to_path_buf());
        if d == stop {
            break;
        }
        at = d.parent();
    }
    chain.reverse();
    chain
}

/// Where the location bar was: the search field, how the search is going,
/// and a button to stop searching.
fn search_bar<'a>(s: &'a Files, q: &'a crate::search::Search) -> Element<'a, Message> {
    use crate::search::{Find, SEARCH_ID};
    let field = text_input("Search for a name", &q.query)
        .id(SEARCH_ID)
        .on_input(|v| Message::Find(Find::Edit(v)))
        .on_submit(Message::Find(Find::Run))
        .style(style::location_input)
        .size(px(14.0))
        .padding([5, 8])
        .width(Length::Fill);
    let mut bar = row![text("Search:").size(px(14.0)), field].spacing(8).align_y(Alignment::Center);
    bar = bar.push(text(format!("in {}", folder_name(&q.root))).size(px(13.0)).style(style::muted));
    if let Some(status) = s.search_status() {
        bar = bar.push(text(status).size(px(13.0)).style(style::muted));
    }
    let on = s.prefs.search_filters;
    let label = match q.active_filters() {
        n if on && n > 0 => format!("Sort and filter \u{b7} {n}"),
        _ => "Sort and filter".to_string(),
    };
    bar = bar.push(button(text(label).size(px(13.0))).padding([4, 12]).style(style::crumb(on)).on_press(Message::Find(Find::ToggleRow)));
    bar = bar.push(button(text("Done").size(px(13.0))).padding([4, 12]).style(style::crumb(false)).on_press(Message::Find(Find::Close)));
    let bar = container(bar).padding([6, 10]).width(Length::Fill).style(style::chrome);
    if !on {
        return bar.into();
    }
    // The row under the field: a sort, the filters, and those that wait for
    // file details, shown and saying why.
    use crate::search::{KindFilter, SearchSort, SizeFilter, WhenFilter};
    let later = |label: &'a str| -> Element<'a, Message> {
        iced::widget::tooltip(
            button(text(label).size(px(13.0))).padding([3, 10]).style(style::crumb(false)),
            container(text("Waits for file details, which aren\u{2019}t indexed yet").size(px(12.0))).padding([3, 8]).style(style::menu),
            iced::widget::tooltip::Position::Bottom,
        )
        .into()
    };
    let chips = row![
        pick_list(SearchSort::ALL, Some(q.sort), |v| Message::Find(Find::Sort(v))).text_size(px(13.0)).padding([3, 10]),
        pick_list(KindFilter::ALL, Some(q.kind), |v| Message::Find(Find::Kind(v))).text_size(px(13.0)).padding([3, 10]),
        pick_list(WhenFilter::ALL, Some(q.when), |v| Message::Find(Find::When(v))).text_size(px(13.0)).padding([3, 10]),
        pick_list(SizeFilter::ALL, Some(q.size), |v| Message::Find(Find::Size(v))).text_size(px(13.0)).padding([3, 10]),
        later("Taken"),
        later("Artist"),
        later("Author"),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    column![bar, container(chips).padding(iced::Padding { top: 0.0, right: 10.0, bottom: 8.0, left: 72.0 }).width(Length::Fill).style(style::chrome)].into()
}

fn location_bar(s: &Files) -> Element<'_, Message> {
    if let Some(q) = &s.search {
        return search_bar(s, q);
    }
    let toggle = button(icons::line("location", 18.0, icons::toolbar_gold()))
        .padding(6)
        .style(style::bar_button(s.location.is_some()))
        .on_press(match s.location {
            Some(_) => Message::LocationCancel,
            None => Message::LocationOpen(s.dir.display().to_string()),
        });
    let place: Element<'_, Message> = match &s.location {
        Some(typed) => text_input("Type a folder or file", typed)
            .id(LOCATION_ID)
            .on_input(Message::LocationEdit)
            .on_submit(Message::LocationSubmit)
            .style(style::location_input)
            .size(px(14.0))
            .padding([5, 8])
            .width(Length::Fill)
            .into(),
        None => {
            let chain = crumbs(&s.dir);
            let skip = chain.len().saturating_sub(6);
            let mut bar = row![].spacing(4).align_y(Alignment::Center);
            if skip > 0 {
                bar = bar.push(button(text("…").size(px(14.0))).padding([4, 8]).style(style::crumb(false)).on_press(Message::Go(chain[skip - 1].clone())));
            }
            for (k, dir) in chain.iter().enumerate().skip(skip) {
                let current = k == chain.len() - 1;
                let mut label = row![].spacing(6).align_y(Alignment::Center);
                if k == 0 {
                    label = label.push(s.icons.folder(16.0));
                }
                label = label.push(text(folder_name(dir)).size(px(14.0)));
                bar = bar.push(button(label).padding([4, 10]).style(style::crumb(current)).on_press(Message::Go(dir.clone())));
            }
            scrollable(bar).direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(0).scroller_width(0))).width(Length::Fill).into()
        }
    };
    let f = &s.folder;
    let zoom = row![
        button(icons::line("zoom-out", 18.0, icons::toolbar_gold())).padding(5).style(style::bar_button(false)).on_press_maybe((f.zoom > 0).then_some(Message::ZoomOut)),
        button(text(format!("{}%", ZOOMS[f.zoom].0)).size(px(13.0))).padding([4, 6]).style(style::bar_button(false)).on_press(Message::ZoomNormal),
        button(icons::line("zoom-in", 18.0, icons::toolbar_gold())).padding(5).style(style::bar_button(false)).on_press_maybe((f.zoom + 1 < ZOOMS.len()).then_some(Message::ZoomIn)),
    ]
    .align_y(Alignment::Center);
    let views = row![
        button(icons::line("view-icons", 18.0, icons::toolbar_gold())).padding(5).style(style::bar_button(f.view == ViewKind::Icons)).on_press(Message::SetView(ViewKind::Icons)),
        button(icons::line("view-list", 18.0, icons::toolbar_gold())).padding(5).style(style::bar_button(f.view == ViewKind::List)).on_press(Message::SetView(ViewKind::List)),
    ]
    .spacing(2);
    container(row![toggle, place, zoom, views].spacing(10).align_y(Alignment::Center)).padding([6, 10]).width(Length::Fill).style(style::chrome).into()
}

fn side_pane<'a>(s: &'a Files) -> Element<'a, Message> {
    let item = |p: &'a places::Place, mark: bool| -> Element<'a, Message> {
        let selected = p.path.as_deref() == Some(s.dir.as_path());
        let msg = match (&p.path, p.waiting) {
            (Some(path), None) => Message::Go(path.clone()),
            (_, Some(why)) => Message::Waiting(why),
            _ => Message::Waiting("Not available."),
        };
        let label = if p.waiting.is_some() { text(p.label.clone()).size(px(14.0)).style(style::muted) } else { text(p.label.clone()).size(px(14.0)) };
        let icon = if p.icon == "user-trash" || p.icon == "network-workgroup" || p.icon == "folder-remote" {
            s.icons.view(&[p.icon.to_string(), "folder-remote".into(), "folder".into()], 18.0)
        } else {
            s.icons.folder(18.0)
        };
        let target = p.path.is_some() && (s.dragging().is_some() || s.incoming) && s.over_place == p.path;
        let b = button(row![icon, label].spacing(10).align_y(Alignment::Center))
            .width(Length::Fill)
            .padding([5, 10])
            .style(style::place(selected || target))
            .on_press(msg);
        match (&p.path, p.waiting) {
            (Some(path), None) => mouse_area(container(b).id(Spot::Place(path.clone()).id()))
                .on_enter(Message::Dnd(Dnd::OverPlace(path.clone())))
                .on_exit(Message::Dnd(Dnd::LeftPlace(path.clone())))
                .on_right_press(Message::Act(Action::PlaceMenu(path.clone(), mark)))
                .into(),
            // A bookmark whose folder is gone can still be removed.
            (Some(path), Some(_)) if mark => mouse_area(b).on_right_press(Message::Act(Action::PlaceMenu(path.clone(), mark))).into(),
            _ => b.into(),
        }
    };
    let mut list = column![text("Places").size(px(13.0)).style(style::heading)].spacing(2);
    for p in &s.places.0 {
        list = list.push(item(p, false));
    }
    // Drives, as old Nautilus listed them under the places, with Eject.
    let device = |d: &'a crate::gvfs::Device| -> Element<'a, Message> {
        let selected = d.root.as_deref().is_some_and(|r| s.dir.starts_with(r));
        let label = if d.mounted { text(d.name.clone()).size(px(14.0)) } else { text(d.name.clone()).size(px(14.0)).style(style::muted) };
        let open = button(row![s.icons.view(&d.icon, 18.0), label].spacing(10).align_y(Alignment::Center))
            .width(Length::Fill)
            .padding([5, 10])
            .style(style::place(selected))
            .on_press(Message::Net(Net::OpenDevice(d.key.clone())));
        let props = Message::Net(Net::Properties(crate::placeprops::Of::Device(d.key.clone())));
        let open: Element<'a, Message> = match &d.root {
            Some(root) => mouse_area(container(open).id(Spot::Place(root.clone()).id()))
                .on_enter(Message::Dnd(Dnd::OverPlace(root.clone())))
                .on_exit(Message::Dnd(Dnd::LeftPlace(root.clone())))
                .on_right_press(props)
                .into(),
            None => mouse_area(open).on_right_press(props).into(),
        };
        let mut line = row![open].align_y(Alignment::Center);
        if d.can_eject || d.can_unmount {
            let verb = if d.network { "Disconnect" } else { "Eject" };
            line = line.push(
                iced::widget::tooltip(
                    button(text("\u{23cf}").size(px(14.0))).padding([3, 7]).style(style::bar_button(false)).on_press(Message::Net(Net::Eject(d.key.clone()))),
                    container(text(format!("{verb} \u{201c}{}\u{201d}", d.name)).size(px(12.0))).padding([3, 8]).style(style::menu),
                    iced::widget::tooltip::Position::Bottom,
                ),
            );
        }
        line.into()
    };
    // Bookmarks under the places, before the drives, as old Nautilus had them.
    if !s.places.1.is_empty() {
        list = list.push(container(container(space()).height(1).width(Length::Fill).style(style::rule)).padding([6, 4]));
        for p in &s.places.1 {
            list = list.push(item(p, true));
        }
    }
    let section = |title: &'static str| container(text(title).size(px(13.0)).style(style::heading)).padding(iced::Padding { top: 10.0, ..Default::default() });
    list = list.push(section("Devices"));
    let mut drives = 0;
    for d in s.drives() {
        list = list.push(device(d));
        drives += 1;
    }
    if drives == 0 {
        list = list.push(container(text("No drives plugged in").size(px(12.0)).style(style::muted)).padding([2, 12]));
    }
    list = list.push(section("Network"));
    for d in s.shares() {
        list = list.push(device(d));
    }
    list = list.push(
        button(row![s.icons.view(&["network-server".into(), "folder-remote".into()], 18.0), text("Connect to Server\u{2026}").size(px(14.0))].spacing(10).align_y(Alignment::Center))
            .width(Length::Fill)
            .padding([5, 10])
            .style(style::place(false))
            .on_press(Message::Net(Net::ConnectOpen)),
    );
    container(scrollable(list.padding([10, 8]))).width(px(220.0)).height(Length::Fill).style(style::chrome).into()
}

/// While an item is being renamed, its name is an edit field.
fn rename_field<'a>(s: &Files, e: &Entry) -> Option<Element<'a, Message>> {
    let (path, name) = s.renaming.as_ref()?;
    (path == &e.path).then(|| {
        text_input("", name)
            .id(RENAME_ID)
            .on_input(|v| Message::Act(Action::RenameEdit(v)))
            .on_submit(Message::Act(Action::RenameCommit))
            .style(style::location_input)
            .size(px(13.0))
            .padding([2, 4])
            .into()
    })
}

/// A name cut to fit about `lines` lines of a cell.
fn fit(name: &str, per_line: usize, lines: usize) -> String {
    let max = per_line * lines;
    if name.chars().count() <= max {
        return name.to_string();
    }
    let kept: String = name.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

fn item_count(n: folder::Count) -> String {
    match n {
        folder::Count::Pending => "\u{2026}".into(),
        folder::Count::Items(1) => "1 item".into(),
        folder::Count::Items(n) => format!("{n} items"),
        folder::Count::Unreadable => "unreadable".into(),
        folder::Count::Place => String::new(),
    }
}

fn icon_view(s: &Files) -> Element<'_, Message> {
    let zoom = s.folder.zoom;
    let size = ZOOMS[zoom].1;
    let width = cell_width(zoom);
    let height = cell_height(zoom);
    let step = height + GRID_GAP;
    let per_line = ((width - 12.0) / 7.4) as usize;
    let cols = s.columns();
    let rows = s.visible.len().div_ceil(cols);
    let range = rows_in_sight(s, rows, GRID_PAD, step);
    let mut grid = column![space().height(range.start as f32 * step)];
    for r in range.clone() {
        let mut line = row![].spacing(0);
        for (k, e) in s.visible.iter().enumerate().skip(r * cols).take(cols) {
            let i = k;
            let selected = s.selected.get(i).copied().unwrap_or(false);
            let lifted = s.dragging_paths.contains(&e.path);
            let label: Element<'_, Message> = match rename_field(s, e) {
                Some(field) => field,
                None => {
                    let t = text(fit(&e.name, per_line, 3)).size(px(13.0)).align_x(Alignment::Center).width(Length::Fill);
                    if lifted { t.style(style::muted).into() } else { t.into() }
                }
            };
            let mut cell = column![picture_or_icon(s, e, size), label]
                .spacing(4)
                .align_x(Alignment::Center);
            // More about each item as you zoom in, as old Nautilus did.
            if zoom >= 4 {
                let detail = if e.is_dir { item_count(e.items) } else { folder::size_text(e.size) };
                cell = cell.push(text(detail).size(px(11.0)).style(style::muted).align_x(Alignment::Center).width(Length::Fill));
            }
            if zoom >= 5 {
                cell = cell.push(text(folder::date_text(e.modified)).size(px(11.0)).style(style::muted).align_x(Alignment::Center).width(Length::Fill));
            }
            let target = s.drop_target().as_deref() == Some(e.path.as_path());
            let boxed = container(cell).id(Spot::Item(i).id()).width(width).height(height).padding(6).clip(true).style(move |t: &iced::Theme| {
                if target {
                    style::drop_target(t)
                } else if lifted {
                    style::dragging_item(t)
                } else {
                    style::item(selected)(t)
                }
            });
            line = line.push(
                mouse_area(boxed)
                    .on_press(Message::Select(i))
                    .on_right_press(Message::Act(Action::Context(Some(i))))
                    .on_middle_press(Message::Dnd(Dnd::MiddlePress(i)))
                    .on_enter(Message::Dnd(Dnd::Over(i)))
                    .on_exit(Message::Dnd(Dnd::Left(i))),
            );
        }
        grid = grid.push(container(line).height(step));
    }
    grid = grid.push(space().height(rows.saturating_sub(range.end) as f32 * step + BOTTOM_PAD));
    grid.padding([GRID_PAD, GRID_PAD]).into()
}

fn list_header(s: &Files) -> Element<'_, Message> {
    let heading = |key: SortKey, width: Length| {
        // Best match first: no column is the sort.
        let best = s.prefs.search_filters && s.search.as_ref().is_some_and(|q| q.shown && q.sort == crate::search::SearchSort::BestMatch);
        let mark = if s.folder.sort == key && !best { if s.folder.reverse { "  \u{25b4}" } else { "  \u{25be}" } } else { "" };
        button(text(format!("{}{mark}", key.label())).size(px(13.0))).width(width).padding([5, 8]).style(style::bar_button(false)).on_press(Message::SortBy(key))
    };
    // Searching adds a Location column; it shares the free width with Name.
    let name_w = if s.searching() { Length::FillPortion(3) } else { Length::Fill };
    let mut headings = row![
        heading(SortKey::Name, name_w),
        heading(SortKey::Size, Length::Fixed(px(110.0))),
        heading(SortKey::Type, Length::Fixed(px(210.0))),
    ];
    if s.searching() {
        headings = headings.push(container(text("Location").size(px(13.0))).width(Length::FillPortion(2)).padding([5, 8]));
    }
    container(
        headings
        .push(heading(SortKey::Modified, Length::Fixed(px(220.0))))
        .padding([0, 8]),
    )
    .width(Length::Fill)
    .style(style::chrome)
    .into()
}

fn list_view(s: &Files) -> Element<'_, Message> {
    let size = ZOOMS[s.folder.zoom].2;
    let h = list_row_height(s.folder.zoom);
    let range = rows_in_sight(s, s.visible.len(), 0.0, h);
    let mut rows = column![space().height(range.start as f32 * h)];
    for i in range.clone() {
        let e = &s.visible[i];
        let selected = s.selected.get(i).copied().unwrap_or(false);
        let size_text = if e.is_dir { item_count(e.items) } else { folder::size_text(e.size) };
        let mut line = row![
            row![
                entry_icon(s, e, size),
                rename_field(s, e).unwrap_or_else(|| text(e.name.clone()).size(px(14.0)).into())
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(if s.searching() { Length::FillPortion(3) } else { Length::Fill }),
            text(size_text).size(px(13.0)).width(px(110.0)),
            text(if e.note.is_empty() || s.searching() { s.mime.describe(&e.mime) } else { e.note.clone() }).size(px(13.0)).width(px(210.0)),
        ];
        if s.searching() {
            line = line.push(text(e.note.clone()).size(px(13.0)).width(Length::FillPortion(2)));
        }
        let line = line
        .push(text(folder::date_text(e.modified)).size(px(13.0)).width(px(220.0)))
        .spacing(0)
        .align_y(Alignment::Center);
        let target = s.drop_target().as_deref() == Some(e.path.as_path());
        let lifted = s.dragging_paths.contains(&e.path);
        let boxed = container(line).id(Spot::Item(i).id()).padding([0, 4]).height(h).align_y(Alignment::Center).width(Length::Fill).style(move |t: &iced::Theme| {
            if target {
                style::drop_target(t)
            } else if lifted {
                style::dragging_row(t)
            } else {
                style::row(i, selected)(t)
            }
        });
        rows = rows.push(
            mouse_area(boxed)
                .on_press(Message::Select(i))
                .on_right_press(Message::Act(Action::Context(Some(i))))
                .on_middle_press(Message::Dnd(Dnd::MiddlePress(i)))
                .on_enter(Message::Dnd(Dnd::Over(i)))
                .on_exit(Message::Dnd(Dnd::Left(i))),
        );
    }
    rows.push(space().height(s.visible.len().saturating_sub(range.end) as f32 * h + BOTTOM_PAD))
        .padding(iced::Padding { top: 0.0, right: LIST_GUTTER, bottom: 0.0, left: LIST_GUTTER })
        .into()
}

fn content(s: &Files) -> Element<'_, Message> {
    if let Some(why) = &s.error {
        return container(text(why.clone()).size(px(16.0)).style(style::muted)).center(Length::Fill).style(style::view_area).into();
    }
    let body: Element<'_, Message> = if s.visible.is_empty() {
        let words = if s.searching() {
            if s.search.as_ref().is_some_and(|q| q.running) { "Searching\u{2026}" } else { "Nothing found. Try fewer or shorter words." }
        } else if s.all.is_empty() {
            "This folder is empty."
        } else {
            "Only hidden items are here. View \u{25b8} Show Hidden Files (Ctrl+H) shows them."
        };
        container(text(words).style(style::muted))
            .padding(24)
            .into()
    } else {
        match s.folder.view {
            ViewKind::Icons => icon_view(s),
            ViewKind::List => list_view(s),
        }
    };
    // A click on empty space clears the selection.
    let scroller = scrollable(body)
        .id(VIEW_ID)
        .width(Length::Fill)
        .height(Length::Fill)
        .on_scroll(|v| Message::Scrolled(v.absolute_offset().y, v.bounds().height));
    let mut area = column![];
    if let Some(note) = &s.remote_note {
        // Why this place isn't an ordinary folder, or why part of it is missing.
        area = area.push(container(text(note.clone()).size(px(13.0))).padding([6, 14]).width(Length::Fill).style(style::chrome));
    }
    if s.in_trash() {
        // Old Nautilus's bar across the top of the Trash.
        let empty = button(text("Empty Trash").size(px(13.0))).padding([4, 12]).style(style::crumb(false));
        let empty = if s.all.is_empty() { empty } else { empty.on_press(Message::Act(Action::EmptyTrash)) };
        area = area.push(
            container(row![text("Trash").size(px(14.0)).width(Length::Fill), empty].align_y(Alignment::Center))
                .padding([6, 14])
                .width(Length::Fill)
                .style(style::chrome),
        );
    }
    if s.folder.view == ViewKind::List && !s.visible.is_empty() {
        area = area.push(list_header(s));
    }
    let rect = s.marquee.as_ref().and_then(|m| {
        let layout = s.marquee_layout(m.viewport);
        m.viewport_rect(s.scroll_y, layout.content_height())
    });
    area = area.push(crate::marquee::MarqueeArea::new(
        scroller,
        rect,
        Message::MarqueeStart,
        Message::Act(Action::Context(None)),
    ));
    container(area).width(Length::Fill).height(Length::Fill).style(style::view_area).into()
}

fn status_text(s: &Files) -> String {
    if let Some((notice, _)) = &s.notice {
        return notice.clone();
    }
    let picked: Vec<&Entry> = s.visible.iter().zip(&s.selected).filter(|(_, x)| **x).map(|(e, _)| e).collect();
    match picked.as_slice() {
        [] if s.searching() => s.search_status().unwrap_or_default(),
        [] => {
            let n = s.visible.len();
            let items = if n == 1 { "1 item".to_string() } else { format!("{n} items") };
            match folder::free_space(&s.dir) {
                Some(free) => format!("{items}, Free space: {}", folder::size_text(free)),
                None => items,
            }
        }
        [one] if s.searching() => format!("\u{201c}{}\u{201d} selected (in {})", one.name, one.note),
        [one] if !one.note.is_empty() => format!("\u{201c}{}\u{201d} selected ({})", one.name, one.note),
        [one] if one.is_dir && matches!(one.items, folder::Count::Pending | folder::Count::Place) => format!("\u{201c}{}\u{201d} selected", one.name),
        [one] if one.is_dir => format!("\u{201c}{}\u{201d} selected (containing {})", one.name, item_count(one.items)),
        [one] => format!("\u{201c}{}\u{201d} selected ({})", one.name, folder::size_text(one.size)),
        many => {
            let bytes: u64 = many.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
            format!("{} items selected ({})", many.len(), folder::size_text(bytes))
        }
    }
}

fn dropdown(s: &Files, id: MenuId) -> Element<'_, Message> {
    let mut list = column![].spacing(1);
    for it in menus::items(id, s) {
        if it.rule_before {
            list = list.push(container(container(space()).height(1).width(Length::Fill).style(style::rule)).padding([4, 6]));
        }
        let mark = match it.check {
            Some(true) => "✓",
            _ => "",
        };
        let label = if it.enabled { text(it.label).size(px(14.0)) } else { text(it.label).size(px(14.0)).style(style::muted) };
        let line = row![text(mark).size(px(14.0)).width(18), label.width(Length::Fill), text(it.shortcut).size(px(12.0)).style(style::muted)]
            .spacing(6)
            .align_y(Alignment::Center);
        list = list.push(button(line).width(Length::Fill).padding([6, 10]).style(style::menu_item(it.enabled)).on_press(Message::Pick(Box::new(it.message))));
    }
    let left: f32 = 6.0 + menus::TITLES.iter().take_while(|(m, _)| *m != id).map(|(_, l)| menus::title_width(l)).sum::<f32>();
    column![space().height(MENU_BAR_HEIGHT - 2.0), row![space().width(left), container(list).width(300).padding(6).style(style::menu)]].into()
}

pub fn view(s: &Files) -> Element<'_, Message> {
    let started = std::time::Instant::now();
    let page = page(s);
    tracing::debug!(target: "files::timing", ms = started.elapsed().as_secs_f64() * 1000.0, "view");
    page
}

/// The tabs, once there are two: each a button with the place's name and a
/// close mark; a middle click closes one too.
fn tab_bar(s: &Files) -> Element<'_, Message> {
    use crate::tabs::TabMsg;
    let mut bar = row![].spacing(2);
    for i in 0..s.tab_count() {
        let front = i == s.tab;
        let label = row![
            text(s.tab_label(i)).size(px(13.0)).width(Length::Fill),
            button(text("\u{00d7}").size(px(13.0))).padding([0, 6]).style(style::crumb(false)).on_press(Message::Tab(TabMsg::Close(i))),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        let tab = button(label).padding([4, 10]).width(Length::Fill).style(style::crumb(front)).on_press(Message::Tab(TabMsg::Switch(i)));
        bar = bar.push(mouse_area(tab).on_middle_press(Message::Tab(TabMsg::Close(i))));
    }
    container(bar).padding([4, 6]).width(Length::Fill).style(style::chrome).into()
}

fn page(s: &Files) -> Element<'_, Message> {
    let mut body = row![];
    if s.prefs.side_pane {
        body = body.push(side_pane(s));
        body = body.push(container(space()).width(1).height(Length::Fill).style(style::rule));
    }
    if s.tab_count() > 1 {
        body = body.push(column![tab_bar(s), container(space()).height(1).width(Length::Fill).style(style::rule), content(s)]);
    } else {
        body = body.push(content(s));
    }
    let mut page = column![
        menu_bar(s),
        toolbar(s),
        container(space()).height(1).width(Length::Fill).style(style::rule),
        location_bar(s),
        container(space()).height(1).width(Length::Fill).style(style::rule),
        body.height(Length::Fill),
    ];
    if s.prefs.status_bar || s.notice.is_some() {
        page = page.push(container(text(status_text(s)).size(px(13.0))).padding([5, 12]).width(Length::Fill).style(style::status_bar));
    }
    let mut layers = stack![page];
    if let Some(id) = s.menu {
        // Under the menu bar, a click anywhere closes the menu.
        let closer = column![space().height(MENU_BAR_HEIGHT), mouse_area(space().width(Length::Fill).height(Length::Fill)).on_press(Message::Menu(None))];
        layers = layers
            .push(closer)
            .push(container(dropdown(s, id)).id(iced::widget::Id::new("strider-menubar-menu")));
    }
    for overlay in [
        dialogs::progress(s),
        dialogs::drag_label(s),
        dialogs::drop_menu(s),
        dialogs::context_menu(s),
        dialogs::place_menu(s),
        dialogs::properties(s),
        dialogs::confirm(s),
        dialogs::conflict(s),
        dialogs::connect(s),
        dialogs::bookmarks(s),
        dialogs::place_properties(s),
        dialogs::compress(s),
        dialogs::open_with(s),
        dialogs::question(s),
        dialogs::password(s),
    ]
    .into_iter()
    .flatten()
    {
        layers = layers.push(overlay);
    }
    layers.into()
}
