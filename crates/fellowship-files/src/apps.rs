//! Open With (milestone 3): the apps that say they open a type, which one
//! opens it by default, and old Nautilus's "Open with Other Application"
//! chooser, which can make its choice the default. GIO keeps the list and
//! the defaults (`mimeapps.list`), so the GTK file dialogs and other file
//! managers agree with Strider.

use std::cell::RefCell;
use std::collections::HashMap;

use gio::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// The desktop file's id: `ristretto.desktop`.
    pub id: String,
    pub name: String,
    pub icon: Vec<String>,
}

fn app(info: &gio::AppInfo) -> Option<App> {
    let id = info.id()?.to_string();
    let icon = match info.icon() {
        Some(i) => match i.downcast::<gio::ThemedIcon>() {
            Ok(t) => t.names().iter().map(|n| n.to_string()).collect(),
            Err(i) => i.downcast::<gio::FileIcon>().ok().and_then(|f| f.file().path()).map(|p| vec![p.to_string_lossy().into_owned()]).unwrap_or_default(),
        },
        None => Vec::new(),
    };
    let mut icon = icon;
    icon.push("application-x-executable".into());
    Some(App { id, name: info.display_name().to_string(), icon })
}

/// For one type: its default app first, then the others that open it.
#[derive(Debug, Clone, Default)]
pub struct ForType {
    pub default: Option<App>,
    pub others: Vec<App>,
}

/// The menus are drawn often; GIO is asked once per type until Reload.
#[derive(Default)]
pub struct Cache(RefCell<HashMap<String, ForType>>);

impl Cache {
    pub fn for_type(&self, mime: &str) -> ForType {
        if let Some(found) = self.0.borrow().get(mime) {
            return found.clone();
        }
        let default = gio::AppInfo::default_for_type(mime, false).as_ref().and_then(app);
        let mut others: Vec<App> = gio::AppInfo::recommended_for_type(mime).iter().filter_map(app).collect();
        for extra in gio::AppInfo::all_for_type(mime).iter().filter_map(app) {
            if !others.contains(&extra) {
                others.push(extra);
            }
        }
        others.retain(|a| Some(a) != default.as_ref());
        let found = ForType { default, others };
        self.0.borrow_mut().insert(mime.to_string(), found.clone());
        found
    }

    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

/// Every app a person would see in a launcher, by name.
pub fn all() -> Vec<App> {
    let mut list: Vec<App> = gio::AppInfo::all().iter().filter(|a| a.should_show()).filter_map(app).collect();
    list.sort_by_key(|a| a.name.to_lowercase());
    list.dedup_by(|a, b| a.id == b.id);
    list
}

/// Make an app the one that opens a type.
pub fn set_default(id: &str, mime: &str) -> Result<(), String> {
    let info = gio::DesktopAppInfo::new(id).ok_or_else(|| format!("The app \u{201c}{id}\u{201d} isn\u{2019}t installed any more."))?;
    info.set_as_default_for_type(mime).map_err(|e| e.message().to_string())
}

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
