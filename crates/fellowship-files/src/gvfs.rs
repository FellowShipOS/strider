//! Drives and network places through GIO (milestone 3; Chris, 2026-11-19:
//! "GIO / GVfs"), the way Nemo and the GTK file dialogs reach them.
//!
//! GIO wants a main loop of its own, so it runs on one thread here: the
//! window sends it `Command`s and hears back `Event`s. A share mounted
//! through GVfs's FUSE bridge is an ordinary folder on disk, so Strider's own
//! copy, move, Trash and undo work on it unchanged; what isn't on disk
//! (the network, a server's list of shares) is listed through GIO instead.
//!
//! Passwords: "Remember until logout" keeps a password in a file only its
//! owner can read under `$XDG_RUNTIME_DIR`, which is emptied at logout. The
//! login keyring that would remember them for good isn't built yet (Chris,
//! 2026-11-19: "Session only for now").

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gio::glib;
use gio::prelude::*;
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// A drive, a volume on it, or a mount with neither (a network share).
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// How the window names it back: `volume:/dev/sdb1`, `mount:smb://…`.
    pub key: String,
    pub name: String,
    pub icon: Vec<String>,
    /// Where it is on disk, once mounted.
    pub root: Option<PathBuf>,
    pub mounted: bool,
    pub can_mount: bool,
    pub can_eject: bool,
    pub can_unmount: bool,
    /// A share on another machine rather than a drive in this one.
    pub network: bool,
    /// The mount's own URI (`smb://nas.local/media/`, `file:///media/…`), once mounted.
    pub uri: Option<String>,
    /// `/dev/sdb1`, for a drive.
    pub unix_device: Option<String>,
    /// The drive it's on: "SanDisk Ultra".
    pub drive: Option<String>,
}

/// How full a drive or share is, from GIO's file system info.
#[derive(Debug, Clone, Default)]
pub struct FsInfo {
    /// What was asked: a path or a URI.
    pub target: String,
    pub size: u64,
    pub used: u64,
    pub free: u64,
    /// "ext4", "vfat", "cifs"…
    pub kind: String,
    pub readonly: bool,
    pub error: Option<String>,
}

/// Something in a place GIO lists but that isn't a folder on disk.
#[derive(Debug, Clone)]
pub struct RemoteItem {
    pub name: String,
    pub uri: String,
    pub icon: Vec<String>,
    /// Opens as a place (a folder, a server, a share), not in an app.
    pub is_dir: bool,
    pub hidden: bool,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct PasswordAsk {
    pub id: u64,
    pub message: String,
    pub user: String,
    pub domain: String,
    pub need_user: bool,
    pub need_domain: bool,
    pub anonymous_ok: bool,
    /// The share that asked: `smb://nas.local`.
    pub server: String,
}

#[derive(Debug, Clone)]
pub enum Event {
    Devices(Vec<Device>),
    /// The place asked for (`req`) is a folder on disk: open it there.
    Local { req: u64, path: PathBuf },
    /// The place asked for, listed through GIO; `note` says why it isn't an
    /// ordinary folder when it ought to be.
    Listed { req: u64, uri: String, items: Vec<RemoteItem>, note: Option<String> },
    Failed { req: u64, uri: String, why: String },
    AskPassword(PasswordAsk),
    AskQuestion { id: u64, message: String, choices: Vec<String> },
    /// An operation stopped asking (cancelled from elsewhere, or over).
    AskDone { id: u64 },
    Notice(String),
    FsInfo(FsInfo),
}

#[derive(Debug, Clone)]
pub enum PasswordReply {
    Cancel,
    Anonymous,
    User { user: String, domain: String, password: String, remember: bool },
}

#[derive(Debug, Clone)]
pub enum Command {
    /// Open a place by URI: mount it if needed, then say where it is.
    Open { req: u64, uri: String },
    /// Mount a drive's volume, then say where it is.
    MountDevice { req: u64, key: String },
    /// Eject a drive, or disconnect a share.
    Eject { key: String },
    Password { id: u64, reply: PasswordReply },
    Choose { id: u64, choice: Option<i32> },
    /// Open files (by URI) in an app, by its desktop id.
    Launch { app: String, uris: Vec<String> },
    /// Open a file that isn't on disk in its usual app.
    OpenUri(String),
    /// Look at what's connected again: an NFS share just was.
    Devices,
    /// How big and how full a drive or share is (a path or a URI).
    FsInfo(String),
}

pub const FUSE_NOTE: &str = "This share isn\u{2019}t an ordinary folder because GVfs\u{2019}s FUSE bridge (gvfs-fuse) isn\u{2019}t installed: you can look, but not copy, move or rename here.";

/// The window's handle on the GIO thread.
#[derive(Clone)]
pub struct Gio {
    ctx: glib::MainContext,
}

impl std::fmt::Debug for Gio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Gio")
    }
}

impl Gio {
    pub fn start() -> (Gio, UnboundedReceiver<Event>) {
        let (tx, rx) = unbounded();
        // GLib's global default context, not one of our own: GVfs finishes
        // some of its work there (connecting to a share's backend once it's
        // mounted), and nothing else in Strider runs it, so a private
        // context left those answers waiting for ever (found in the VM,
        // 2026-11-19). This thread owns it from here on.
        let ctx = glib::MainContext::default();
        let own = ctx.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("gio".into()).spawn(move || {
            let _ = own.with_thread_default(|| {
                let _ = ready_tx.send(());
                let monitor = gio::VolumeMonitor::get();
                STATE.with(|s| {
                    *s.borrow_mut() = Some(State { tx, monitor: monitor.clone(), asking: HashMap::new(), next_op: 0, refresh_queued: false })
                });
                watch(&monitor);
                send_devices();
                glib::MainLoop::new(Some(&own), false).run();
            });
        });
        match spawned {
            // Until the thread owns the context, a command sent from the
            // window would run on the window's thread instead.
            Ok(_) => {
                let _ = ready_rx.recv_timeout(std::time::Duration::from_secs(5));
            }
            Err(e) => tracing::warn!("couldn't start the GIO thread: {e}"),
        }
        (Gio { ctx }, rx)
    }

    pub fn send(&self, command: Command) {
        self.ctx.invoke(move || handle(command));
    }
}

struct State {
    tx: UnboundedSender<Event>,
    monitor: gio::VolumeMonitor,
    /// Operations waiting for the person to answer.
    asking: HashMap<u64, (gio::MountOperation, Rc<OpInfo>)>,
    next_op: u64,
    refresh_queued: bool,
}

/// What one mount operation knows about itself.
struct OpInfo {
    id: u64,
    server: String,
    /// A remembered password was offered once already.
    tried_saved: Cell<bool>,
    /// Remember this once the mount works.
    remember: RefCell<Option<Saved>>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

fn emit(event: Event) {
    with_state(|s| {
        let _ = s.tx.unbounded_send(event);
    });
}

fn watch(m: &gio::VolumeMonitor) {
    m.connect_drive_connected(|_, _| queue_devices());
    m.connect_drive_disconnected(|_, _| queue_devices());
    m.connect_drive_changed(|_, _| queue_devices());
    m.connect_volume_added(|_, _| queue_devices());
    m.connect_volume_removed(|_, _| queue_devices());
    m.connect_volume_changed(|_, _| queue_devices());
    m.connect_mount_added(|_, _| queue_devices());
    m.connect_mount_removed(|_, _| {
        // Disconnected, here or by another program: its folder goes too.
        std::thread::spawn(|| crate::links::tidy(false));
        queue_devices();
    });
    m.connect_mount_changed(|_, _| queue_devices());
}

/// Several changes arrive together when a drive is plugged in: send one list.
fn queue_devices() {
    let queued = with_state(|s| std::mem::replace(&mut s.refresh_queued, true)).unwrap_or(true);
    if !queued {
        glib::idle_add_local_once(|| {
            with_state(|s| s.refresh_queued = false);
            send_devices();
        });
    }
}

fn send_devices() {
    if let Some(list) = with_state(|s| devices(&s.monitor)) {
        emit(Event::Devices(list));
    }
}

fn icon_names(icon: Option<gio::Icon>, fallback: &str) -> Vec<String> {
    let mut names: Vec<String> = icon
        .and_then(|i| i.downcast::<gio::ThemedIcon>().ok())
        .map(|t| t.names().iter().map(|n| n.to_string()).collect())
        .unwrap_or_default();
    names.push(fallback.to_string());
    names
}

fn volume_key(v: &gio::Volume) -> String {
    let id = v.identifier("unix-device").or_else(|| v.identifier("uuid")).or_else(|| v.uuid()).map(|s| s.to_string()).unwrap_or_else(|| v.name().to_string());
    format!("volume:{id}")
}

fn mount_key(m: &gio::Mount) -> String {
    format!("mount:{}", m.root().uri())
}

fn from_volume(v: &gio::Volume, drive: Option<&gio::Drive>) -> Device {
    let mount = v.get_mount();
    let root = mount.as_ref().and_then(|m| m.root().path());
    Device {
        uri: mount.as_ref().map(|m| m.root().uri().to_string()),
        unix_device: v.identifier("unix-device").map(|s| s.to_string()),
        drive: drive.map(|d| d.name().to_string()),
        key: volume_key(v),
        name: v.name().to_string(),
        icon: icon_names(Some(v.icon()), "drive-removable-media"),
        mounted: mount.is_some(),
        root,
        can_mount: v.can_mount(),
        can_eject: v.can_eject() || drive.is_some_and(|d| d.can_eject()),
        can_unmount: mount.as_ref().is_some_and(|m| m.can_unmount()),
        network: false,
    }
}

fn from_mount(m: &gio::Mount) -> Device {
    let root = m.root();
    let network = root.uri_scheme().is_some_and(|s| s != "file");
    Device {
        uri: Some(root.uri().to_string()),
        unix_device: None,
        drive: m.drive().map(|d| d.name().to_string()),
        key: mount_key(m),
        name: m.name().to_string(),
        icon: icon_names(Some(m.icon()), if network { "folder-remote" } else { "drive-harddisk" }),
        root: root.path(),
        mounted: true,
        can_mount: false,
        can_eject: m.can_eject(),
        can_unmount: m.can_unmount(),
        network,
    }
}

fn devices(m: &gio::VolumeMonitor) -> Vec<Device> {
    let mut out = Vec::new();
    for drive in m.connected_drives() {
        for v in drive.volumes() {
            out.push(from_volume(&v, Some(&drive)));
        }
    }
    for v in m.volumes() {
        if v.drive().is_none() {
            out.push(from_volume(&v, None));
        }
    }
    for mount in m.mounts() {
        if mount.volume().is_none() && !mount.is_shadowed() {
            out.push(from_mount(&mount));
        }
    }
    // NFS shares connected here are ours to disconnect. GIO lists those in
    // some places (as drives) and not in others.
    let nfs = crate::nfs::devices();
    crate::links::reload();
    let links = crate::links::all();
    for d in out.iter_mut().filter(|d| d.network) {
        // Opened where it's shown, rather than in GVfs's own folder.
        let link = d.root.as_ref().and_then(|root| links.iter().find(|l| l.target.as_ref().is_some_and(|t| t.starts_with(root))));
        if let Some(l) = link {
            d.root = Some(l.at.clone());
        }
    }
    out.retain(|d| d.root.is_none() || !nfs.iter().any(|n| n.root == d.root));
    out.extend(nfs);
    out
}

/// `smb://WORKGROUP;chris@nas.local:445/media/x` → `smb://nas.local:445`: what
/// a remembered password is filed under.
pub fn server_of(uri: &str) -> String {
    let Some((scheme, rest)) = uri.split_once("://") else { return uri.to_string() };
    let host = rest.split('/').next().unwrap_or("");
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    format!("{}://{}", scheme.to_lowercase(), host.to_lowercase())
}

fn new_op(uri: &str) -> gio::MountOperation {
    let op = gio::MountOperation::new();
    let id = with_state(|s| {
        s.next_op += 1;
        s.next_op
    })
    .unwrap_or(0);
    let info = Rc::new(OpInfo { id, server: server_of(uri), tried_saved: Cell::new(false), remember: RefCell::new(None) });
    let asked = info.clone();
    op.connect_ask_password(move |op, message, user, domain, flags| {
        // GIO's own handler runs after this one and queues an "unhandled"
        // reply on the default context, which this thread runs: left alone,
        // it answered for the person before they could, and the mount
        // failed ("Invalid argument", seen in the VM, 2026-11-19). GTK's
        // dialogs override it the same way.
        op.stop_signal_emission_by_name("ask-password");
        let info = asked.clone();
        if !info.tried_saved.replace(true) {
            if let Some(saved) = passwords::load(&info.server) {
                op.set_username(Some(&saved.user));
                op.set_domain(Some(&saved.domain));
                op.set_password(Some(&saved.password));
                op.set_password_save(gio::PasswordSave::Never);
                op.reply(gio::MountOperationResult::Handled);
                return;
            }
        } else {
            // Asked again: what was remembered didn't work.
            passwords::forget(&info.server);
        }
        let ask = PasswordAsk {
            id: info.id,
            message: message.to_string(),
            user: user.to_string(),
            domain: domain.to_string(),
            need_user: flags.contains(gio::AskPasswordFlags::NEED_USERNAME),
            need_domain: flags.contains(gio::AskPasswordFlags::NEED_DOMAIN),
            anonymous_ok: flags.contains(gio::AskPasswordFlags::ANONYMOUS_SUPPORTED),
            server: info.server.clone(),
        };
        with_state(|s| s.asking.insert(info.id, (op.clone(), info.clone())));
        emit(Event::AskPassword(ask));
    });
    // A question with choices: an unknown server key, a busy drive.
    for signal in ["ask-question", "show-processes"] {
        let info = info.clone();
        op.connect_local(signal, false, move |values| {
            let op = values.first()?.get::<gio::MountOperation>().ok()?;
            op.stop_signal_emission_by_name(signal);
            let message = values.get(1).and_then(|v| v.get::<String>().ok()).unwrap_or_default();
            let choices = values.last().and_then(|v| v.get::<Vec<String>>().ok()).unwrap_or_default();
            with_state(|s| s.asking.insert(info.id, (op.clone(), info.clone())));
            emit(Event::AskQuestion { id: info.id, message, choices });
            None
        });
    }
    let done = info.clone();
    op.connect_aborted(move |_| {
        with_state(|s| s.asking.remove(&done.id));
        emit(Event::AskDone { id: done.id });
    });
    // Kept with the operation, so `mounted` can find it. Only `info_of`
    // reads it back, with the same type.
    unsafe { op.set_data("strider-info", info) };
    op
}

fn info_of(op: &gio::MountOperation) -> Option<Rc<OpInfo>> {
    unsafe { op.data::<Rc<OpInfo>>("strider-info").map(|p| p.as_ref().clone()) }
}

/// A mount that failed or was cancelled: any question it put up goes away,
/// since answering it would go nowhere (seen in the VM, 2026-11-19).
fn gave_up(op: &gio::MountOperation) {
    if let Some(info) = info_of(op) {
        with_state(|s| s.asking.remove(&info.id));
        emit(Event::AskDone { id: info.id });
    }
}

/// After a mount works: keep the password if asked to, and stop asking.
fn mounted(op: &gio::MountOperation) {
    if let Some(info) = info_of(op) {
        if let Some(saved) = info.remember.borrow_mut().take() {
            passwords::save(&info.server, &saved);
        }
        with_state(|s| s.asking.remove(&info.id));
        emit(Event::AskDone { id: info.id });
    }
}

fn handle(command: Command) {
    match command {
        Command::Open { req, uri } => {
            glib::MainContext::ref_thread_default().spawn_local(async move {
                let event = open(req, uri).await;
                emit(event);
            });
        }
        Command::MountDevice { req, key } => {
            glib::MainContext::ref_thread_default().spawn_local(async move {
                let event = mount_device(req, key).await;
                emit(event);
            });
        }
        Command::Eject { key } => {
            glib::MainContext::ref_thread_default().spawn_local(async move {
                if let Some(words) = eject(key).await {
                    emit(Event::Notice(words));
                }
                send_devices();
            });
        }
        Command::Password { id, reply } => {
            let Some((op, info)) = with_state(|s| s.asking.remove(&id)).flatten() else { return };
            match reply {
                PasswordReply::Cancel => op.reply(gio::MountOperationResult::Aborted),
                PasswordReply::Anonymous => {
                    op.set_anonymous(true);
                    op.reply(gio::MountOperationResult::Handled);
                }
                PasswordReply::User { user, domain, password, remember } => {
                    op.set_anonymous(false);
                    op.set_username(Some(&user));
                    op.set_domain(Some(&domain));
                    op.set_password(Some(&password));
                    op.set_password_save(gio::PasswordSave::Never);
                    *info.remember.borrow_mut() = remember.then_some(Saved { user, domain, password });
                    op.reply(gio::MountOperationResult::Handled);
                }
            }
        }
        Command::Choose { id, choice } => {
            let Some((op, _)) = with_state(|s| s.asking.remove(&id)).flatten() else { return };
            match choice {
                Some(c) => {
                    op.set_choice(c);
                    op.reply(gio::MountOperationResult::Handled);
                }
                None => op.reply(gio::MountOperationResult::Aborted),
            }
        }
        Command::Launch { app, uris } => {
            let Some(info) = gio::DesktopAppInfo::new(&app) else {
                emit(Event::Notice(format!("The app \u{201c}{app}\u{201d} isn\u{2019}t installed any more.")));
                return;
            };
            let refs: Vec<&str> = uris.iter().map(String::as_str).collect();
            if let Err(e) = info.launch_uris(&refs, None::<&gio::AppLaunchContext>) {
                emit(Event::Notice(format!("{} couldn\u{2019}t open it: {}", info.name(), e.message())));
            }
        }
        Command::OpenUri(uri) => {
            if let Err(e) = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>) {
                emit(Event::Notice(format!("Couldn\u{2019}t open it: {}", e.message())));
            }
        }
        Command::Devices => send_devices(),
        Command::FsInfo(target) => {
            glib::MainContext::ref_thread_default().spawn_local(async move {
                let file = if target.starts_with('/') { gio::File::for_path(&target) } else { gio::File::for_uri(&target) };
                let info = match file.query_filesystem_info_future("filesystem::*", glib::Priority::DEFAULT).await {
                    Ok(i) => {
                        let size = i.attribute_uint64("filesystem::size");
                        let free = i.attribute_uint64("filesystem::free");
                        let used = if i.has_attribute("filesystem::used") { i.attribute_uint64("filesystem::used") } else { size.saturating_sub(free) };
                        FsInfo {
                            target,
                            size,
                            used,
                            free,
                            kind: i.attribute_string("filesystem::type").map(|s| s.to_string()).unwrap_or_default(),
                            readonly: i.boolean("filesystem::readonly"),
                            error: None,
                        }
                    }
                    Err(e) => FsInfo { error: Some(e.message().to_string()), target, ..Default::default() },
                };
                emit(Event::FsInfo(info));
            });
        }
    }
}

/// GIO's wording, or plainer words for the ones people meet.
fn explain(uri: &str, e: &glib::Error) -> String {
    let scheme = uri.split("://").next().unwrap_or("");
    if e.matches(gio::IOErrorEnum::NotSupported) {
        let what = match scheme {
            "network" => "Browsing the network",
            "smb" => "Windows shares (SMB)",
            "sftp" | "ssh" => "SSH (SFTP) servers",
            "ftp" | "ftps" => "FTP servers",
            "dav" | "davs" => "WebDAV servers",
            _ => "This kind of location",
        };
        return format!("{what} needs GVfs\u{2019}s network backends (the gvfs-backends package), which aren\u{2019}t installed.");
    }
    if e.matches(gio::IOErrorEnum::FailedHandled) || e.matches(gio::IOErrorEnum::Cancelled) {
        return String::new();
    }
    if e.matches(gio::IOErrorEnum::NotFound) {
        return format!("Couldn\u{2019}t find \u{201c}{uri}\u{201d}. Check the spelling of the share and folder names.");
    }
    format!("Couldn\u{2019}t open \u{201c}{uri}\u{201d}: {}", e.message())
}

/// A share GIO listed that has no FUSE folder: it can be looked at, not
/// changed. Servers and the network have none either, and need no note.
fn note_for(file: &gio::File) -> Option<String> {
    let uri = file.uri();
    let share_or_deeper = uri.split_once("://").is_some_and(|(_, rest)| rest.trim_end_matches('/').contains('/'));
    (file.path().is_none() && share_or_deeper).then(|| FUSE_NOTE.to_string())
}

async fn open(req: u64, uri: String) -> Event {
    let mut uri = uri;
    let asked = uri.clone();
    let failed = |why: String| Event::Failed { req, uri: asked.clone(), why };
    // A few rounds: a shortcut leads to a server, a mount makes a share a folder.
    for _ in 0..5 {
        let file = gio::File::for_uri(&uri);
        tracing::info!(%uri, "asking GIO");
        // Never stat the FUSE path here: for a backend that doesn't answer
        // (Debian's network:/// on a quiet network did that in the VM,
        // 2026-11-19) the stat blocks, and with it this thread and every
        // later request. GIO's own asynchronous answer says what it is.
        match file.query_info_future("standard::type,standard::target-uri", gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT).await {
            Ok(info) if info.file_type() == gio::FileType::Directory && file.path().is_some() => {
                let path = file.path().unwrap_or_default();
                tracing::info!(%uri, path = %path.display(), "GIO: a folder on disk");
                return Event::Local { req, path };
            }
            Ok(info) => match info.file_type() {
                gio::FileType::Mountable => {
                    let op = new_op(&uri);
                    match file.mount_mountable_future(gio::MountMountFlags::NONE, Some(&op)).await {
                        Ok(target) => {
                            mounted(&op);
                            uri = target.uri().to_string();
                            continue;
                        }
                        Err(e) => {
                            gave_up(&op);
                            return failed(explain(&uri, &e));
                        }
                    }
                }
                gio::FileType::Shortcut => match info.attribute_string("standard::target-uri") {
                    Some(target) => {
                        uri = target.to_string();
                        continue;
                    }
                    None => return failed(format!("\u{201c}{uri}\u{201d} leads nowhere.")),
                },
                _ => {}
            },
            Err(e) if e.matches(gio::IOErrorEnum::NotMounted) => {
                tracing::info!(%uri, "GIO: mounting");
                let op = new_op(&uri);
                match file.mount_enclosing_volume_future(gio::MountMountFlags::NONE, Some(&op)).await {
                    Ok(()) => {
                        mounted(&op);
                        continue;
                    }
                    Err(e) if e.matches(gio::IOErrorEnum::AlreadyMounted) => gave_up(&op),
                    Err(e) => {
                        gave_up(&op);
                        return failed(explain(&uri, &e));
                    }
                }
            }
            Err(e) => return failed(explain(&uri, &e)),
        }
        return match list(&file).await {
            Ok(items) => Event::Listed { req, uri: file.uri().to_string(), items, note: note_for(&file) },
            Err(e) => failed(explain(&uri, &e)),
        };
    }
    failed(format!("Couldn\u{2019}t open \u{201c}{uri}\u{201d}: it kept leading somewhere else."))
}

async fn list(file: &gio::File) -> Result<Vec<RemoteItem>, glib::Error> {
    let attributes = "standard::name,standard::display-name,standard::type,standard::icon,standard::target-uri,standard::is-hidden,standard::size";
    let found = file.enumerate_children_future(attributes, gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT).await?;
    let mut items = Vec::new();
    loop {
        let batch = found.next_files_future(200, glib::Priority::DEFAULT).await?;
        if batch.is_empty() {
            break;
        }
        for info in batch {
            let kind = info.file_type();
            let uri = match info.attribute_string("standard::target-uri") {
                Some(t) if kind != gio::FileType::Regular => t.to_string(),
                _ => file.child(info.name()).uri().to_string(),
            };
            let fallback = if kind == gio::FileType::Regular { "text-x-generic" } else { "folder-remote" };
            items.push(RemoteItem {
                name: info.display_name().to_string(),
                uri,
                icon: icon_names(info.icon(), fallback),
                is_dir: matches!(kind, gio::FileType::Directory | gio::FileType::Mountable | gio::FileType::Shortcut),
                hidden: info.has_attribute("standard::is-hidden") && info.is_hidden(),
                size: if info.has_attribute("standard::size") { info.size().max(0) as u64 } else { 0 },
            });
        }
    }
    Ok(items)
}

fn find_volume(key: &str) -> Option<gio::Volume> {
    with_state(|s| s.monitor.volumes().into_iter().find(|v| volume_key(v) == key)).flatten()
}

fn find_mount(key: &str) -> Option<gio::Mount> {
    with_state(|s| s.monitor.mounts().into_iter().find(|m| mount_key(m) == key)).flatten()
}

async fn mount_device(req: u64, key: String) -> Event {
    let failed = |why: String| Event::Failed { req, uri: key.clone(), why };
    let Some(volume) = find_volume(&key) else { return failed("That drive isn\u{2019}t here any more.".into()) };
    if volume.get_mount().is_none() {
        let op = new_op(&key);
        if let Err(e) = volume.mount_future(gio::MountMountFlags::NONE, Some(&op)).await {
            gave_up(&op);
            if !e.matches(gio::IOErrorEnum::FailedHandled) {
                return failed(format!("Couldn\u{2019}t open \u{201c}{}\u{201d}: {}", volume.name(), e.message()));
            }
            return failed(String::new());
        }
        mounted(&op);
    }
    match volume.get_mount().and_then(|m| m.root().path()) {
        Some(path) => Event::Local { req, path },
        None => failed(format!("\u{201c}{}\u{201d} is connected but isn\u{2019}t a folder on this computer.", volume.name())),
    }
}

/// Eject a drive, or disconnect a share. Returns what to tell the person.
async fn eject(key: String) -> Option<String> {
    if let Some(at) = key.strip_prefix(crate::nfs::KEY) {
        let at = PathBuf::from(at);
        let name = at.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return match gio::spawn_blocking(move || crate::nfs::disconnect(&at)).await {
            Ok(Ok(())) => Some(format!("\u{201c}{name}\u{201d} is disconnected.")),
            Ok(Err(why)) if why.is_empty() => None,
            Ok(Err(why)) => Some(why),
            Err(_) => Some(format!("Couldn\u{2019}t disconnect \u{201c}{name}\u{201d}.")),
        };
    }
    let flags = gio::MountUnmountFlags::NONE;
    if let Some(volume) = find_volume(&key) {
        let name = volume.name().to_string();
        let op = new_op(&key);
        let done = if let Some(drive) = volume.drive().filter(|d| d.can_eject()) {
            drive.eject_with_operation_future(flags, Some(&op)).await
        } else if volume.can_eject() {
            volume.eject_with_operation_future(flags, Some(&op)).await
        } else {
            volume.get_mount()?.unmount_with_operation_future(flags, Some(&op)).await
        };
        mounted(&op);
        return Some(match done {
            Ok(()) => format!("\u{201c}{name}\u{201d} can be removed safely now."),
            Err(e) if e.matches(gio::IOErrorEnum::FailedHandled) => return None,
            Err(e) => format!("Couldn\u{2019}t eject \u{201c}{name}\u{201d}: {}", e.message()),
        });
    }
    let mount = find_mount(&key)?;
    let name = mount.name().to_string();
    let root = mount.root().path();
    let op = new_op(&key);
    let done = if mount.can_eject() {
        mount.eject_with_operation_future(flags, Some(&op)).await
    } else {
        mount.unmount_with_operation_future(flags, Some(&op)).await
    };
    mounted(&op);
    Some(match done {
        Ok(()) => {
            if let Some(root) = root {
                crate::links::forget(|l| l.target.as_ref().is_some_and(|t| t.starts_with(&root)));
            }
            format!("\u{201c}{name}\u{201d} is disconnected.")
        }
        Err(e) if e.matches(gio::IOErrorEnum::FailedHandled) => return None,
        Err(e) => format!("Couldn\u{2019}t disconnect \u{201c}{name}\u{201d}: {}", e.message()),
    })
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Saved {
    pub user: String,
    pub domain: String,
    pub password: String,
}

/// Passwords remembered until logout, in `$XDG_RUNTIME_DIR` (a folder only
/// its owner can open, emptied when they log out).
pub mod passwords {
    use super::Saved;
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn file() -> Option<PathBuf> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_dir())?;
        Some(dir.join("strider").join("passwords.json"))
    }

    /// Whether "Remember until logout" can work in this session.
    pub fn available() -> bool {
        file().is_some()
    }

    fn read() -> HashMap<String, Saved> {
        file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn write(all: &HashMap<String, Saved>) {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let Some(path) = file() else { return };
        let Some(dir) = path.parent() else { return };
        let _ = std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir);
        let fresh = dir.join(".passwords.json.new");
        let Ok(text) = serde_json::to_string(all) else { return };
        let written = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&fresh).and_then(|mut f| f.write_all(text.as_bytes()));
        if written.is_ok() {
            let _ = std::fs::rename(&fresh, &path);
        }
    }

    pub fn load(server: &str) -> Option<Saved> {
        read().remove(server)
    }

    pub fn save(server: &str, saved: &Saved) {
        let mut all = read();
        all.insert(server.to_string(), saved.clone());
        write(&all);
    }

    pub fn forget(server: &str) {
        let mut all = read();
        if all.remove(server).is_some() {
            write(&all);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_file_passwords_by_host() {
        assert_eq!(server_of("smb://WORKGROUP;chris@NAS.local:445/media/x"), "smb://nas.local:445");
        assert_eq!(server_of("sftp://me@host/home"), "sftp://host");
        assert_eq!(server_of("smb://nas/"), "smb://nas");
    }

    #[test]
    fn passwords_last_until_forgotten() {
        let _lock = crate::trash::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("strider-pw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = std::env::var_os("XDG_RUNTIME_DIR");
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", &dir) };
        let saved = Saved { user: "chris".into(), domain: "".into(), password: "pw".into() };
        passwords::save("smb://nas", &saved);
        assert_eq!(passwords::load("smb://nas"), Some(saved));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("strider/passwords.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        passwords::forget("smb://nas");
        assert_eq!(passwords::load("smb://nas"), None);
        match old {
            Some(v) => unsafe { std::env::set_var("XDG_RUNTIME_DIR", v) },
            None => unsafe { std::env::remove_var("XDG_RUNTIME_DIR") },
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
