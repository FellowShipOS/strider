//! Dragging items within Strider, as old Nautilus did: within one disk a drag
//! moves, between disks it copies; Ctrl copies, Shift moves, and Alt asks
//! (Move Here, Copy Here, Link Here, Cancel). Drop onto a folder in the view,
//! onto a place in the side pane, onto another Strider window, or onto empty
//! space for the folder shown.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use iced::{Point, Task};

use crate::actions::Direction;
use crate::crossdrag::{DragIcon, DropAction, Event};
use crate::ops::{self, Job};
use crate::{Files, Message, Thumb};

/// The pointer must travel this far before a press becomes a drag.
const DRAG_START: f32 = 6.0;

#[derive(Debug, Clone)]
pub enum Dnd {
    /// The pointer entered an item, or left it. Leaving one and entering the
    /// next can arrive in either order, so leaving only clears its own item.
    Over(usize),
    Left(usize),
    OverPlace(PathBuf),
    LeftPlace(PathBuf),
    Released,
    /// The middle button went down on an item: a drag that will ask.
    MiddlePress(usize),
    /// The answer to Alt's question.
    Choose(Option<Choice>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Move,
    Copy,
    Link,
}

/// Somewhere a drop can land.
#[derive(Debug, Clone)]
pub enum Spot {
    Item(usize),
    Place(PathBuf),
}

impl Spot {
    pub fn id(&self) -> iced::advanced::widget::Id {
        match self {
            Spot::Item(i) => format!("item {i}").into(),
            Spot::Place(p) => format!("place {}", p.display()).into(),
        }
    }
}

pub struct Drag {
    pub paths: Vec<PathBuf>,
    pub active: bool,
    pub start: Point,
    /// A plain click on one of several selected items selects just it, once
    /// the button comes up without a drag.
    pub collapse_to: Option<usize>,
    /// A middle-button drag always asks what to do, as Alt does.
    pub ask: bool,
}

pub struct Ask {
    pub paths: Vec<PathBuf>,
    pub target: PathBuf,
    pub at: Point,
}

fn same_disk(a: &Path, b: &Path) -> bool {
    // Check the parent folder's device for `a` so lower-layer files on a live
    // overlayfs don't report the squashfs device ID and copy instead of move.
    let a_dir = a.parent().unwrap_or(a);
    match (std::fs::metadata(a_dir), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev(),
        _ => false,
    }
}

impl Files {
    /// A press on item `i`: the start of a possible drag.
    pub fn press(&mut self, i: usize, collapse: bool) {
        let Some(e) = self.visible.get(i) else { return };
        let paths = if self.selected.get(i).copied().unwrap_or(false) { self.selected_paths() } else { vec![e.path.clone()] };
        self.drag = Some(Drag { paths, active: false, start: self.cursor, collapse_to: collapse.then_some(i), ask: false });
    }

    /// Pick the real icon or photo thumbnail to show in the Wayland drag preview.
    fn drag_icon_for(&self, paths: &[PathBuf]) -> DragIcon {
        let Some(first) = paths.first() else { return DragIcon::FallbackFile };
        if let Some(Thumb::Ready { handle: iced::widget::image::Handle::Rgba { width, height, pixels, .. }, .. }) = self.thumbs.get(first) {
            return DragIcon::Thumbnail { width: *width, height: *height, rgba: pixels.to_vec() };
        }
        let entry = self.visible.iter().find(|e| &e.path == first).or_else(|| self.all.iter().find(|e| &e.path == first));
        if let Some(e) = entry {
            if !e.icon.is_empty() {
                if let Some(path) = self.icons.icon_path(&e.icon) {
                    return DragIcon::IconFile(path);
                }
            }
            if e.is_dir {
                return DragIcon::Folder;
            }
            let names = self.mime.icon_names(&e.mime);
            if let Some(path) = self.icons.icon_path(&names) {
                return DragIcon::IconFile(path);
            }
        } else if first.is_dir() {
            return DragIcon::Folder;
        }
        DragIcon::FallbackFile
    }

    /// The pointer moved: far enough from a press, a drag begins.
    /// On Wayland, hand the drag straight to the compositor so the native drag
    /// preview and cursor feedback work seamlessly inside and outside Strider.
    pub fn moved(&mut self) {
        if let Some(d) = &mut self.drag {
            if !d.active && (self.cursor.x - d.start.x).hypot(self.cursor.y - d.start.y) > DRAG_START {
                d.active = true;
                self.pending_open = None;
                self.last_click = None;
            }
        }
        if let Some(d) = self.dragging() {
            if crate::crossdrag::attached() {
                let ask = d.ask;
                let paths = d.paths.clone();
                let icon = self.drag_icon_for(&paths);
                if crate::crossdrag::start(&paths, icon) {
                    self.dragging_paths = paths;
                    self.drag_ask = ask;
                    self.drag = None;
                    self.over = None;
                    self.over_place = None;
                }
            }
        }
    }

    /// Fallback handoff if the pointer leaves the window before `moved()` could
    /// start the Wayland drag.
    pub fn leave_window(&mut self) {
        let Point { x, y } = self.cursor;
        let inside = x >= 0.0 && y >= 0.0 && x < self.width && y < self.height;
        if inside || self.width <= 0.0 {
            return;
        }
        if let Some(d) = self.dragging() {
            let ask = d.ask;
            let paths = d.paths.clone();
            let icon = self.drag_icon_for(&paths);
            if crate::crossdrag::start(&paths, icon) {
                self.dragging_paths = paths;
                self.drag_ask = ask;
                self.drag = None;
                self.over = None;
                self.over_place = None;
            }
        }
    }

    pub fn dragging(&self) -> Option<&Drag> {
        self.drag.as_ref().filter(|d| d.active)
    }

    /// Where a drop would land now: a folder under the pointer (not one being
    /// dragged), a place, or the folder shown.
    pub fn drop_target(&self) -> Option<PathBuf> {
        let Some(d) = self.dragging() else { return self.landing_place() };
        if let Some(p) = &self.over_place {
            return Some(p.clone());
        }
        match self.over.and_then(|i| self.visible.get(i)) {
            Some(e) if e.is_dir && !d.paths.contains(&e.path) => Some(e.path.clone()),
            Some(e) if d.paths.contains(&e.path) => None,
            _ => Some(self.dir.clone()),
        }
    }

    /// Where a Wayland drag over the window would land. Copy-only external
    /// drops cannot land in Trash (which would throw away the originals), and
    /// a dragged folder cannot land on itself.
    fn landing_place(&self) -> Option<PathBuf> {
        if !self.incoming {
            return None;
        }
        let own = crate::crossdrag::active_paths();
        let folder = self.over.and_then(|i| self.visible.get(i)).filter(|e| e.is_dir);
        let target = match (&self.over_place, folder) {
            (Some(place), _) => place.clone(),
            (None, Some(e)) => {
                if own.as_ref().is_some_and(|p| p.contains(&e.path)) {
                    return None;
                }
                e.path.clone()
            }
            (None, None) if self.searching() || self.error.is_some() => return None,
            (None, None) => self.dir.clone(),
        };
        let trash = crate::trash::is_trash_folder(&target) || (self.over_place.is_none() && self.in_trash());
        if trash && own.is_none() && !self.incoming_can_move {
            return None;
        }
        (!crate::places::is_uri(&target)).then_some(target)
    }

    /// The folders in sight and the places a drop could land on.
    fn spots(&self) -> Vec<Spot> {
        let folders = crate::view::items_in_sight(self).filter(|i| self.visible.get(*i).is_some_and(|e| e.is_dir)).map(Spot::Item);
        let places = self.places.0.iter().chain(&self.places.1).filter(|p| p.waiting.is_none()).filter_map(|p| p.path.clone());
        let drives = self.devices.iter().filter_map(|d| d.root.clone());
        folders.chain(places.chain(drives).map(Spot::Place)).collect()
    }

    pub fn hover(&mut self, spot: Option<&Spot>) {
        if !self.incoming {
            return;
        }
        let next = match spot {
            Some(Spot::Item(i)) => (Some(*i), None),
            Some(Spot::Place(p)) => (None, Some(p.clone())),
            None => (None, None),
        };
        if (self.over, &self.over_place) != (next.0, &next.1) {
            self.over = next.0;
            self.over_place = next.1;
        }
    }

    /// A drag between programs (or between two Strider windows), over this window.
    pub fn cross(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Over { at, can_move } => {
                let first = !self.incoming;
                self.incoming = true;
                self.incoming_can_move = can_move;
                self.cursor = at;
                if !first && self.last_under_at.is_some_and(|p| (p.x - at.x).hypot(p.y - at.y) < 3.0) {
                    return Task::none();
                }
                self.last_under_at = Some(at);
                let spots = self.spots();
                let ids = spots.iter().map(Spot::id).collect();
                crate::under::find(at, ids).map(move |found| Message::Under(spots.clone(), found))
            }
            Event::Left => {
                self.incoming = false;
                self.incoming_can_move = false;
                self.last_under_at = None;
                self.over = None;
                self.over_place = None;
                Task::none()
            }
            Event::Ended => {
                self.dragging_paths.clear();
                Task::none()
            }
            Event::Dropped(own) => {
                let target = self.landing_place();
                let ask = std::mem::take(&mut self.drag_ask);
                self.incoming = false;
                self.incoming_can_move = false;
                self.last_under_at = None;
                self.over = None;
                self.over_place = None;
                self.dragging_paths.clear();
                let Some(target) = target else {
                    crate::crossdrag::settle(false);
                    return Task::none();
                };
                match own {
                    // Strider's own drag, landed inside the same window.
                    Some(paths) => {
                        crate::crossdrag::settle(true);
                        if paths.contains(&target) || paths.iter().all(|p| p.parent() == Some(target.as_path())) {
                            return Task::none();
                        }
                        if crate::trash::is_trash_folder(&target) {
                            return self.run_job(Job::Trash(paths), Direction::Do);
                        }
                        let m = self.modifiers;
                        let choice = if m.alt() || ask {
                            self.drop_ask = Some(Ask { paths, target, at: self.cursor });
                            return Task::none();
                        } else if m.control() {
                            Choice::Copy
                        } else if m.shift() || paths.iter().all(|p| same_disk(p, &target)) {
                            Choice::Move
                        } else {
                            Choice::Copy
                        };
                        self.drop_as(choice, paths, target)
                    }
                    None => {
                        self.landing = Some(target);
                        crate::crossdrag::take();
                        Task::none()
                    }
                }
            }
            Event::Files { paths, action, can_move } => {
                let Some(target) = self.landing.take() else { return Task::none() };
                if paths.is_empty() {
                    self.notice("Only files on this computer can be dropped here.");
                    return Task::none();
                }
                if paths.contains(&target) || paths.iter().all(|p| p.parent() == Some(target.as_path())) {
                    return Task::none();
                }
                if crate::trash::is_trash_folder(&target) && can_move {
                    return self.run_job(Job::Trash(paths), Direction::Do);
                }
                let m = self.modifiers;
                let choice = if m.alt() || action == DropAction::Ask {
                    self.drop_ask = Some(Ask { paths, target, at: self.cursor });
                    return Task::none();
                } else if m.control() || action == DropAction::Copy {
                    Choice::Copy
                } else if m.shift() || (can_move && paths.iter().all(|p| same_disk(p, &target))) {
                    Choice::Move
                } else {
                    Choice::Copy
                };
                self.drop_as(choice, paths, target)
            }
        }
    }

    pub fn dnd(&mut self, event: Dnd) -> Task<Message> {
        match event {
            Dnd::Over(i) => {
                self.over = Some(i);
                Task::none()
            }
            Dnd::Left(i) => {
                if self.over == Some(i) {
                    self.over = None;
                }
                Task::none()
            }
            Dnd::OverPlace(p) => {
                self.over_place = Some(p);
                Task::none()
            }
            Dnd::LeftPlace(p) => {
                if self.over_place.as_ref() == Some(&p) {
                    self.over_place = None;
                }
                Task::none()
            }
            Dnd::MiddlePress(i) => {
                self.pending_open = None;
                if !self.selected.get(i).copied().unwrap_or(false) {
                    let _ = self.select_index(i);
                }
                self.press(i, false);
                if let Some(d) = &mut self.drag {
                    d.ask = true;
                }
                Task::none()
            }
            Dnd::Released => {
                let target = self.drop_target();
                let pending_open = self.pending_open.take();
                let Some(drag) = self.drag.take() else { return Task::none() };
                if !drag.active {
                    if let Some(i) = pending_open {
                        self.last_click = None;
                        return self.open(i);
                    }
                    if let Some(i) = drag.collapse_to {
                        self.selected.fill(false);
                        if let Some(s) = self.selected.get_mut(i) {
                            *s = true;
                        }
                    }
                    return Task::none();
                }
                let Some(target) = target else { return Task::none() };
                // Dropping where they already are does nothing.
                if drag.paths.iter().all(|p| p.parent() == Some(target.as_path())) {
                    return Task::none();
                }
                if crate::trash::is_trash_folder(&target) {
                    return self.run_job(Job::Trash(drag.paths), Direction::Do);
                }
                let m = self.modifiers;
                let choice = if m.alt() || drag.ask {
                    self.drop_ask = Some(Ask { paths: drag.paths, target, at: self.cursor });
                    return Task::none();
                } else if m.control() {
                    Choice::Copy
                } else if m.shift() || drag.paths.iter().all(|p| same_disk(p, &target)) {
                    Choice::Move
                } else {
                    Choice::Copy
                };
                self.drop_as(choice, drag.paths, target)
            }
            Dnd::Choose(choice) => {
                let Some(ask) = self.drop_ask.take() else { return Task::none() };
                match choice {
                    Some(c) => self.drop_as(c, ask.paths, ask.target),
                    None => Task::none(),
                }
            }
        }
    }

    fn drop_as(&mut self, choice: Choice, paths: Vec<PathBuf>, target: PathBuf) -> Task<Message> {
        // A folder copied into itself would never end.
        if choice == Choice::Copy {
            if let Some(p) = paths.iter().find(|p| target.starts_with(p)) {
                self.notice(format!("\u{201c}{}\u{201d} can't be copied into itself.", crate::view::folder_name(p)));
                return Task::none();
            }
        }
        match choice {
            Choice::Move => self.run_job(Job::Move { sources: paths, dest: target }, Direction::Do),
            Choice::Copy => self.run_job(Job::Copy { sources: paths, dest: target }, Direction::Do),
            Choice::Link => {
                let (record, errors) = ops::link(&paths, &target);
                if let Some(r) = record {
                    self.undo.push(r);
                    self.redo.clear();
                }
                if let Some(e) = errors.first() {
                    self.notice(e.clone());
                }
                self.reload()
            }
        }
    }
}
