//! Dragging files to and from other programs. iced has no drag and drop between
//! programs on Wayland, so this speaks `wl_data_device` itself, on the window's
//! own connection with an event queue of its own, read on a thread.
//!
//! As soon as a drag begins in Strider, it is handed straight to the compositor
//! with a 2× HiDPI translucent preview of the real file icon or photo thumbnail.
//! Copy, Move and Ask are advertised so drops between Strider windows move by
//! default on the same disk (and copy with Ctrl or across disks), while browsers
//! and web apps accept the drop without Strider ever deleting source files.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use iced::window::raw_window_handle::{RawDisplayHandle, RawWindowHandle};
use tiny_skia::{Color, FillRule, FilterQuality, Mask, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_pointer, wl_registry,
    wl_seat, wl_shm, wl_shm_pool, wl_surface, wl_touch,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child};

use wl_data_device_manager::DndAction;

const URIS: &str = "text/uri-list";
const GNOME_FILES: &str = "x-special/gnome-copied-files";
const TEXT_UTF8: &str = "text/plain;charset=utf-8";
const TEXT: &str = "text/plain";
const BTN_LEFT: u32 = 0x110;
const BTN_MIDDLE: u32 = 0x112;
/// Buffer scale for the drag preview when `wl_surface` v3+ is available.
const CARD_SCALE: i32 = 2;
/// A list of files longer than this isn't one.
const MAX_LIST: u64 = 16 * 1024 * 1024;

/// Negotiated action for an incoming Wayland drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropAction {
    Move,
    Copy,
    Ask,
}

/// Visual icon source for the drag preview surface.
#[derive(Debug, Clone)]
pub enum DragIcon {
    Folder,
    IconFile(PathBuf),
    Thumbnail { width: u32, height: u32, rgba: Vec<u8> },
    FallbackFile,
}

/// What a drag over or out of the window is doing.
#[derive(Debug, Clone)]
pub enum Event {
    /// Files are over the window, at this point in it.
    Over { at: iced::Point, can_move: bool },
    Left,
    /// Let go over the window. `Some`: Strider's own drag, come back.
    Dropped(Option<Vec<PathBuf>>),
    /// What was dropped by another program or another Strider window.
    Files { paths: Vec<PathBuf>, action: DropAction, can_move: bool },
    /// An outgoing drag from this window finished or was cancelled.
    Ended,
}

static OUT: OnceLock<Out> = OnceLock::new();
static EVENTS: Mutex<Option<UnboundedReceiver<Event>>> = Mutex::new(None);

/// Never torn down: after the window closes its connection is gone.
struct Out {
    connection: Connection,
    qh: QueueHandle<State>,
    window: wl_surface::WlSurface,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    manager: wl_data_device_manager::WlDataDeviceManager,
    device: wl_data_device::WlDataDevice,
    shared: Arc<(Mutex<State>, Condvar)>,
    stop: OwnedFd,
    wake: OwnedFd,
    thread: Mutex<Option<JoinHandle<()>>>,
    events: UnboundedSender<Event>,
}

struct State {
    window: wl_surface::WlSurface,
    events: UnboundedSender<Event>,
    pointer: Option<wl_pointer::WlPointer>,
    touch: Option<wl_touch::WlTouch>,
    /// Active touch finger id when `press` came from `wl_touch::Down`.
    touch_id: Option<i32>,
    /// The last press on the window (pointer button or touch down), which lets a drag start.
    press: Option<u32>,
    /// Incremented after every `dispatch_pending` pass on the background thread.
    dispatch_gen: u64,
    drag: Option<Drag>,
    /// Offers named but not yet said to be a drag or the clipboard.
    offers: Vec<Offer>,
    /// The drag over the window, if it is one that can be taken.
    over: Option<Offer>,
    /// Let go over the window, and not yet collected.
    dropped: Option<Offer>,
}

struct Offer {
    offer: wl_data_offer::WlDataOffer,
    files: bool,
    source_actions: DndAction,
    action: DndAction,
}

struct Drag {
    source: wl_data_source::WlDataSource,
    icon: wl_surface::WlSurface,
    buffer: wl_buffer::WlBuffer,
    paths: Vec<PathBuf>,
}

impl Drag {
    fn end(self) {
        self.source.destroy();
        self.icon.destroy();
        self.buffer.destroy();
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn new_eventfd() -> Result<OwnedFd, String> {
    // SAFETY: a new descriptor, owned from here on.
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn signal_fd(fd: &OwnedFd) {
    let one = 1u64.to_ne_bytes();
    // SAFETY: eight bytes written to an eventfd we own.
    unsafe { libc::write(fd.as_raw_fd(), one.as_ptr().cast(), one.len()) };
}

fn drain_fd(fd: &OwnedFd) {
    let mut buf = [0u8; 8];
    // SAFETY: draining a non-blocking eventfd we own.
    unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
}

/// Hook into a window once it is open. Anything but Wayland, or a compositor
/// without data devices, leaves dragging between programs off.
pub fn attach(window: &dyn iced::window::Window) {
    let (Ok(display), Ok(surface)) = (window.display_handle(), window.window_handle()) else { return };
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) = (display.as_raw(), surface.as_raw()) else {
        return;
    };
    if OUT.get().is_some() {
        return;
    }
    // SAFETY: both pointers are the open window's, and `stop` ends all use of
    // them before it closes.
    match unsafe { open(display.display.as_ptr(), surface.surface.as_ptr()) } {
        Ok(out) => {
            let _ = OUT.set(out);
        }
        Err(why) => tracing::info!("files can't be dragged between programs: {why}"),
    }
}

unsafe fn open(display: *mut std::ffi::c_void, surface: *mut std::ffi::c_void) -> Result<Out, String> {
    let why = |e: &dyn std::fmt::Display| e.to_string();
    let connection = Connection::from_backend(unsafe { Backend::from_foreign_display(display.cast()) });
    let (globals, mut queue) = registry_queue_init::<State>(&connection).map_err(|e| why(&e))?;
    let qh = queue.handle();
    let id = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), surface.cast()) }.map_err(|e| why(&e))?;
    let window = wl_surface::WlSurface::from_id(&connection, id).map_err(|e| why(&e))?;
    let compositor = globals.bind(&qh, 1..=5, ()).map_err(|e| why(&e))?;
    let shm = globals.bind(&qh, 1..=1, ()).map_err(|e| why(&e))?;
    let manager: wl_data_device_manager::WlDataDeviceManager = globals.bind(&qh, 3..=3, ()).map_err(|e| why(&e))?;
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=5, ()).map_err(|e| why(&e))?;
    let device = manager.get_data_device(&seat, &qh, ());
    let (events, receiver) = unbounded();
    let mut state = State {
        window: window.clone(),
        events: events.clone(),
        pointer: None,
        touch: None,
        touch_id: None,
        press: None,
        dispatch_gen: 0,
        drag: None,
        offers: Vec::new(),
        over: None,
        dropped: None,
    };
    queue.roundtrip(&mut state).map_err(|e| why(&e))?;
    // Pre-warm the font system off the UI thread so the first drag preview renders immediately.
    let _ = std::thread::Builder::new().name("drag-fonts".into()).spawn(|| {
        with_text_engine(|_| {});
    });
    let shared = Arc::new((Mutex::new(state), Condvar::new()));
    let stop = new_eventfd()?;
    let wake = new_eventfd()?;
    let stopped = stop.try_clone().map_err(|e| why(&e))?;
    let woken = wake.try_clone().map_err(|e| why(&e))?;
    let shared_bg = shared.clone();
    let thread = std::thread::Builder::new()
        .name("drag-and-drop".into())
        .spawn(move || read(queue, &shared_bg, &stopped, &woken))
        .map_err(|e| why(&e))?;
    *EVENTS.lock().unwrap_or_else(PoisonError::into_inner) = Some(receiver);
    Ok(Out { connection, qh, window, compositor, shm, manager, device, shared, stop, wake, thread: Mutex::new(Some(thread)), events })
}

/// Read and handle events until told to stop or the connection goes.
fn read(mut queue: EventQueue<State>, shared: &(Mutex<State>, Condvar), stop: &OwnedFd, wake: &OwnedFd) {
    let (mutex, cvar) = shared;
    loop {
        {
            let mut st = lock(mutex);
            if queue.dispatch_pending(&mut st).is_err() || queue.flush().is_err() {
                cvar.notify_all();
                return;
            }
            st.dispatch_gen = st.dispatch_gen.wrapping_add(1);
            cvar.notify_all();
        }
        let Some(guard) = queue.prepare_read() else { continue };
        let mut fds = [
            libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: stop.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: wake.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: the array outlives the call and its length is right.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 3, -1) };
        if fds[1].revents != 0 || (ready < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted) {
            return;
        }
        if fds[2].revents != 0 {
            drain_fd(wake);
        }
        if ready > 0 && fds[0].revents != 0 {
            if let Err(wayland_client::backend::WaylandError::Protocol(_)) = guard.read() {
                return;
            }
            if fds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                return;
            }
        }
    }
}

/// Stop reading: the window is about to close its connection.
pub fn stop() {
    let Some(out) = OUT.get() else { return };
    signal_fd(&out.stop);
    if let Some(thread) = out.thread.lock().unwrap_or_else(PoisonError::into_inner).take() {
        let _ = thread.join();
    }
}

/// What drags over the window do, once it is open.
pub fn events() -> impl iced::futures::Stream<Item = Event> {
    use iced::futures::StreamExt;
    let receiver = EVENTS.lock().unwrap_or_else(PoisonError::into_inner).take();
    iced::futures::stream::unfold(receiver, |mut rx| async move {
        let event = rx.as_mut()?.next().await?;
        Some((event, rx))
    })
}

/// Whether the window has been hooked into.
pub fn attached() -> bool {
    OUT.get().is_some()
}

/// Hand a drag to the compositor. False when it can't be.
pub fn start(paths: &[PathBuf], icon: DragIcon) -> bool {
    OUT.get().is_some_and(|out| out.start(paths, icon))
}

/// The paths Strider is currently dragging through the compositor, if any.
pub fn active_paths() -> Option<Vec<PathBuf>> {
    OUT.get().and_then(|out| lock(&out.shared.0).drag.as_ref().map(|d| d.paths.clone()))
}

fn drop_action(action: DndAction) -> DropAction {
    if action.contains(DndAction::Copy) {
        DropAction::Copy
    } else if action.contains(DndAction::Ask) {
        DropAction::Ask
    } else {
        DropAction::Move
    }
}

/// Take what was dropped: the files come later, as `Event::Files`.
pub fn take() {
    let Some(out) = OUT.get() else { return };
    let Some(Offer { offer, source_actions, action, .. }) = lock(&out.shared.0).dropped.take() else { return };
    let mut ends = [0; 2];
    // SAFETY: pipe2 fills in both descriptors, owned from here on.
    if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        offer.destroy();
        return;
    }
    let (from, to) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    offer.receive(URIS.into(), to.as_fd());
    let _ = out.connection.flush();
    drop(to);
    let (events, connection) = (out.events.clone(), out.connection.clone());
    let negotiated = drop_action(action);
    let can_move = source_actions.contains(DndAction::Move) || action.contains(DndAction::Move);
    // Off the main thread: the other program may be slow to write.
    std::thread::spawn(move || {
        let mut list = Vec::new();
        let read = File::from(from).take(MAX_LIST).read_to_end(&mut list);
        offer.finish();
        offer.destroy();
        let _ = connection.flush();
        let paths = if read.is_ok() { files(&list) } else { Vec::new() };
        let _ = events.unbounded_send(Event::Files { paths, action: negotiated, can_move });
    });
}

/// Turn down what was dropped, or finish with Strider's own.
pub fn settle(taken: bool) {
    let Some(out) = OUT.get() else { return };
    if let Some(Offer { offer, .. }) = lock(&out.shared.0).dropped.take() {
        if taken {
            offer.finish();
        }
        offer.destroy();
    }
    let _ = out.connection.flush();
}

impl Out {
    fn start(&self, paths: &[PathBuf], drag_icon: DragIcon) -> bool {
        let (mutex, cvar) = &*self.shared;
        let mut state = lock(mutex);
        if state.press.is_none() {
            // Wake the background queue thread so any wl_pointer::Button or
            // wl_touch::Down already read by winit is dispatched before we give up.
            let before_gen = state.dispatch_gen;
            signal_fd(&self.wake);
            let (st, _) = cvar
                .wait_timeout_while(state, Duration::from_millis(25), |s| s.press.is_none() && s.dispatch_gen == before_gen)
                .unwrap_or_else(PoisonError::into_inner);
            state = st;
        }
        let Some(serial) = state.press.take() else {
            tracing::debug!("no press to start a drag from");
            return false;
        };
        let is_touch = state.touch_id.is_some();
        tracing::debug!(serial, is_touch, "drag handed to the compositor");
        if paths.is_empty() {
            return false;
        }
        // One dropped earlier and never collected gives way.
        if let Some(old) = state.drag.take() {
            old.end();
        }
        let p = fellowship_theme::colours();
        let icon = self.compositor.create_surface(&self.qh, ());
        let scale = if icon.version() >= 3 { CARD_SCALE } else { 1 };
        let card = drag_preview(paths, &drag_icon, scale, rgb(p.raised), rgb(p.accent), rgb(p.text), rgb(p.accent_text));
        let Some(buffer) = self.buffer(&card.pixels, card.width, card.height) else {
            icon.destroy();
            return false;
        };
        let source = self.manager.create_data_source(&self.qh, ());
        source.offer(URIS.into());
        source.offer(GNOME_FILES.into());
        source.offer(TEXT_UTF8.into());
        source.offer(TEXT.into());
        // Offer Move, Copy and Ask so drops into another Strider window move
        // by default on the same disk (and copy with Ctrl / across disks),
        // while web apps negotiate Copy or Move cleanly. Strider never deletes
        // source files when an external app finishes a drop.
        source.set_actions(DndAction::Move | DndAction::Copy | DndAction::Ask);
        self.device.start_drag(Some(&source), &self.window, Some(&icon), serial);
        if scale > 1 {
            icon.set_buffer_scale(scale);
        }
        let logical_w = card.width / scale;
        let logical_h = card.height / scale;
        let (ox, oy) = if is_touch {
            // Float cleanly above the fingertip so the finger never hides the file.
            (-(logical_w / 2), -(logical_h - 4))
        } else {
            // Center the file icon right under the cursor like macOS / GNOME / Windows.
            (-(logical_w / 2), -card.icon_center_y)
        };
        if icon.version() >= 5 {
            icon.attach(Some(&buffer), 0, 0);
            icon.offset(ox, oy);
        } else {
            icon.attach(Some(&buffer), ox, oy);
        }
        icon.damage(0, 0, logical_w, logical_h);
        icon.commit();
        state.drag = Some(Drag { source, icon, buffer, paths: paths.to_vec() });
        let _ = self.connection.flush();
        true
    }

    fn buffer(&self, pixels: &[u8], width: i32, height: i32) -> Option<wl_buffer::WlBuffer> {
        // SAFETY: a new descriptor, owned from here on.
        let fd = unsafe { libc::memfd_create(c"fellowship-drag".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        let mut file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        file.write_all(pixels).ok()?;
        let stride = width * 4;
        let pool = self.shm.create_pool(file.as_fd(), stride * height, &self.qh, ());
        let buffer = pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, &self.qh, ());
        pool.destroy();
        Some(buffer)
    }
}

fn rgb(c: fellowship_theme::Rgb) -> [u8; 3] {
    [c.0, c.1, c.2]
}

struct Card {
    width: i32,
    height: i32,
    /// Logical Y center of the main icon, used as the pointer drag hotspot.
    icon_center_y: i32,
    /// Premultiplied ARGB8888 (little-endian BGRA), as `wl_shm` expects.
    pixels: Vec<u8>,
}

struct TextEngine {
    fonts: cosmic_text::FontSystem,
    swash: cosmic_text::SwashCache,
}

static TEXT_ENGINE: OnceLock<Mutex<TextEngine>> = OnceLock::new();

fn with_text_engine<R>(f: impl FnOnce(&mut TextEngine) -> R) -> R {
    let mutex = TEXT_ENGINE.get_or_init(|| {
        Mutex::new(TextEngine { fonts: cosmic_text::FontSystem::new(), swash: cosmic_text::SwashCache::new() })
    });
    let mut guard = mutex.lock().unwrap_or_else(PoisonError::into_inner);
    f(&mut guard)
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = r * 0.5522848;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

#[derive(Clone, Copy)]
struct RoundedRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
}

fn fill_rounded_rect(pixmap: &mut Pixmap, rect: RoundedRect, color: [u8; 3], alpha: u8, transform: Transform) {
    let Some(path) = rounded_rect_path(rect.x, rect.y, rect.w, rect.h, rect.r) else { return };
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(color[0], color[1], color[2], alpha));
    paint.anti_alias = true;
    pixmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
}

fn stroke_rounded_rect(
    pixmap: &mut Pixmap,
    rect: RoundedRect,
    color: [u8; 3],
    alpha: u8,
    width: f32,
    transform: Transform,
) {
    let Some(path) = rounded_rect_path(rect.x, rect.y, rect.w, rect.h, rect.r) else { return };
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(color[0], color[1], color[2], alpha));
    paint.anti_alias = true;
    let stroke = Stroke { width, ..Stroke::default() };
    pixmap.stroke_path(&path, &paint, &stroke, transform, None);
}

/// Soft layered drop shadow under a rounded rectangle.
fn draw_soft_shadow(pixmap: &mut Pixmap, rect: RoundedRect, s: f32, transform: Transform) {
    for (spread, dy, alpha) in [(6.0, 4.0, 14u8), (4.0, 3.0, 22u8), (2.2, 1.8, 30u8), (0.8, 1.0, 34u8)] {
        let sp = spread * s;
        fill_rounded_rect(
            pixmap,
            RoundedRect {
                x: rect.x - sp,
                y: rect.y - sp * 0.6 + dy * s,
                w: rect.w + sp * 2.0,
                h: rect.h + sp * 1.6,
                r: rect.r + sp * 0.7,
            },
            [0, 0, 0],
            alpha,
            transform,
        );
    }
}

fn render_svg_to_pixmap(svg_bytes: &[u8], size_px: u32) -> Option<Pixmap> {
    let opts = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(svg_bytes, &opts).ok()?;
    let sz = tree.size();
    if sz.width() <= 0.0 || sz.height() <= 0.0 {
        return None;
    }
    let mut pm = Pixmap::new(size_px, size_px)?;
    let k = (size_px as f32 / sz.width()).min(size_px as f32 / sz.height());
    let dx = (size_px as f32 - sz.width() * k) * 0.5;
    let dy = (size_px as f32 - sz.height() * k) * 0.5;
    resvg::render(&tree, Transform::from_scale(k, k).post_translate(dx, dy), &mut pm.as_mut());
    Some(pm)
}

fn rgba_to_pixmap(width: u32, height: u32, rgba: &[u8]) -> Option<Pixmap> {
    if width == 0 || height == 0 || rgba.len() != (width * height * 4) as usize {
        return None;
    }
    let mut pm = Pixmap::new(width, height)?;
    let dst = pm.data_mut();
    #[allow(clippy::chunks_exact_to_as_chunks)]
    for (src, out) in rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = src[3] as u32;
        out[0] = ((src[0] as u32 * a + 127) / 255) as u8;
        out[1] = ((src[1] as u32 * a + 127) / 255) as u8;
        out[2] = ((src[2] as u32 * a + 127) / 255) as u8;
        out[3] = src[3];
    }
    Some(pm)
}

fn render_fallback_file_pixmap(size_px: u32) -> Option<Pixmap> {
    // Clean vector document sheet with folded corner, rendered via tiny-skia.
    let mut pm = Pixmap::new(size_px, size_px)?;
    let s = size_px as f32 / 64.0;
    let x = 11.0 * s;
    let y = 5.0 * s;
    let w = 42.0 * s;
    let h = 54.0 * s;
    let fold = 13.0 * s;
    let r = 4.5 * s;

    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - fold, y);
    pb.line_to(x + w, y + fold);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    if let Some(sheet) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(238, 241, 240, 250));
        paint.anti_alias = true;
        pm.fill_path(&sheet, &paint, FillRule::Winding, Transform::identity(), None);
        let mut edge = Paint::default();
        edge.set_color(Color::from_rgba8(170, 178, 175, 220));
        edge.anti_alias = true;
        pm.stroke_path(&sheet, &edge, &Stroke { width: 1.2 * s, ..Stroke::default() }, Transform::identity(), None);
    }
    let mut fp = PathBuilder::new();
    fp.move_to(x + w - fold, y);
    fp.line_to(x + w - fold, y + fold - 2.0 * s);
    fp.quad_to(x + w - fold, y + fold, x + w - fold + 2.0 * s, y + fold);
    fp.line_to(x + w, y + fold);
    fp.close();
    if let Some(corner) = fp.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(192, 200, 196, 255));
        paint.anti_alias = true;
        pm.fill_path(&corner, &paint, FillRule::Winding, Transform::identity(), None);
    }
    for (row, frac) in [(0, 0.62f32), (1, 0.72), (2, 0.48)] {
        let ly = y + (24.0 + row as f32 * 8.0) * s;
        fill_rounded_rect(
            &mut pm,
            RoundedRect { x: x + 8.0 * s, y: ly, w: (w - 16.0 * s) * frac, h: 3.0 * s, r: 1.5 * s },
            [145, 155, 150],
            190,
            Transform::identity(),
        );
    }
    Some(pm)
}

fn render_icon_pixmap(icon: &DragIcon, size_px: u32) -> (Option<Pixmap>, bool) {
    match icon {
        DragIcon::Folder => (render_svg_to_pixmap(crate::icons::FOLDER_SVG.as_bytes(), size_px), false),
        DragIcon::Thumbnail { width, height, rgba } => (rgba_to_pixmap(*width, *height, rgba), true),
        DragIcon::IconFile(path) => {
            let is_svg = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"));
            let pm = if is_svg {
                std::fs::read(path).ok().and_then(|bytes| render_svg_to_pixmap(&bytes, size_px))
            } else {
                image::open(path).ok().and_then(|img| {
                    let rgba = img.to_rgba8();
                    rgba_to_pixmap(rgba.width(), rgba.height(), rgba.as_raw())
                })
            };
            (pm.or_else(|| render_fallback_file_pixmap(size_px)), false)
        }
        DragIcon::FallbackFile => (render_fallback_file_pixmap(size_px), false),
    }
}

fn blend_rgba_px(pm: &mut Pixmap, x: i32, y: i32, color: [u8; 3], a: u8) {
    let w = pm.width() as i32;
    let h = pm.height() as i32;
    if a == 0 || x < 0 || y < 0 || x >= w || y >= h {
        return;
    }
    let idx = ((y * w + x) * 4) as usize;
    let data = pm.data_mut();
    let sa = a as u32;
    let inv = 255 - sa;
    let sr = (color[0] as u32 * sa + 127) / 255;
    let sg = (color[1] as u32 * sa + 127) / 255;
    let sb = (color[2] as u32 * sa + 127) / 255;
    data[idx] = (sr + (data[idx] as u32 * inv + 127) / 255).min(255) as u8;
    data[idx + 1] = (sg + (data[idx + 1] as u32 * inv + 127) / 255).min(255) as u8;
    data[idx + 2] = (sb + (data[idx + 2] as u32 * inv + 127) / 255).min(255) as u8;
    data[idx + 3] = (sa + (data[idx + 3] as u32 * inv + 127) / 255).min(255) as u8;
}

fn shape_text(engine: &mut TextEngine, label: &str, size: f32, bold: bool) -> (cosmic_text::Buffer, f32) {
    use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping, Weight};
    let mut buf = Buffer::new(&mut engine.fonts, Metrics::new(size, size * 1.25));
    buf.set_size(&mut engine.fonts, Some(2000.0), Some(size * 2.0));
    let attrs = Attrs::new()
        .family(Family::SansSerif)
        .weight(if bold { Weight::SEMIBOLD } else { Weight::MEDIUM });
    buf.set_text(&mut engine.fonts, label, &attrs, Shaping::Advanced, None);
    buf.shape_until_scroll(&mut engine.fonts, false);
    let width = buf.layout_runs().map(|r| r.line_w).fold(0.0f32, f32::max);
    (buf, width)
}

fn draw_text_buf(engine: &mut TextEngine, buf: &cosmic_text::Buffer, pm: &mut Pixmap, ox: f32, oy: f32, colour: [u8; 3]) {
    let color = cosmic_text::Color::rgb(colour[0], colour[1], colour[2]);
    buf.draw(&mut engine.fonts, &mut engine.swash, color, |gx, gy, w, h, c| {
        if c.a() == 0 {
            return;
        }
        let px0 = ox.round() as i32 + gx;
        let py0 = oy.round() as i32 + gy;
        for dy in 0..h as i32 {
            for dx in 0..w as i32 {
                blend_rgba_px(pm, px0 + dx, py0 + dy, [c.r(), c.g(), c.b()], c.a());
            }
        }
    });
}

fn truncate_name(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_string();
    }
    let mut out: String = name.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// Native OS drag preview: translucent real file/folder icon (or rounded photo
/// thumbnail) centered cleanly above a frosted filename pill, with fanned
/// stacked cards and a gold count badge for multi-file drags.
fn drag_preview(
    paths: &[PathBuf],
    drag_icon: &DragIcon,
    scale: i32,
    fill: [u8; 3],
    accent: [u8; 3],
    text_col: [u8; 3],
    on_accent: [u8; 3],
) -> Card {
    let s = scale.max(1) as f32;
    let folder = matches!(drag_icon, DragIcon::Folder) || paths.first().is_some_and(|p| p.is_dir());
    let count = paths.len();
    let raw_name = paths
        .first()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| if folder { "Folder".into() } else { "File".into() });
    let label = truncate_name(&raw_name, 22);
    let badge_str = (count > 1).then(|| if count > 99 { "99+".into() } else { count.to_string() });

    let (label_buf, label_w, badge) = with_text_engine(|eng| {
        let (lb, lw) = shape_text(eng, &label, 12.5 * s, false);
        let badge = badge_str.as_ref().map(|b| shape_text(eng, b, 11.5 * s, true));
        (lb, lw, badge)
    });

    let pad_x = 14.0 * s;
    let pad_top = 12.0 * s;
    let pad_bottom = 12.0 * s;
    let icon_box = 56.0 * s;
    let label_gap = 6.0 * s;
    let pill_h = 24.0 * s;
    let pill_w = (label_w + 18.0 * s).clamp(72.0 * s, 184.0 * s);

    let content_w = pill_w.max(icon_box + 24.0 * s);
    let logical_w = ((content_w + pad_x * 2.0) / s).ceil() as i32;
    let logical_h = ((pad_top + icon_box + label_gap + pill_h + pad_bottom) / s).ceil() as i32;
    let bw = (logical_w * scale) as u32;
    let bh = (logical_h * scale) as u32;
    let mut pm = Pixmap::new(bw, bh).expect("non-zero drag preview pixmap");

    let cx = bw as f32 * 0.5;
    let icon_x = cx - icon_box * 0.5;
    let icon_y = pad_top;
    let icon_cy = icon_y + icon_box * 0.5;

    let border_col = [
        ((fill[0] as u16 + accent[0] as u16 * 2) / 3) as u8,
        ((fill[1] as u16 + accent[1] as u16 * 2) / 3) as u8,
        ((fill[2] as u16 + accent[2] as u16 * 2) / 3) as u8,
    ];

    // Multi-file drag: subtle fanned translucent stack behind the front icon.
    if count > 1 {
        let card_s = icon_box * 0.92;
        let rx = cx - card_s * 0.5;
        let ry = icon_cy - card_s * 0.5;
        let card_rect = RoundedRect { x: rx, y: ry, w: card_s, h: card_s, r: 10.0 * s };
        let angles: &[f32] = if count >= 3 { &[-7.5, 6.5] } else { &[6.5] };
        for &deg in angles {
            let rot = Transform::from_rotate_at(deg, cx, icon_cy);
            draw_soft_shadow(&mut pm, card_rect, s, rot);
            fill_rounded_rect(&mut pm, card_rect, fill, 170, rot);
            stroke_rounded_rect(&mut pm, card_rect, border_col, 165, 1.0 * s, rot);
        }
    }

    // Main icon or photo thumbnail, softly shadowed and slightly translucent
    // so drop targets remain visible underneath.
    let (icon_pm, is_thumb) = render_icon_pixmap(drag_icon, icon_box.round() as u32);
    if let Some(src) = icon_pm {
        let sw = src.width() as f32;
        let sh = src.height() as f32;
        let k = (icon_box / sw).min(icon_box / sh);
        let dw = sw * k;
        let dh = sh * k;
        let dx = cx - dw * 0.5;
        let dy = icon_cy - dh * 0.5;
        if is_thumb {
            let r = 8.0 * s;
            let thumb_rect = RoundedRect { x: dx, y: dy, w: dw, h: dh, r };
            draw_soft_shadow(&mut pm, thumb_rect, s, Transform::identity());
            let mut mask = Mask::new(bw, bh);
            if let (Some(m), Some(clip)) = (mask.as_mut(), rounded_rect_path(dx, dy, dw, dh, r)) {
                m.fill_path(&clip, FillRule::Winding, true, Transform::identity());
            }
            let paint = PixmapPaint { opacity: 0.90, quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
            pm.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_scale(k, k).post_translate(dx, dy), mask.as_ref());
            stroke_rounded_rect(&mut pm, thumb_rect, [255, 255, 255], 70, 1.0 * s, Transform::identity());
        } else {
            // Subtle ambient shadow directly beneath the icon silhouette.
            let shadow_rect = RoundedRect {
                x: dx + 4.0 * s,
                y: dy + 6.0 * s,
                w: (dw - 8.0 * s).max(12.0 * s),
                h: (dh - 10.0 * s).max(12.0 * s),
                r: 10.0 * s,
            };
            draw_soft_shadow(&mut pm, shadow_rect, s, Transform::identity());
            let paint = PixmapPaint { opacity: 0.88, quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
            pm.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_scale(k, k).post_translate(dx, dy), None);
        }
    }

    // Count pill badge at the top-right corner of the icon for multi-file drags.
    if let Some((ref bbuf, b_text_w)) = badge {
        let bh_pill = 21.0 * s;
        let bw_pill = (b_text_w + 13.0 * s).max(21.0 * s);
        let bx = (icon_x + icon_box - bw_pill * 0.45).min(bw as f32 - bw_pill - 3.0 * s);
        let by = (icon_y - 4.0 * s).max(2.0 * s);
        let badge_rect = RoundedRect { x: bx, y: by, w: bw_pill, h: bh_pill, r: bh_pill * 0.5 };
        draw_soft_shadow(&mut pm, badge_rect, s * 0.7, Transform::identity());
        fill_rounded_rect(&mut pm, badge_rect, accent, 250, Transform::identity());
        stroke_rounded_rect(&mut pm, badge_rect, fill, 220, 1.2 * s, Transform::identity());
        let tx = bx + (bw_pill - b_text_w) * 0.5;
        let ty = by + (bh_pill - 11.5 * s * 1.25) * 0.5;
        with_text_engine(|eng| draw_text_buf(eng, bbuf, &mut pm, tx, ty, on_accent));
    }

    // Frosted filename label pill centered directly underneath the icon.
    let pill_x = cx - pill_w * 0.5;
    let pill_y = icon_y + icon_box + label_gap;
    let pill_r = 8.0 * s;
    let pill_rect = RoundedRect { x: pill_x, y: pill_y, w: pill_w, h: pill_h, r: pill_r };
    draw_soft_shadow(&mut pm, pill_rect, s * 0.8, Transform::identity());
    fill_rounded_rect(&mut pm, pill_rect, fill, 224, Transform::identity());
    stroke_rounded_rect(&mut pm, pill_rect, border_col, 195, 1.0 * s, Transform::identity());
    let tx = cx - label_w.min(pill_w - 14.0 * s) * 0.5;
    let ty = pill_y + (pill_h - 12.5 * s * 1.25) * 0.5;
    with_text_engine(|eng| draw_text_buf(eng, &label_buf, &mut pm, tx, ty, text_col));

    // Convert premultiplied RGBA -> little-endian premultiplied BGRA for wl_shm::Format::Argb8888.
    let mut pixels = pm.take();
    #[allow(clippy::chunks_exact_to_as_chunks)]
    for px in pixels.chunks_exact_mut(4) {
        px.swap(0, 2);
    }

    Card {
        width: bw as i32,
        height: bh as i32,
        icon_center_y: (icon_cy / s).round() as i32,
        pixels,
    }
}

/// A file's address as `text/uri-list` has it: every byte but the plainest
/// percent-encoded, whatever the name's encoding.
fn uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The files on this computer in a `text/uri-list`.
fn files(list: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    list.split(|b| *b == b'\n')
        .filter_map(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let rest = line.strip_prefix(b"file://")?;
            // file:///path, file://localhost/path.
            let path = rest.strip_prefix(b"localhost").unwrap_or(rest);
            if !path.starts_with(b"/") {
                return None;
            }
            let mut out = Vec::with_capacity(path.len());
            let mut i = 0;
            while i < path.len() {
                let hex = (path[i] == b'%')
                    .then(|| path.get(i + 1..i + 3))
                    .flatten()
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(0) => return None,
                    Some(b) => {
                        out.push(b);
                        i += 3;
                    }
                    None => {
                        out.push(path[i]);
                        i += 1;
                    }
                }
            }
            while out.len() > 1 && out.ends_with(b"/") {
                out.pop();
            }
            Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
        })
        .collect()
}

fn contents(mime: &str, paths: &[PathBuf]) -> Option<Vec<u8>> {
    match mime {
        URIS => Some(paths.iter().map(|p| uri(p) + "\r\n").collect::<String>().into_bytes()),
        GNOME_FILES => {
            let mut out = String::from("copy");
            for p in paths {
                out.push('\n');
                out.push_str(&uri(p));
            }
            Some(out.into_bytes())
        }
        TEXT_UTF8 | TEXT => Some(paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n").into_bytes()),
        _ => None,
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event {
            let has_pointer = caps.contains(wl_seat::Capability::Pointer);
            if has_pointer && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            } else if !has_pointer {
                if let Some(pointer) = state.pointer.take().filter(|p| p.version() >= 3) {
                    pointer.release();
                }
            }
            let has_touch = caps.contains(wl_seat::Capability::Touch);
            if has_touch && state.touch.is_none() {
                state.touch = Some(seat.get_touch(qh, ()));
            } else if !has_touch {
                if let Some(touch) = state.touch.take().filter(|t| t.version() >= 3) {
                    touch.release();
                }
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(state: &mut Self, _: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_pointer::Event::Button { serial, button, state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. }
                if button == BTN_LEFT || button == BTN_MIDDLE =>
            {
                state.press = Some(serial);
                state.touch_id = None;
            }
            wl_pointer::Event::Button { button, .. } if button == BTN_LEFT || button == BTN_MIDDLE => {
                if state.touch_id.is_none() {
                    state.press = None;
                }
            }
            wl_pointer::Event::Leave { .. } if state.touch_id.is_none() => {
                state.press = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for State {
    fn event(state: &mut Self, _: &wl_touch::WlTouch, event: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_touch::Event::Down { serial, id, .. } => {
                state.press = Some(serial);
                state.touch_id = Some(id);
            }
            wl_touch::Event::Up { id, .. } if state.touch_id == Some(id) => {
                state.press = None;
                state.touch_id = None;
            }
            wl_touch::Event::Cancel => {
                state.press = None;
                state.touch_id = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for State {
    fn event(
        state: &mut Self,
        source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(drag) = state.drag.as_ref().filter(|d| &d.source == source) else { return };
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                if let Some(data) = contents(&mime_type, &drag.paths) {
                    // Off the main thread: a program slow to read can't hold
                    // the window up.
                    std::thread::spawn(move || {
                        let _ = File::from(fd).write_all(&data);
                    });
                }
            }
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished => {
                tracing::debug!("drag to another program over");
                if let Some(drag) = state.drag.take() {
                    drag.end();
                }
                state.say(Event::Ended);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                state.offers.push(Offer { offer: id, files: false, source_actions: DndAction::empty(), action: DndAction::empty() });
            }
            // The clipboard: winit's business.
            wl_data_device::Event::Selection { id: Some(id) } => {
                state.offers.retain(|o| o.offer != id);
                id.destroy();
            }
            wl_data_device::Event::Enter { serial, surface, x, y, id: Some(id) } => {
                let Some(at) = state.offers.iter().position(|o| o.offer == id) else { return };
                let offer = state.offers.swap_remove(at);
                if !offer.files || surface != state.window {
                    offer.offer.accept(serial, None);
                    offer.offer.destroy();
                    return;
                }
                offer.offer.accept(serial, Some(URIS.into()));
                // Move is the default action for file drops (including between
                // two Strider windows); sources that only allow Copy negotiate
                // Copy automatically, and Ctrl/Shift/Alt override in the compositor.
                offer.offer.set_actions(DndAction::Move | DndAction::Copy | DndAction::Ask, DndAction::Move);
                let can_move = state.drag.is_some() || offer.source_actions.contains(DndAction::Move);
                state.over = Some(offer);
                state.say(Event::Over { at: iced::Point::new(x as f32, y as f32), can_move });
            }
            wl_data_device::Event::Motion { x, y, .. } if state.over.is_some() => {
                let can_move = state.drag.is_some()
                    || state.over.as_ref().is_some_and(|o| o.source_actions.contains(DndAction::Move));
                state.say(Event::Over { at: iced::Point::new(x as f32, y as f32), can_move });
            }
            wl_data_device::Event::Drop => {
                if let Some(offer) = state.over.take() {
                    if let Some(old) = state.dropped.replace(offer) {
                        old.offer.destroy();
                    }
                    let own = state.drag.as_ref().map(|d| d.paths.clone());
                    state.say(Event::Dropped(own));
                }
            }
            wl_data_device::Event::Leave => {
                if let Some(offer) = state.over.take() {
                    offer.offer.destroy();
                    state.say(Event::Left);
                }
            }
            _ => {}
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl State {
    fn say(&self, event: Event) {
        let _ = self.events.unbounded_send(event);
    }

    fn find_offer_mut(&mut self, offer: &wl_data_offer::WlDataOffer) -> Option<&mut Offer> {
        if let Some(o) = self.over.as_mut().filter(|o| &o.offer == offer) {
            return Some(o);
        }
        if let Some(o) = self.dropped.as_mut().filter(|o| &o.offer == offer) {
            return Some(o);
        }
        self.offers.iter_mut().find(|o| &o.offer == offer)
    }
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for State {
    fn event(
        state: &mut Self,
        offer: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.find_offer_mut(offer) else { return };
        match event {
            wl_data_offer::Event::Offer { mime_type } => {
                o.files |= mime_type == URIS;
            }
            wl_data_offer::Event::SourceActions { source_actions: WEnum::Value(a) } => {
                o.source_actions = a;
            }
            wl_data_offer::Event::Action { dnd_action: WEnum::Value(a) } => {
                o.action = a;
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_data_device_manager::WlDataDeviceManager);

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn addresses_hold_any_name() {
        assert_eq!(uri(Path::new("/home/a/My file #1.txt")), "file:///home/a/My%20file%20%231.txt");
        assert_eq!(uri(Path::new("/caf\u{e9}")), "file:///caf%C3%A9");
        assert_eq!(uri(Path::new(std::ffi::OsStr::from_bytes(b"/x\xff\n"))), "file:///x%FF%0A");
    }

    #[test]
    fn a_list_reads_back_as_its_files() {
        let paths = vec![PathBuf::from("/a b"), PathBuf::from(std::ffi::OsStr::from_bytes(b"/x\xff%\n"))];
        assert_eq!(files(&contents(URIS, &paths).unwrap()), paths);
        let mixed = b"# a comment\r\nhttps://example.org/x.png\r\nfile://localhost/tmp/y/\r\nfile://elsewhere/z\r\nfile:///bad%00name\r\nfile:///100%";
        assert_eq!(files(mixed), vec![PathBuf::from("/tmp/y"), PathBuf::from("/100%")]);
        assert!(files(b"").is_empty());
    }

    #[test]
    fn several_files_are_one_list() {
        let paths = [PathBuf::from("/a"), PathBuf::from("/b c")];
        assert_eq!(contents(URIS, &paths).unwrap(), b"file:///a\r\nfile:///b%20c\r\n");
        assert_eq!(contents(GNOME_FILES, &paths).unwrap(), b"copy\nfile:///a\nfile:///b%20c");
        assert_eq!(contents(TEXT_UTF8, &paths).unwrap(), b"/a\n/b c");
        assert_eq!(contents(TEXT, &paths).unwrap(), b"/a\n/b c");
        assert!(contents("image/png", &paths).is_none());
    }

    #[test]
    fn the_picture_fills_its_buffer_and_is_not_blank() {
        let single = [PathBuf::from("/tmp/clade session")];
        let several = [PathBuf::from("/tmp/a.txt"), PathBuf::from("/tmp/b.txt")];
        for (paths, icon, scale) in [
            (single.as_slice(), DragIcon::FallbackFile, 1),
            (single.as_slice(), DragIcon::Folder, 2),
            (several.as_slice(), DragIcon::FallbackFile, 2),
        ] {
            let c = drag_preview(paths, &icon, scale, [30, 40, 35], [200, 170, 90], [235, 240, 235], [20, 25, 22]);
            assert!(c.width > 0 && c.height > 0);
            assert!(c.icon_center_y > 0);
            assert_eq!(c.pixels.len(), (c.width * c.height * 4) as usize);
            assert!(c.pixels.chunks(4).any(|px| px[3] > 200));
            assert_eq!(c.pixels[3], 0, "the outer corner is clear");
        }
    }
}
