//! Icons: the toolbar's line icons (built in, recoloured to the theme) and
//! file-type icons from the installed icon themes, looked up once each.

use std::cell::RefCell;
use std::collections::HashMap;

use fellowship_apps::icons::{IconFiles, is_vector};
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
    /// The Fellowship folder in the theme's colours, by accent.
    folder: RefCell<Option<(String, svg::Handle)>>,
}

const FOLDER: &str = include_str!("../../../assets/icons/files/folder.svg");

impl FileIcons {
    pub fn load() -> Self {
        FileIcons { files: IconFiles::load(), cache: RefCell::new(HashMap::new()), folder: RefCell::new(None) }
    }

    fn handle(&self, names: &[String]) -> Option<Handle> {
        let key = names.join("|");
        if let Some(found) = self.cache.borrow().get(&key) {
            return found.clone();
        }
        let found = names.iter().find_map(|n| self.files.path(n)).map(|path| {
            if is_vector(&path) { Handle::Vector(svg::Handle::from_path(path)) } else { Handle::Picture(image::Handle::from_path(path)) }
        });
        self.cache.borrow_mut().insert(key, found.clone());
        found
    }

    /// The one Fellowship folder, drawn in the theme's accent: the front in
    /// the accent, the back darker, the top edge lighter.
    pub fn folder<'a, M: 'a>(&self, size: f32) -> Element<'a, M> {
        use fellowship_theme::Rgb;
        let accent = crate::style::colours().accent;
        let key = accent.hex();
        let mut cached = self.folder.borrow_mut();
        if cached.as_ref().is_none_or(|(k, _)| *k != key) {
            let body = FOLDER
                .replace("#E2C27A", &accent.mix(Rgb(255, 255, 255), 0.18).hex())
                .replace("#C29A4C", &accent.mix(Rgb(0, 0, 0), 0.1).hex())
                .replace("#9C7A36", &accent.mix(Rgb(0, 0, 0), 0.3).hex())
                .replace("#F0D792", &accent.mix(Rgb(255, 255, 255), 0.45).hex());
            *cached = Some((key, svg::Handle::from_memory(body.into_bytes())));
        }
        let handle = cached.as_ref().map(|(_, h)| h.clone()).unwrap();
        svg(handle).width(size).height(size).into()
    }

    /// The first of the names that the icon themes have, at a size.
    pub fn view<'a, M: 'a>(&self, names: &[String], size: f32) -> Element<'a, M> {
        match self.handle(names) {
            Some(Handle::Vector(h)) => svg(h).width(size).height(size).into(),
            Some(Handle::Picture(h)) => image(h).width(size).height(size).into(),
            None => iced::widget::space().width(Length::Fixed(size)).height(Length::Fixed(size)).into(),
        }
    }
}
