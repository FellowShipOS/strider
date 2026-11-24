//! Tabs (Chris, 2026-11-19), as Nautilus 2.24 had them: Ctrl+T opens the
//! place shown in a new tab, Ctrl+W closes a tab (the window with its last),
//! Ctrl+Page Up and Page Down step through them, Alt+1…9 jumps to one, and
//! "Open in New Tab" on a folder's right-click menu. The tab bar appears
//! once there are two.
//!
//! The tab in front is the window's own state; the others are kept as where
//! they were (place, history, selection, scroll) and shown again from disk
//! when brought forward, so a tab behind never shows a stale folder.

use std::path::PathBuf;

use iced::Task;

use crate::{Files, Message, net};

#[derive(Debug, Clone)]
pub struct Tab {
    pub dir: PathBuf,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    pub selected: Vec<String>,
    pub scroll_y: f32,
}

impl Tab {
    pub fn at(dir: PathBuf) -> Self {
        Tab { dir, back: Vec::new(), forward: Vec::new(), selected: Vec::new(), scroll_y: 0.0 }
    }
}

#[derive(Debug, Clone)]
pub enum TabMsg {
    /// A new tab after this one: on the place shown, or on a folder.
    New(Option<PathBuf>),
    Switch(usize),
    Close(usize),
    Next,
    Previous,
}

impl Files {
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Keep the tab in front as it is now.
    fn keep_tab(&mut self) {
        let here = Tab {
            dir: self.dir.clone(),
            back: self.back.clone(),
            forward: self.forward.clone(),
            selected: self.selected_names(),
            scroll_y: self.scroll_y,
        };
        if let Some(slot) = self.tabs.get_mut(self.tab) {
            *slot = here;
        }
    }

    /// Bring a kept tab to the front.
    fn show_tab(&mut self, i: usize) -> Task<Message> {
        let Some(t) = self.tabs.get(i).cloned() else { return Task::none() };
        self.tab = i;
        self.back = t.back;
        self.forward = t.forward;
        self.renaming = None;
        self.context = None;
        let task = if t.dir == self.dir { self.reload() } else { self.visit(t.dir, net::Hist::Stay) };
        self.refilter(&t.selected);
        self.scroll_y = t.scroll_y;
        tracing::info!(tab = i, tabs = self.tabs.len(), place = %self.dir.display(), "tab shown");
        Task::batch([
            task,
            iced::widget::operation::scroll_to(crate::VIEW_ID, iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: t.scroll_y }),
        ])
    }

    pub fn tab_msg(&mut self, m: TabMsg) -> Task<Message> {
        match m {
            TabMsg::New(dir) => {
                self.keep_tab();
                let dir = dir.unwrap_or_else(|| self.dir.clone());
                let at = self.tab + 1;
                self.tabs.insert(at, Tab::at(dir));
                self.show_tab(at)
            }
            TabMsg::Switch(i) => {
                if i == self.tab || i >= self.tabs.len() {
                    return Task::none();
                }
                self.keep_tab();
                self.show_tab(i)
            }
            TabMsg::Next | TabMsg::Previous => {
                let n = self.tabs.len();
                if n < 2 {
                    return Task::none();
                }
                let i = match m {
                    TabMsg::Next => (self.tab + 1) % n,
                    _ => (self.tab + n - 1) % n,
                };
                self.keep_tab();
                self.show_tab(i)
            }
            TabMsg::Close(i) => {
                if self.tabs.len() <= 1 {
                    crate::crossdrag::stop();
                    return iced::exit();
                }
                if i >= self.tabs.len() {
                    return Task::none();
                }
                if i != self.tab {
                    self.tabs.remove(i);
                    if i < self.tab {
                        self.tab -= 1;
                    }
                    return Task::none();
                }
                self.tabs.remove(i);
                // As in a browser: the tab to the right, or the last one.
                let next = i.min(self.tabs.len() - 1);
                self.show_tab(next)
            }
        }
    }

    /// The name on a tab: the front tab's place as shown, the others' as kept.
    pub fn tab_label(&self, i: usize) -> String {
        let dir = if i == self.tab { &self.dir } else { &self.tabs[i].dir };
        crate::view::folder_name(dir)
    }
}
