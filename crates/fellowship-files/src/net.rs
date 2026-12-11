//! The window's side of milestone 3: drives in the side pane and in
//! Computer, the Network place (FellowshipNAS machines first), Connect to
//! Server, and the questions a mount asks (a password, a server's key, a
//! busy drive). The GIO work itself happens in `gvfs`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use iced::Task;

use crate::folder::{Count, Entry};
use crate::gvfs::{self, Command, Device, PasswordReply};
use crate::links::Link;
use crate::{Files, Message, links, mime, nas, nfs, places};

/// How arriving somewhere changes Back and Forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hist {
    Go,
    Back,
    Forward,
    /// Reloading: history stays as it is.
    Stay,
}

#[derive(Debug, Clone)]
pub enum Net {
    Gio(gvfs::Event),
    Nas(nas::Event),
    /// Open a drive from the side pane: mount it first if need be.
    OpenDevice(String),
    Eject(String),
    PasswordUser(String),
    PasswordDomain(String),
    PasswordText(String),
    PasswordAnonymous(bool),
    PasswordRemember(bool),
    /// Connect (true) or Cancel.
    PasswordAnswer(bool),
    Choose(Option<i32>),
    ConnectOpen,
    ConnectService(Service),
    ConnectField(Field, String),
    ConnectSubmit,
    ConnectCancel,
    ConnectBookmark(bool),
    ConnectVersion(nfs::Version),
    ConnectSecure(bool),
    /// Choose the folder an NFS share goes on.
    ConnectBrowse,
    ConnectBrowsed(Result<Option<PathBuf>, String>),
    /// An NFS share connected, or why it didn't.
    Nfs(u64, String, Result<PathBuf, String>),
    /// Properties of a drive or share.
    Properties(crate::placeprops::Of),
    ClosePlaceProps,
}

pub struct PasswordPrompt {
    pub ask: gvfs::PasswordAsk,
    pub user: String,
    pub domain: String,
    pub password: String,
    pub anonymous: bool,
    pub remember: bool,
}

pub struct Question {
    pub id: u64,
    pub message: String,
    pub choices: Vec<String>,
}

/// What Connect to Server connects to. The form asks all of them the same
/// things in the same places, and shows only what the chosen kind uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Service {
    #[default]
    Windows,
    Nfs,
    Ssh,
    Ftp,
    WebDav,
}

impl Service {
    pub const ALL: [Service; 5] = [Service::Windows, Service::Nfs, Service::Ssh, Service::Ftp, Service::WebDav];

    /// The fields only some kinds use; the form shows just those that apply.
    pub fn has_user(self) -> bool {
        self != Service::Nfs
    }

    pub fn has_domain(self) -> bool {
        self == Service::Windows
    }

    /// NFS finds its own, and a Windows share's is as good as always 445.
    pub fn has_port(self) -> bool {
        !matches!(self, Service::Nfs | Service::Windows)
    }

    pub fn has_version(self) -> bool {
        self == Service::Nfs
    }

    pub fn has_secure(self) -> bool {
        self == Service::WebDav
    }

    pub fn remote_hint(self) -> &'static str {
        match self {
            Service::Windows => "data",
            Service::Nfs => "/mnt/tank/media",
            Service::Ssh => "/home/chris",
            Service::Ftp => "/pub",
            Service::WebDav => "/remote.php/webdav",
        }
    }
}

impl std::fmt::Display for Service {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Service::Windows => "Windows share",
            Service::Nfs => "NFS",
            Service::Ssh => "SSH",
            Service::Ftp => "FTP",
            Service::WebDav => "WebDAV",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Server,
    Port,
    Remote,
    User,
    Domain,
    MountAt,
    BookmarkName,
}

#[derive(Debug, Clone, Default)]
pub struct ConnectForm {
    pub service: Service,
    pub server: String,
    pub port: String,
    /// The share, or the folder on the server.
    pub remote: String,
    pub user: String,
    pub domain: String,
    /// WebDAV without HTTPS.
    pub plain: bool,
    /// The folder here that it shows in, and whether somebody chose it
    /// rather than its following the remote folder's name.
    pub mount_at: String,
    pub mount_chosen: bool,
    pub nfs_version: nfs::Version,
    pub error: Option<String>,
    /// "Add bookmark": once connected, the share joins the bookmarks.
    pub bookmark: bool,
    pub bookmark_name: String,
}

fn escape(part: &str) -> String {
    let mut out = String::new();
    for b in part.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `~/Network/data` rather than `/home/chris/Network/data`.
fn short(path: &Path) -> String {
    match path.strip_prefix(places::home()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

impl ConnectForm {
    /// The last part of the remote folder, or else the server.
    fn name(&self) -> &str {
        self.remote.split('/').map(str::trim).rfind(|p| !p.is_empty()).unwrap_or(self.server.trim())
    }

    /// Mount at follows the remote folder's name until somebody changes it.
    fn follow(&mut self) {
        if !self.mount_chosen {
            let name = self.name();
            self.mount_at = if name.is_empty() { String::new() } else { short(&links::usual_place(name, self.server.trim())) };
        }
    }

    /// The folder somebody chose for it.
    fn chosen_place(&self) -> Result<Option<PathBuf>, String> {
        let typed = self.mount_at.trim();
        if !self.mount_chosen || typed.is_empty() {
            return Ok(None);
        }
        let at = match typed.strip_prefix("~/") {
            Some(rest) => places::home().join(rest),
            None => PathBuf::from(typed.trim_end_matches('/')),
        };
        if at.is_absolute() { Ok(Some(at)) } else { Err("Mount at is a full path, such as ~/Network/films.".into()) }
    }

    /// The same answers, with why they didn't work.
    fn failed(mut self, why: &str) -> Self {
        self.error = Some(why.to_string());
        self
    }

    /// The location the form describes: `smb://WORKGROUP;chris@nas/media/`.
    pub fn uri(&self) -> Result<String, String> {
        let server = self.server.trim();
        if server.is_empty() {
            return Err("Type the server\u{2019}s name or address.".into());
        }
        let at = self.chosen_place()?;
        let remote = || self.remote.split('/').map(str::trim).filter(|p| !p.is_empty());
        if self.service == Service::Nfs {
            if self.remote.trim().is_empty() {
                return Err("Type the remote folder: the path the server shares, such as /mnt/tank/media.".into());
            }
            let path = format!("/{}", remote().collect::<Vec<_>>().join("/"));
            return Ok(nfs::Share { server: server.to_string(), path, at, version: self.nfs_version }.uri());
        }
        let port = if self.service.has_port() { self.port.trim() } else { "" };
        if !port.is_empty() && port.parse::<u16>().is_err() {
            return Err("The port is a number from 1 to 65535.".into());
        }
        let mut who = String::new();
        let user = self.user.trim();
        if !user.is_empty() {
            if self.service == Service::Windows && !self.domain.trim().is_empty() {
                who.push_str(&escape(self.domain.trim()));
                who.push(';');
            }
            who.push_str(&escape(user));
            who.push('@');
        }
        let host = if server.contains(':') && !server.starts_with('[') { format!("[{server}]") } else { server.to_string() };
        let scheme = match self.service {
            Service::Windows => "smb",
            Service::Nfs => "nfs",
            Service::Ssh => "sftp",
            Service::Ftp => "ftp",
            Service::WebDav if self.plain => "dav",
            Service::WebDav => "davs",
        };
        let mut uri = format!("{scheme}://{who}{host}");
        if !port.is_empty() {
            uri.push(':');
            uri.push_str(port);
        }
        uri.push('/');
        for p in remote() {
            uri.push_str(&escape(p));
            uri.push('/');
        }
        Ok(uri)
    }
}

/// What the Network place has found, from GIO and from Avahi.
#[derive(Default)]
pub struct Found {
    /// FellowshipNAS adverts, by name, with where each was seen.
    pub nas: HashMap<String, (nas::Nas, HashSet<nas::Seen>)>,
    pub nas_unavailable: Option<String>,
    /// What GIO's network listing last said.
    pub others: Vec<gvfs::RemoteItem>,
}

pub fn place_entry(name: String, path: PathBuf, icon: Vec<String>, note: &str) -> Entry {
    Entry {
        name,
        path,
        is_dir: true,
        is_link: false,
        hidden: false,
        size: 0,
        modified: None,
        mime: mime::DIRECTORY.to_string(),
        items: Count::Place,
        icon,
        note: note.to_string(),
    }
}

fn host_of(uri: &str) -> String {
    uri.split_once("://").map(|(_, r)| r).unwrap_or(uri).split('/').next().unwrap_or("").rsplit('@').next().unwrap_or("").split(':').next().unwrap_or("").trim_end_matches(".local").to_lowercase()
}

impl Files {
    pub fn is_remote(&self) -> bool {
        places::is_uri(&self.dir)
    }

    /// Open a place named by URI. Most go to the GIO thread and arrive later.
    pub fn visit_remote(&mut self, dir: PathBuf, hist: Hist) -> Task<Message> {
        let uri = dir.to_string_lossy().into_owned();
        if uri == places::COMPUTER {
            let all = self.computer_entries();
            self.arrive(dir, all, hist, None);
            return self.scroll_top();
        }
        self.req += 1;
        let req = self.req;
        self.pending = Some((req, dir, hist));
        match uri.strip_prefix(places::VOLUME) {
            Some(key) => self.gio.send(Command::MountDevice { req, key: format!("volume:{key}") }),
            None if uri.starts_with(nfs::SCHEME) => {
                return Task::future(async move {
                    let (tx, rx) = iced::futures::channel::oneshot::channel();
                    let asked = uri.clone();
                    std::thread::spawn(move || {
                        let done = match nfs::Share::parse(&asked) {
                            Some(share) => share.connect(),
                            None => Err(format!("\u{201c}{asked}\u{201d} isn\u{2019}t an NFS share\u{2019}s address.")),
                        };
                        let _ = tx.send(done);
                    });
                    let done = rx.await.unwrap_or_else(|_| Err("The NFS share couldn\u{2019}t be connected.".into()));
                    Message::Net(Net::Nfs(req, uri, done))
                });
            }
            None => {
                if uri == places::NETWORK {
                    // Show the NAS machines at once; GIO's list of other
                    // computers joins them when it comes. On a network with
                    // nothing answering Windows browsing it may never come
                    // (seen in the VM, 2026-11-19), so nothing waits for it.
                    let all = self.network_entries();
                    self.network_asked = Some(Instant::now());
                    self.arrive(PathBuf::from(places::NETWORK), all, hist, Some(LOOKING.into()));
                    self.pending = Some((req, PathBuf::from(places::NETWORK), Hist::Stay));
                }
                self.gio.send(Command::Open { req, uri });
            }
        }
        Task::none()
    }

    fn computer_entries(&self) -> Vec<Entry> {
        let mut all = vec![place_entry("File System".into(), PathBuf::from("/"), vec!["drive-harddisk".into()], "This computer\u{2019}s own disk")];
        for d in self.devices.iter().filter(|d| !d.network) {
            let path = match &d.root {
                Some(root) => root.clone(),
                None => PathBuf::from(format!("{}{}", places::VOLUME, d.key.trim_start_matches("volume:"))),
            };
            all.push(place_entry(d.name.clone(), path, d.icon.clone(), if d.mounted { "Drive" } else { "Drive, not opened yet" }));
        }
        all.push(place_entry("Network".into(), PathBuf::from(places::NETWORK), vec!["network-workgroup".into()], "Other computers"));
        all
    }

    fn network_entries(&self) -> Vec<Entry> {
        let mut nas: Vec<&nas::Nas> = self.found.nas.values().map(|(n, _)| n).collect();
        nas.sort_by_key(|n| n.name.to_lowercase());
        let hosts: HashSet<String> = nas.iter().flat_map(|n| [host_of(&n.uri()), n.name.to_lowercase()]).collect();
        let mut all: Vec<Entry> = nas.iter().map(|n| place_entry(n.name.clone(), PathBuf::from(n.uri()), vec!["network-server".into()], "FellowshipNAS")).collect();
        for item in &self.found.others {
            // A NAS also shows up as a plain Windows server: list it once.
            if hosts.contains(&host_of(&item.uri)) || hosts.contains(&item.name.to_lowercase()) {
                continue;
            }
            all.push(place_entry(item.name.clone(), PathBuf::from(&item.uri), item.icon.clone(), "Server"));
        }
        all
    }

    fn remote_entries(items: &[gvfs::RemoteItem], db: &mime::Database) -> Vec<Entry> {
        items
            .iter()
            .map(|it| {
                // Ordinary folders keep the Fellowship folder; servers and shares keep theirs.
                let plain_folder = it.is_dir && it.icon.first().is_some_and(|n| n == "folder" || n == "inode-directory");
                let icon = if plain_folder { Vec::new() } else { it.icon.clone() };
                Entry {
                    name: it.name.clone(),
                    path: PathBuf::from(&it.uri),
                    is_dir: it.is_dir,
                    is_link: false,
                    hidden: it.hidden || it.name.starts_with('.'),
                    size: it.size,
                    modified: None,
                    mime: if it.is_dir { mime::DIRECTORY.to_string() } else { db.guess(&it.name, false) },
                    items: Count::Place,
                    icon: if it.is_dir { icon } else { Vec::new() },
                    note: String::new(),
                }
            })
            .collect()
    }

    fn refresh_place(&mut self) {
        let uri = self.dir.to_string_lossy().into_owned();
        let all = match uri.as_str() {
            places::COMPUTER => self.computer_entries(),
            places::NETWORK => self.network_entries(),
            _ => return,
        };
        let names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
        tracing::info!(place = %uri, items = ?names, "place shown");
        let keep: Vec<String> = self.visible.iter().zip(&self.selected).filter(|(_, s)| **s).map(|(e, _)| e.name.clone()).collect();
        self.all = all;
        self.refilter(&keep);
    }

    pub fn net(&mut self, action: Net) -> Task<Message> {
        match action {
            Net::Gio(event) => self.gio_event(event),
            Net::Nas(event) => {
                match event {
                    nas::Event::Found(seen, found) => {
                        tracing::info!(name = %found.name, host = %found.host, "FellowshipNAS found");
                        self.found.nas.entry(found.name.clone()).or_insert_with(|| (found.clone(), HashSet::new())).1.insert(seen);
                    }
                    nas::Event::Lost(seen) => {
                        if let Some((_, where_)) = self.found.nas.get_mut(&seen.name) {
                            where_.remove(&seen);
                            if where_.is_empty() {
                                self.found.nas.remove(&seen.name);
                            }
                        }
                    }
                    nas::Event::Unavailable(why) => self.found.nas_unavailable = Some(why),
                }
                self.refresh_place();
                Task::none()
            }
            Net::OpenDevice(key) => match self.devices.iter().find(|d| d.key == key).and_then(|d| d.root.clone()) {
                Some(root) => self.go(root),
                None => {
                    let path = PathBuf::from(format!("{}{}", places::VOLUME, key.trim_start_matches("volume:")));
                    self.go(path)
                }
            },
            Net::Eject(key) => {
                // Step out of it first, so this window isn't what keeps it busy.
                if let Some(root) = self.devices.iter().find(|d| d.key == key).and_then(|d| d.root.clone()) {
                    if self.dir.starts_with(&root) {
                        let _ = self.go(PathBuf::from(places::COMPUTER));
                    }
                }
                self.gio.send(Command::Eject { key });
                Task::none()
            }
            Net::PasswordUser(v) => self.with_password(|p| p.user = v),
            Net::PasswordDomain(v) => self.with_password(|p| p.domain = v),
            Net::PasswordText(v) => self.with_password(|p| p.password = v),
            Net::PasswordAnonymous(v) => self.with_password(|p| p.anonymous = v),
            Net::PasswordRemember(v) => self.with_password(|p| p.remember = v),
            Net::PasswordAnswer(connect) => {
                let Some(p) = self.password.take() else { return Task::none() };
                let reply = match (connect, p.anonymous) {
                    (false, _) => PasswordReply::Cancel,
                    (true, true) => PasswordReply::Anonymous,
                    (true, false) => PasswordReply::User { user: p.user, domain: p.domain, password: p.password, remember: p.remember },
                };
                if connect {
                    self.notice(format!("Connecting to {}\u{2026}", p.ask.server));
                }
                self.gio.send(Command::Password { id: p.ask.id, reply });
                Task::none()
            }
            Net::Choose(choice) => {
                if let Some(q) = self.question.take() {
                    self.gio.send(Command::Choose { id: q.id, choice });
                }
                Task::none()
            }
            Net::ConnectOpen => {
                self.connect = Some(ConnectForm::default());
                iced::widget::operation::focus(CONNECT_SERVER_ID)
            }
            Net::ConnectService(service) => {
                if let Some(f) = &mut self.connect {
                    f.service = service;
                    f.error = None;
                }
                Task::none()
            }
            Net::ConnectField(field, v) => {
                if let Some(f) = &mut self.connect {
                    let slot = match field {
                        Field::Server => &mut f.server,
                        Field::Port => &mut f.port,
                        Field::Remote => &mut f.remote,
                        Field::User => &mut f.user,
                        Field::Domain => &mut f.domain,
                        Field::MountAt => &mut f.mount_at,
                        Field::BookmarkName => &mut f.bookmark_name,
                    };
                    *slot = v;
                    f.error = None;
                    if field == Field::MountAt {
                        // Emptied, it follows the share again.
                        f.mount_chosen = !f.mount_at.is_empty();
                    } else if matches!(field, Field::Server | Field::Remote) {
                        f.follow();
                    }
                }
                Task::none()
            }
            Net::ConnectSubmit => {
                let Some(f) = &mut self.connect else { return Task::none() };
                match f.uri() {
                    Ok(uri) => {
                        let mark = f.bookmark.then(|| crate::bookmarks::Bookmark {
                            uri: uri.clone(),
                            label: Some(f.bookmark_name.trim().to_string()).filter(|n| !n.is_empty()),
                        });
                        let form = self.connect.take();
                        self.notice(format!("Connecting to {}\u{2026}", uri.split('?').next().unwrap_or(&uri)));
                        let task = self.go(PathBuf::from(uri));
                        // Bookmarked once the share has opened, so a typo
                        // doesn't leave a bookmark that goes nowhere.
                        self.bookmark_on_connect = match (mark, &self.pending) {
                            (Some(m), Some((req, _, _))) => Some((*req, m)),
                            _ => None,
                        };
                        self.connecting = match (form, &self.pending) {
                            (Some(form), Some((req, _, _))) => Some((*req, form)),
                            _ => None,
                        };
                        task
                    }
                    Err(why) => {
                        f.error = Some(why);
                        Task::none()
                    }
                }
            }
            Net::Nfs(req, uri, done) => {
                self.gio.send(Command::Devices);
                self.gio_event(match done {
                    Ok(path) => gvfs::Event::Local { req, path },
                    Err(why) => gvfs::Event::Failed { req, uri, why },
                })
            }
            Net::ConnectVersion(v) => {
                if let Some(f) = &mut self.connect {
                    f.nfs_version = v;
                    f.error = None;
                }
                Task::none()
            }
            Net::ConnectSecure(on) => {
                if let Some(f) = &mut self.connect {
                    f.plain = !on;
                }
                Task::none()
            }
            Net::ConnectBrowse => Task::perform(nfs::choose_folder(), |got| Message::Net(Net::ConnectBrowsed(got))),
            Net::ConnectBrowsed(got) => {
                if let Some(f) = &mut self.connect {
                    match got {
                        Ok(Some(path)) => {
                            f.mount_at = short(&path);
                            f.mount_chosen = true;
                            f.error = None;
                        }
                        Ok(None) => {}
                        Err(why) => f.error = Some(why),
                    }
                }
                Task::none()
            }
            Net::ConnectCancel => {
                self.connect = None;
                Task::none()
            }
            Net::Properties(of) => self.place_properties(of),
            Net::ClosePlaceProps => {
                self.place_props = None;
                Task::none()
            }
            Net::ConnectBookmark(on) => {
                if let Some(f) = &mut self.connect {
                    f.bookmark = on;
                }
                Task::none()
            }
        }
    }

    fn with_password(&mut self, f: impl FnOnce(&mut PasswordPrompt)) -> Task<Message> {
        if let Some(p) = &mut self.password {
            f(p);
        }
        Task::none()
    }

    fn gio_event(&mut self, event: gvfs::Event) -> Task<Message> {
        match event {
            gvfs::Event::Devices(list) => {
                tracing::info!(count = list.len(), "devices");
                self.devices = list;
                // A drive that went away takes this window out with it.
                if !self.is_remote() && !self.dir.exists() {
                    self.notice(format!("\u{201c}{}\u{201d} isn\u{2019}t here any more.", crate::view::folder_name(&self.dir)));
                    return self.go(PathBuf::from(places::COMPUTER));
                }
                self.refresh_place();
                Task::none()
            }
            gvfs::Event::Local { req, path } => {
                let Some((asked, hist)) = self.take_pending(req) else {
                    self.take_connecting(req);
                    return Task::none();
                };
                let path = match self.place_share(req, &asked, path) {
                    Ok(path) => path,
                    Err(why) => {
                        self.forget_bookmark(req);
                        self.connect_failed(req, &why);
                        return Task::none();
                    }
                };
                let task = self.visit(path.clone(), hist);
                // Mounted, but the folder may still refuse to be read.
                if self.dir == path {
                    self.take_connecting(req);
                    self.connected(req);
                } else {
                    let why = match &self.notice {
                        Some((words, _)) => words.clone(),
                        None => format!("Couldn\u{2019}t open \u{201c}{}\u{201d}.", asked.display()),
                    };
                    self.forget_bookmark(req);
                    self.connect_failed(req, &why);
                }
                task
            }
            gvfs::Event::Listed { req, uri, items, note } => {
                let Some((asked, hist)) = self.take_pending(req) else { return Task::none() };
                tracing::info!(%uri, items = items.len(), "listed");
                if asked == std::path::Path::new(places::NETWORK) {
                    self.network_asked = None;
                    self.found.others = items;
                    let all = self.network_entries();
                    self.arrive(asked, all, hist, None);
                } else {
                    let all = Self::remote_entries(&items, &self.mime);
                    self.arrive(PathBuf::from(uri), all, hist, note);
                }
                self.take_connecting(req);
                self.connected(req);
                Task::none()
            }
            gvfs::Event::Failed { req, uri, why } => {
                self.forget_bookmark(req);
                let Some((asked, hist)) = self.take_pending(req) else {
                    self.take_connecting(req);
                    return Task::none();
                };
                tracing::info!(%uri, %why, "couldn't open");
                if self.connect_failed(req, &why) {
                    return Task::none();
                }
                if asked == std::path::Path::new(places::NETWORK) {
                    self.network_asked = None;
                    // The NAS machines can still be listed; say why the rest can't.
                    self.found.others.clear();
                    let all = self.network_entries();
                    let note = format!("Other computers can\u{2019}t be listed: {why}");
                    self.arrive(asked, all, hist, Some(note));
                } else if !why.is_empty() {
                    self.notice(why);
                }
                Task::none()
            }
            gvfs::Event::AskPassword(ask) => {
                tracing::info!(server = %ask.server, user = %ask.user, "password asked");
                self.password = Some(PasswordPrompt {
                    user: if ask.user.is_empty() { std::env::var("USER").unwrap_or_default() } else { ask.user.clone() },
                    domain: ask.domain.clone(),
                    password: String::new(),
                    anonymous: false,
                    // Remember network-share passwords for the session (Chris,
                    // 2026-11-19), but never default to caching encrypted-volume
                    // passphrases in plaintext.
                    remember: !ask.server.starts_with("volume:"),
                    ask,
                });
                iced::widget::operation::focus(PASSWORD_ID)
            }
            gvfs::Event::AskQuestion { id, message, choices } => {
                self.question = Some(Question { id, message, choices });
                Task::none()
            }
            gvfs::Event::AskDone { id } => {
                if self.password.as_ref().is_some_and(|p| p.ask.id == id) {
                    self.password = None;
                }
                if self.question.as_ref().is_some_and(|q| q.id == id) {
                    self.question = None;
                }
                Task::none()
            }
            gvfs::Event::Notice(words) => {
                self.notice(words);
                Task::none()
            }
            gvfs::Event::FsInfo(info) => {
                self.fs_info(info);
                Task::none()
            }
        }
    }

    fn take_pending(&mut self, req: u64) -> Option<(PathBuf, Hist)> {
        match &self.pending {
            Some((r, _, _)) if *r == req => self.pending.take().map(|(_, d, h)| (d, h)),
            _ => None,
        }
    }

    /// The folder a share GVfs opened shows in (`links`): the one chosen in
    /// Connect to Server, now or before, else `~/Network/NAME`.
    fn place_share(&self, req: u64, asked: &Path, path: PathBuf) -> Result<PathBuf, String> {
        let Some(root) = places::gvfs_root(&path) else { return Ok(path) };
        links::reload();
        let form = self.connecting.as_ref().filter(|(r, _)| *r == req).map(|(_, f)| f);
        let asked = asked.to_string_lossy();
        let chosen = match form {
            Some(f) => f.chosen_place()?,
            None => links::chosen(&asked).filter(|at| at.is_absolute()),
        };
        let under = |at: &Path, target: &Path| path.strip_prefix(target).map(|rest| if rest.as_os_str().is_empty() { at.to_path_buf() } else { at.join(rest) }).unwrap_or_else(|_| path.clone());
        if let Some(at) = chosen {
            return match links::add(&at, &path) {
                Ok(()) => {
                    if form.is_some() {
                        links::remember(&asked, Some(&at));
                    }
                    Ok(at)
                }
                Err(why) if form.is_some() => Err(why),
                Err(why) => {
                    tracing::warn!("{why}");
                    Ok(path)
                }
            };
        }
        if form.is_some() {
            links::remember(&asked, None);
        }
        // The folder asked for in the dialog; browsing, the whole share.
        let target = if form.is_some() { path.clone() } else { root.clone() };
        let have = links::all().into_iter().find(|l| l.target.as_ref().is_some_and(|t| if form.is_some() { *t == target } else { path.starts_with(t) }));
        if let Some(Link { at, target: Some(t), .. }) = have {
            if links::add(&at, &t).is_ok() {
                return Ok(under(&at, &t));
            }
        }
        let label = places::gvfs_label(&root.file_name().unwrap_or_default().to_string_lossy());
        let (share, server) = label.split_once(" on ").unwrap_or((&label, &label));
        let name = match target.file_name() {
            Some(n) if target != root => n.to_string_lossy().into_owned(),
            _ => share.to_string(),
        };
        let at = links::usual_place(&name, server);
        match links::add(&at, &target) {
            Ok(()) => Ok(under(&at, &target)),
            Err(why) => {
                tracing::warn!("{why}");
                Ok(path)
            }
        }
    }

    /// The Connect to Server form this request came from, if it did.
    fn take_connecting(&mut self, req: u64) -> Option<ConnectForm> {
        self.connecting.take_if(|(r, _)| *r == req).map(|(_, form)| form)
    }

    fn forget_bookmark(&mut self, req: u64) {
        self.bookmark_on_connect.take_if(|(r, _)| *r == req);
    }

    /// Connect to Server didn't get there: bring its dialog back as it was
    /// filled in, with the reason. Says whether the request was the dialog's.
    fn connect_failed(&mut self, req: u64, why: &str) -> bool {
        let Some(form) = self.take_connecting(req) else { return false };
        if why.is_empty() {
            // Cancelled at the password prompt, or GVfs already said why.
            self.notice("Not connected.");
        } else if self.connect.is_some() {
            // Already filling in another one: leave that alone.
            self.notice(why);
        } else {
            self.notice = None;
            self.connect = Some(form.failed(why));
        }
        true
    }

    /// Network's own listing hasn't answered in a while: say so rather than
    /// "looking" for ever (checked once a second).
    pub fn network_waited(&mut self) {
        let long = self.network_asked.is_some_and(|t| t.elapsed().as_secs() >= 12);
        if long && self.dir == Path::new(places::NETWORK) && self.remote_note.as_deref() == Some(LOOKING) {
            tracing::info!("network listing hasn't answered");
            self.remote_note = Some(NO_ANSWER.into());
        }
    }

    /// A share asked for by Connect to Server with "Add bookmark" opened.
    fn connected(&mut self, req: u64) {
        if self.bookmark_on_connect.as_ref().is_some_and(|(r, _)| *r == req) {
            if let Some((_, mark)) = self.bookmark_on_connect.take() {
                self.add_bookmark(mark);
            }
        }
    }

    /// Mounted shares, for the side pane's Network section.
    pub fn shares(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|d| d.network)
    }

    pub fn drives(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|d| !d.network)
    }
}

pub const PASSWORD_ID: &str = "password";
const LOOKING: &str = "Looking for other computers on the network\u{2026}";
const NO_ANSWER: &str = "No other computers have answered. FellowshipNAS machines are listed as soon as they\u{2019}re found; Connect to Server reaches any other by name.";
pub const CONNECT_SERVER_ID: &str = "connect-server";

#[cfg(test)]
mod tests {
    use super::*;

    fn form(service: Service) -> ConnectForm {
        ConnectForm { service, server: "nas.local".into(), ..Default::default() }
    }

    #[test]
    fn connect_builds_locations() {
        let mut f = form(Service::Windows);
        f.remote = "Media/Films/2024".into();
        f.user = "chris".into();
        f.domain = "HOME".into();
        assert_eq!(f.uri().unwrap(), "smb://HOME;chris@nas.local/Media/Films/2024/");
        // The same answers for another kind: what it doesn't use is left out.
        f.service = Service::Nfs;
        assert_eq!(f.uri().unwrap(), "nfs://nas.local/Media/Films/2024");
        f.service = Service::Ssh;
        f.port = "2222".into();
        assert_eq!(f.uri().unwrap(), "sftp://chris@nas.local:2222/Media/Films/2024/");
        f.service = Service::Windows;
        assert_eq!(f.uri().unwrap(), "smb://HOME;chris@nas.local/Media/Films/2024/", "a port typed for SSH");
        let f = form(Service::Ftp);
        assert_eq!(f.uri().unwrap(), "ftp://nas.local/");
        let mut f = form(Service::WebDav);
        f.remote = "/My Files/".into();
        assert_eq!(f.uri().unwrap(), "davs://nas.local/My%20Files/");
        f.plain = true;
        assert_eq!(f.uri().unwrap(), "dav://nas.local/My%20Files/");
        f.port = "eighty".into();
        assert!(f.uri().is_err());
        let mut f = form(Service::Ssh);
        f.server = "fe80::1".into();
        assert_eq!(f.uri().unwrap(), "sftp://[fe80::1]/");
    }

    #[test]
    fn mount_at_is_the_same_for_all() {
        for service in Service::ALL {
            let mut f = form(service);
            f.follow();
            assert!(f.mount_at.ends_with("/nas.local"), "{service}");
            f.remote = "/mnt/tank/Strider Test Share/".into();
            f.follow();
            assert_eq!(f.mount_at, "~/Network/Strider Test Share", "{service}");
            assert_eq!(f.chosen_place(), Ok(None), "{service}");
            f.mount_at = "~/films/".into();
            f.mount_chosen = true;
            f.follow();
            assert_eq!(f.chosen_place(), Ok(Some(places::home().join("films"))), "{service}");
            f.mount_at = "films".into();
            assert!(f.uri().is_err(), "{service}");
        }
        let mut f = form(Service::Nfs);
        assert!(f.uri().is_err(), "nothing to mount");
        f.remote = "mnt/media".into();
        f.mount_at = "/home/chris/films".into();
        f.mount_chosen = true;
        f.nfs_version = nfs::Version::Three;
        assert_eq!(f.uri().unwrap(), "nfs://nas.local/mnt/media?at=/home/chris/films&version=3");
    }

    #[test]
    fn a_failed_connect_keeps_its_answers() {
        let mut f = form(Service::Windows);
        f.remote = "Media/nope".into();
        f.bookmark = true;
        let uri = f.uri().unwrap();
        let back = f.failed("No such file or directory");
        assert_eq!(back.error.as_deref(), Some("No such file or directory"));
        assert_eq!(back.uri().unwrap(), uri);
        assert!(back.bookmark);
    }

    #[test]
    fn hosts_match_across_adverts() {
        assert_eq!(host_of("smb://NAS.local/"), "nas");
        assert_eq!(host_of("smb://chris@nas:445/media"), "nas");
    }
}
