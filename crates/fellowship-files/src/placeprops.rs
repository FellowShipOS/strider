//! Properties for drives and shares (Chris's priority, 2026-11-19): from a
//! drive or share's right-click in the side pane, or Properties on one in
//! Computer or Network. What it is, where it is, the device or address, its
//! file system, and how full it is, with Open and Eject or Disconnect.

use std::path::{Path, PathBuf};

use iced::Task;

use crate::folder::Entry;
use crate::gvfs::{Command, Device, FsInfo};
use crate::{Files, Message, places};

pub struct PlaceProps {
    pub name: String,
    pub icon: Vec<String>,
    /// "USB drive", "Windows share", "FellowshipNAS"…
    pub kind: String,
    /// A mount point or an address.
    pub location: String,
    pub device: Option<String>,
    pub drive: Option<String>,
    /// For Eject or Disconnect.
    pub key: Option<String>,
    pub network: bool,
    pub mounted: bool,
    pub can_eject: bool,
    /// Where Open goes.
    pub open: PathBuf,
    /// What GIO was asked about for space, and its answer.
    pub target: Option<String>,
    pub fs: Option<FsInfo>,
}

#[derive(Debug, Clone)]
pub enum Of {
    /// A drive or share in the side pane, by its key.
    Device(String),
    /// An item in Computer or Network, by its place.
    Place(PathBuf),
}

fn from_device(d: &Device) -> PlaceProps {
    let kind = if d.network {
        match d.uri.as_deref().and_then(|u| u.split("://").next()) {
            Some("smb") => "Windows share (SMB)",
            Some("sftp") => "SSH (SFTP) server",
            Some("ftp" | "ftps") => "FTP server",
            Some("dav" | "davs") => "WebDAV share",
            Some("nfs") => "NFS share",
            _ => "Network share",
        }
    } else if d.can_eject {
        "Removable drive"
    } else {
        "Drive"
    };
    let location = match (&d.root, &d.uri) {
        (_, Some(uri)) if d.network => uri.split('?').next().unwrap_or(uri).to_string(),
        (Some(root), _) => root.display().to_string(),
        _ => "Not opened yet".into(),
    };
    let open = match &d.root {
        Some(root) => root.clone(),
        None if d.network => PathBuf::from(d.uri.clone().unwrap_or_default()),
        None => PathBuf::from(format!("{}{}", places::VOLUME, d.key.trim_start_matches("volume:"))),
    };
    // A FUSE path answers for the share as well as its URI does, and works
    // without GVfs's daemon being asked twice.
    let target = match (&d.root, &d.uri) {
        (Some(root), _) => Some(root.display().to_string()),
        (None, Some(uri)) if d.mounted => Some(uri.clone()),
        _ => None,
    };
    PlaceProps {
        name: d.name.clone(),
        icon: d.icon.clone(),
        kind: kind.into(),
        location,
        device: d.unix_device.clone(),
        drive: d.drive.clone().filter(|n| *n != d.name),
        key: Some(d.key.clone()),
        network: d.network,
        mounted: d.mounted,
        can_eject: d.can_eject || d.can_unmount,
        open,
        target,
        fs: None,
    }
}

impl Files {
    fn device_for(&self, place: &Path) -> Option<&Device> {
        let s = place.to_string_lossy();
        self.devices.iter().find(|d| {
            d.root.as_deref() == Some(place)
                || d.uri.as_deref().is_some_and(|u| crate::bookmarks::same(u, &s))
                || s.strip_prefix(places::VOLUME).is_some_and(|k| d.key == format!("volume:{k}"))
        })
    }

    fn props_for_entry(&self, e: &Entry) -> PlaceProps {
        if let Some(d) = self.device_for(&e.path) {
            return from_device(d);
        }
        let uri = e.path.to_string_lossy().into_owned();
        let local = !places::is_uri(&e.path);
        PlaceProps {
            name: e.name.clone(),
            icon: e.icon.clone(),
            kind: if e.note.is_empty() { "Place".into() } else { e.note.clone() },
            location: if local { e.path.display().to_string() } else { uri.clone() },
            device: None,
            drive: None,
            key: None,
            network: !local,
            mounted: local,
            can_eject: false,
            open: e.path.clone(),
            // A server's own space isn't known until one of its shares is opened.
            target: local.then(|| e.path.display().to_string()),
            fs: None,
        }
    }

    pub fn place_properties(&mut self, of: Of) -> Task<Message> {
        let props = match of {
            Of::Device(key) => self.devices.iter().find(|d| d.key == key).map(from_device),
            Of::Place(path) => match self.visible.iter().find(|e| e.path == path) {
                Some(e) => Some(self.props_for_entry(e)),
                None => self.device_for(&path).map(from_device),
            },
        };
        let Some(props) = props else { return Task::none() };
        tracing::info!(name = %props.name, kind = %props.kind, location = %props.location, "place properties");
        if let Some(t) = &props.target {
            self.gio.send(Command::FsInfo(t.clone()));
        }
        self.place_props = Some(props);
        Task::none()
    }

    pub fn fs_info(&mut self, info: FsInfo) {
        tracing::info!(target = %info.target, size = info.size, used = info.used, free = info.free, kind = %info.kind, error = info.error.as_deref().unwrap_or(""), "space");
        if let Some(p) = &mut self.place_props {
            if p.target.as_deref() == Some(info.target.as_str()) {
                p.fs = Some(info);
            }
        }
    }
}
