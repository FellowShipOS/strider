//! Icons: the toolbar's line icons (built in, recoloured to the theme) and
//! file-type icons from the installed icon themes, looked up once each.

use std::cell::RefCell;
use std::collections::HashMap;

use fellowship_theme::icons::files::{Context, IconFiles, is_vector};
use iced::widget::{image, svg};
use iced::{Element, Length};

macro_rules! line_icons {
    ($($name:literal),* $(,)?) => {
        fn source(name: &str) -> &'static str {
            match name {
                $($name => include_str!(concat!("../../../assets/icons/files/", $name, ".svg")),)*
                _ => include_str!("../../../assets/icons/files/stop.svg"),
            }
        }
    };
}

line_icons!(
    "back", "forward", "up", "stop", "reload", "home", "computer", "search", "zoom-in", "zoom-out",
    "view-icons", "view-list", "location", "chevron-down", "chevron-right",
);

/// The Fellowship gold the toolbar, the folders and the dock's tree share in
/// every theme (Chris, 2026-11-18).
pub const GOLD: fellowship_theme::Rgb = fellowship_theme::Rgb(0xD4, 0xAE, 0x5D);

/// The toolbar's gold on light toolbars, in every theme: GOLD is under 2:1 on
/// parchment, this is 4.5:1 or more on all four light toolbars and 3.3:1 or
/// more on a hovered button (Chris, 2026-11-20). The folders keep GOLD.
pub const LIGHT_GOLD: fellowship_theme::Rgb = fellowship_theme::Rgb(0x8A, 0x6A, 0x2C);

/// The gold for toolbar icons in the session's mode.
pub fn toolbar_gold() -> fellowship_theme::Rgb {
    match fellowship_theme::mode() {
        fellowship_theme::Mode::Light => LIGHT_GOLD,
        fellowship_theme::Mode::Dark => GOLD,
    }
}

/// A toolbar icon in a colour.
pub fn line<'a, M: 'a>(name: &str, size: f32, colour: fellowship_theme::Rgb) -> Element<'a, M> {
    let body = source(name).replace("#D4AE5D", &colour.hex());
    svg(svg::Handle::from_memory(body.into_bytes())).width(size).height(size).into()
}

#[derive(Clone)]
enum Handle {
    Vector(svg::Handle),
    Picture(image::Handle),
}

pub struct FileIcons {
    files: IconFiles,
    cache: RefCell<HashMap<String, Option<Handle>>>,
    /// The Fellowship folder, drawn once.
    folder: std::cell::OnceCell<svg::Handle>,
}

pub const FOLDER_SVG: &str = include_str!("../../../assets/icons/files/folder.svg");

impl FileIcons {
    pub fn load() -> Self {
        FileIcons { files: IconFiles::load(), cache: RefCell::new(HashMap::new()), folder: std::cell::OnceCell::new() }
    }

    /// Resolve the first matching icon file path from the icon theme (or absolute path).
    pub fn icon_path(&self, names: &[String]) -> Option<std::path::PathBuf> {
        self.icon_path_in(names, None)
    }

    /// As [`icon_path`](Self::icon_path), in a context: a file's type asks
    /// for `mimetypes`, so a type never shows the app of the same name.
    fn icon_path_in(&self, names: &[String], context: Option<Context>) -> Option<std::path::PathBuf> {
        names.iter().find_map(|n| {
            if n.starts_with('/') {
                Some(std::path::PathBuf::from(n)).filter(|p| p.is_file())
            } else if let Some(c) = context {
                self.files.path_in(n, c)
            } else {
                self.files.path(n)
            }
        })
    }

    fn handle(&self, names: &[String], context: Option<Context>) -> Option<Handle> {
        let key = format!("{context:?}|{}", names.join("|"));
        if let Some(found) = self.cache.borrow().get(&key) {
            return found.clone();
        }
        // An app may name its icon by file rather than by theme name.
        let found = self.icon_path_in(names, context).map(|path| {
            if is_vector(&path) { Handle::Vector(svg::Handle::from_path(path)) } else { Handle::Picture(image::Handle::from_path(path)) }
        });
        self.cache.borrow_mut().insert(key, found.clone());
        found
    }

    /// The one Fellowship folder, gold in every theme, like the tree on
    /// the dock (Chris, 2026-11-18).
    pub fn folder<'a, M: 'a>(&self, size: f32) -> Element<'a, M> {
        let handle = self.folder.get_or_init(|| svg::Handle::from_memory(FOLDER_SVG.as_bytes())).clone();
        svg(handle).width(size).height(size).into()
    }

    /// The first of the names that the icon themes have, at a size.
    pub fn view<'a, M: 'a>(&self, names: &[String], size: f32) -> Element<'a, M> {
        self.view_in(names, None, size)
    }

    /// A file type's icon: the first of its names the themes have as a
    /// file type (`x-office-document` the sheet, not the office app).
    pub fn view_mime<'a, M: 'a>(&self, names: &[String], size: f32) -> Element<'a, M> {
        self.view_in(names, Some(Context::MimeTypes), size)
    }

    fn view_in<'a, M: 'a>(&self, names: &[String], context: Option<Context>, size: f32) -> Element<'a, M> {
        match self.handle(names, context) {
            Some(Handle::Vector(h)) => svg(h).width(size).height(size).into(),
            Some(Handle::Picture(h)) => image(h).width(size).height(size).into(),
            None => iced::widget::space().width(Length::Fixed(size)).height(Length::Fixed(size)).into(),
        }
    }
}
