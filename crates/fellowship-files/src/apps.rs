//! Open With (milestone 3): the shared `open-with` crate (the apps for a
//! type and the defaults, also used by Westlight), plus old Nautilus's
//! "Open with Other Application" chooser, which can make its choice the
//! default.

pub use open_with::{App, Cache, all, set_default};

use gio::prelude::*;

/// `file:///home/chris/My%20Photo.png` for a path; URIs as they are.
pub fn uri(path: &std::path::Path) -> String {
    if crate::places::is_uri(path) {
        path.to_string_lossy().into_owned()
    } else {
        gio::File::for_path(path).uri().to_string()
    }
}

/// "Open with Other Application…": every app, a filter, and whether the
/// choice becomes the type's default.
pub struct Chooser {
    pub mime: String,
    pub paths: Vec<std::path::PathBuf>,
    pub apps: Vec<App>,
    pub filter: String,
    pub chosen: Option<String>,
    pub remember: bool,
}

impl Chooser {
    pub fn shown(&self) -> impl Iterator<Item = &App> {
        let wanted = self.filter.to_lowercase();
        self.apps.iter().filter(move |a| wanted.is_empty() || a.name.to_lowercase().contains(&wanted))
    }
}
