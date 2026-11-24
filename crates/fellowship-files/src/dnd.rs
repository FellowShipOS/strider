//! Dragging items within Strider, as old Nautilus did: within one disk a drag
//! moves, between disks it copies; Ctrl copies, Shift moves, and Alt asks
//! (Move Here, Copy Here, Link Here, Cancel). Drop onto a folder in the view,
//! onto a place in the side pane, or onto empty space for the folder shown.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use iced::{Point, Task};

use crate::actions::Direction;
use crate::ops::{self, Job};
use crate::{Files, Message};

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
    match (std::fs::symlink_metadata(a), std::fs::metadata(b)) {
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

    /// The pointer moved: far enough from a press, a drag begins.
    pub fn moved(&mut self) {
        if let Some(d) = &mut self.drag {
            if !d.active && (self.cursor.x - d.start.x).hypot(self.cursor.y - d.start.y) > DRAG_START {
                d.active = true;
            }
        }
    }

    /// A drag that leaves the window goes to other programs.
    pub fn leave_window(&mut self) {
        let Point { x, y } = self.cursor;
        let inside = x >= 0.0 && y >= 0.0 && x < self.width && y < self.height;
        if inside || self.width <= 0.0 {
            return;
        }
        if self.dragging().is_some_and(|d| crate::dragout::start(&d.paths)) {
            self.drag = None;
            self.over = None;
            self.over_place = None;
        }
    }

    pub fn dragging(&self) -> Option<&Drag> {
        self.drag.as_ref().filter(|d| d.active)
    }

    /// Where a drop would land now: a folder under the pointer (not one being
    /// dragged), a place, or the folder shown.
    pub fn drop_target(&self) -> Option<PathBuf> {
        let d = self.dragging()?;
        if let Some(p) = &self.over_place {
            return Some(p.clone());
        }
        match self.over.and_then(|i| self.visible.get(i)) {
            Some(e) if e.is_dir && !d.paths.contains(&e.path) => Some(e.path.clone()),
            Some(e) if d.paths.contains(&e.path) => None,
            _ => Some(self.dir.clone()),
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
                let Some(drag) = self.drag.take() else { return Task::none() };
                if !drag.active {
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
