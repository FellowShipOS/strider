//! Dragging files to and from other programs. iced has no drag and drop between
//! programs on Wayland, so this speaks `wl_data_device` itself, on the window's
//! own connection with an event queue of its own, read on a thread.
//!
//! Inside the window a drag is Strider's (dnd.rs). When the pointer leaves the
//! window it is handed to the compositor, which takes the pointer from here
//! on. Copy and Move are advertised so web apps and Electron/Chromium drop
//! targets that negotiate `move` accept the drop, while Strider never removes
//! source files and only asks for copies on incoming drops.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;

use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use iced::window::raw_window_handle::{RawDisplayHandle, RawWindowHandle};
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
/// Buffer scale for the drag card when `wl_surface` v3+ is available.
const CARD_SCALE: i32 = 2;
/// A list of files longer than this isn't one.
const MAX_LIST: u64 = 16 * 1024 * 1024;

/// What a drag over the window is doing.
#[derive(Debug, Clone)]
pub enum Event {
    /// Files are over the window, at this point in it.
    Over(iced::Point),
    Left,
    /// Let go over the window. `Some`: Strider's own drag, come back.
    Dropped(Option<Vec<PathBuf>>),
    /// What was dropped by another program.
    Files(Vec<PathBuf>),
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
    state: Arc<Mutex<State>>,
    stop: OwnedFd,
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
        drag: None,
        offers: Vec::new(),
        over: None,
        dropped: None,
    };
    queue.roundtrip(&mut state).map_err(|e| why(&e))?;
    // Pre-warm the font system off the UI thread so the first drag card renders immediately.
    let _ = std::thread::Builder::new().name("drag-fonts".into()).spawn(|| {
        with_text_engine(|_| {});
    });
    let state = Arc::new(Mutex::new(state));
    // SAFETY: a new descriptor, owned from here on.
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let stop = unsafe { OwnedFd::from_raw_fd(fd) };
    let stopped = stop.try_clone().map_err(|e| why(&e))?;
    let shared = state.clone();
    let thread = std::thread::Builder::new().name("drag-and-drop".into()).spawn(move || read(queue, &shared, &stopped)).map_err(|e| why(&e))?;
    *EVENTS.lock().unwrap_or_else(PoisonError::into_inner) = Some(receiver);
    Ok(Out { connection, qh, window, compositor, shm, manager, device, state, stop, thread: Mutex::new(Some(thread)), events })
}

/// Read and handle events until told to stop or the connection goes.
fn read(mut queue: EventQueue<State>, state: &Mutex<State>, stop: &OwnedFd) {
    loop {
        if queue.dispatch_pending(&mut lock(state)).is_err() || queue.flush().is_err() {
            return;
        }
        let Some(guard) = queue.prepare_read() else { continue };
        let mut fds = [
            libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: stop.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: the array outlives the call and its length is right.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if fds[1].revents != 0 || (ready < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted) {
            return;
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
    let one = 1u64.to_ne_bytes();
    // SAFETY: eight bytes, to an eventfd this owns.
    unsafe { libc::write(out.stop.as_raw_fd(), one.as_ptr().cast(), one.len()) };
    if let Some(thread) = out.thread.lock().unwrap_or_else(PoisonError::into_inner).take() {
        let _ = thread.join();
    }
}

/// What drags over the window do, once it is open.
pub fn events() -> impl iced::futures::Stream<Item = Event> {
    use iced::futures::StreamExt;
    let receiver = EVENTS.lock().unwrap_or_else(PoisonError::into_inner).take();
    iced::futures::stream::iter(receiver).flatten()
}

/// Whether the window has been hooked into.
pub fn attached() -> bool {
    OUT.get().is_some()
}

/// Hand a drag to the compositor. False when it can't be.
pub fn start(paths: &[PathBuf]) -> bool {
    OUT.get().is_some_and(|out| out.start(paths))
}

/// The paths Strider is currently dragging through the compositor, if any.
pub fn active_paths() -> Option<Vec<PathBuf>> {
    OUT.get().and_then(|out| lock(&out.state).drag.as_ref().map(|d| d.paths.clone()))
}

/// Take what was dropped: the files come later, as `Event::Files`.
pub fn take() {
    let Some(out) = OUT.get() else { return };
    let Some(Offer { offer, .. }) = lock(&out.state).dropped.take() else { return };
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
    // Off the main thread: the other program may be slow to write.
    std::thread::spawn(move || {
        let mut list = Vec::new();
        let read = File::from(from).take(MAX_LIST).read_to_end(&mut list);
        offer.finish();
        offer.destroy();
        let _ = connection.flush();
        let files = if read.is_ok() { files(&list) } else { Vec::new() };
        let _ = events.unbounded_send(Event::Files(files));
    });
}

/// Turn down what was dropped, or finish with Strider's own.
pub fn settle(taken: bool) {
    let Some(out) = OUT.get() else { return };
    if let Some(Offer { offer, .. }) = lock(&out.state).dropped.take() {
        if taken {
            offer.finish();
        }
        offer.destroy();
    }
    let _ = out.connection.flush();
}

impl Out {
    fn start(&self, paths: &[PathBuf]) -> bool {
        let mut state = lock(&self.state);
        let Some(serial) = state.press.take() else {
            tracing::debug!("no press to start a drag from");
            return false;
        };
        tracing::debug!(serial, "drag handed to the compositor");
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
        let card = drag_card(paths, scale, rgb(p.raised), rgb(p.accent), rgb(p.text), rgb(p.accent_text));
        let Some(buffer) = self.buffer(&card.pixels, card.width, card.height) else {
            icon.destroy();
            return false;
        };
        let source = self.manager.create_data_source(&self.qh, ());
        source.offer(URIS.into());
        source.offer(GNOME_FILES.into());
        source.offer(TEXT_UTF8.into());
        source.offer(TEXT.into());
        // Offer Copy and Move so browsers and web apps whose drop targets
        // negotiate `move` (e.g. Chrome/Electron dropEffect="move") accept the
        // drop. Strider never deletes source files when a cross-app drag ends.
        source.set_actions(DndAction::Copy | DndAction::Move);
        self.device.start_drag(Some(&source), &self.window, Some(&icon), serial);
        if scale > 1 {
            icon.set_buffer_scale(scale);
        }
        if icon.version() >= 5 {
            icon.attach(Some(&buffer), 0, 0);
            icon.offset(12, 14);
        } else {
            icon.attach(Some(&buffer), 12, 14);
        }
        icon.damage(0, 0, card.width / scale, card.height / scale);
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

/// Premultiplied source-over blend of non-premultiplied `color` with alpha `a`
/// onto little-endian premultiplied BGRA buffer `dst`.
fn blend_px(dst: &mut [u8], w: usize, h: usize, x: i32, y: i32, color: [u8; 3], a: u8) {
    if a == 0 || x < 0 || y < 0 || (x as usize) >= w || (y as usize) >= h {
        return;
    }
    let idx = ((y as usize) * w + (x as usize)) * 4;
    let sa = a as u32;
    let inv = 255 - sa;
    let sr = (color[0] as u32 * sa + 127) / 255;
    let sg = (color[1] as u32 * sa + 127) / 255;
    let sb = (color[2] as u32 * sa + 127) / 255;
    let db = dst[idx] as u32;
    let dg = dst[idx + 1] as u32;
    let dr = dst[idx + 2] as u32;
    let da = dst[idx + 3] as u32;
    dst[idx] = (sb + (db * inv + 127) / 255).min(255) as u8;
    dst[idx + 1] = (sg + (dg * inv + 127) / 255).min(255) as u8;
    dst[idx + 2] = (sr + (dr * inv + 127) / 255).min(255) as u8;
    dst[idx + 3] = (sa + (da * inv + 127) / 255).min(255) as u8;
}

/// Signed distance to a rounded rectangle centered at `(cx, cy)` with half-extents `(hx, hy)` and corner radius `r`.
fn sd_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

fn draw_rounded_rect(
    dst: &mut [u8],
    bw: usize,
    bh: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    fill: [u8; 3],
    fill_alpha: u8,
    border: Option<([u8; 3], u8, f32)>,
) {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let hx = w * 0.5;
    let hy = h * 0.5;
    let x0 = (x.floor() as i32 - 2).max(0);
    let y0 = (y.floor() as i32 - 2).max(0);
    let x1 = ((x + w).ceil() as i32 + 2).min(bw as i32);
    let y1 = ((y + h).ceil() as i32 + 2).min(bh as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            let d = sd_rounded_box(px as f32 + 0.5, py as f32 + 0.5, cx, cy, hx, hy, r);
            if d > 1.0 {
                continue;
            }
            let cov = (0.5 - d).clamp(0.0, 1.0);
            let a = (fill_alpha as f32 * cov).round() as u8;
            if a > 0 {
                blend_px(dst, bw, bh, px, py, fill, a);
            }
            if let Some((bc, ba, thick)) = border {
                if d > -thick - 1.0 {
                    let outer = (0.5 - d).clamp(0.0, 1.0);
                    let inner = (d + thick + 0.5).clamp(0.0, 1.0);
                    let bcov = outer.min(inner);
                    let alpha = (ba as f32 * bcov).round() as u8;
                    if alpha > 0 {
                        blend_px(dst, bw, bh, px, py, bc, alpha);
                    }
                }
            }
        }
    }
}

fn draw_shadow(dst: &mut [u8], bw: usize, bh: usize, x: f32, y: f32, w: f32, h: f32, r: f32, spread: f32) {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let hx = w * 0.5;
    let hy = h * 0.5;
    let pad = spread.ceil() as i32 + 1;
    let x0 = (x.floor() as i32 - pad).max(0);
    let y0 = (y.floor() as i32 - pad).max(0);
    let x1 = ((x + w).ceil() as i32 + pad).min(bw as i32);
    let y1 = ((y + h).ceil() as i32 + pad).min(bh as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            let d = sd_rounded_box(px as f32 + 0.5, py as f32 + 0.5, cx, cy, hx, hy, r);
            if d >= spread {
                continue;
            }
            let t = if d <= 0.0 { 1.0 } else { 1.0 - d / spread };
            let a = (78.0 * t * t).round() as u8;
            if a > 0 {
                blend_px(dst, bw, bh, px, py, [0, 0, 0], a);
            }
        }
    }
}

fn draw_item_icon(dst: &mut [u8], bw: usize, bh: usize, ox: f32, oy: f32, s: f32, folder: bool) {
    if folder {
        // Warm gold folder matching Strider's folder icons.
        let tab = [194, 150, 68];
        let body = [224, 180, 92];
        let rim = [242, 206, 128];
        draw_rounded_rect(dst, bw, bh, ox + 1.0 * s, oy + 2.5 * s, 8.5 * s, 5.0 * s, 1.5 * s, tab, 255, None);
        draw_rounded_rect(
            dst,
            bw,
            bh,
            ox + 1.0 * s,
            oy + 5.5 * s,
            18.0 * s,
            12.5 * s,
            2.2 * s,
            body,
            255,
            Some((rim, 160, 0.9 * s)),
        );
    } else {
        // Crisp document sheet with a folded corner and subtle text lines.
        let paper = [234, 238, 236];
        let fold = [184, 194, 190];
        let rule = [142, 152, 148];
        let sx = (ox + 3.0 * s).round() as i32;
        let sy = (oy + 1.5 * s).round() as i32;
        let sw = (14.0 * s).round() as i32;
        let sh = (17.0 * s).round() as i32;
        let cut = (4.5 * s).round() as i32;
        for dy in 0..sh {
            for dx in 0..sw {
                let in_corner = dx > sw - cut && dy < cut && (dx - (sw - cut)) + (cut - dy) > cut;
                if in_corner {
                    continue;
                }
                let on_fold = dx >= sw - cut && dy < cut;
                let c = if on_fold { fold } else { paper };
                blend_px(dst, bw, bh, sx + dx, sy + dy, c, 250);
            }
        }
        // Subtle content lines inside the sheet.
        for (row_idx, frac) in [(0, 0.56f32), (1, 0.68), (2, 0.45)] {
            let ly = sy + ((7.0 + row_idx as f32 * 3.0) * s).round() as i32;
            let lh = (1.2 * s).round().max(1.0) as i32;
            let lx0 = sx + (2.4 * s).round() as i32;
            let lw = ((sw as f32 - 4.8 * s) * frac).round() as i32;
            for yy in ly..ly + lh {
                for xx in lx0..lx0 + lw {
                    blend_px(dst, bw, bh, xx, yy, rule, 210);
                }
            }
        }
    }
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

fn draw_text_buf(
    engine: &mut TextEngine,
    buf: &cosmic_text::Buffer,
    dst: &mut [u8],
    bw: usize,
    bh: usize,
    ox: f32,
    oy: f32,
    colour: [u8; 3],
) {
    let color = cosmic_text::Color::rgb(colour[0], colour[1], colour[2]);
    buf.draw(&mut engine.fonts, &mut engine.swash, color, |gx, gy, w, h, c| {
        if c.a() == 0 {
            return;
        }
        let px0 = ox.round() as i32 + gx;
        let py0 = oy.round() as i32 + gy;
        for dy in 0..h as i32 {
            for dx in 0..w as i32 {
                blend_px(dst, bw, bh, px0 + dx, py0 + dy, [c.r(), c.g(), c.b()], c.a());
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

/// A crisp, translucent HiDPI drag card showing the file/folder icon, filename,
/// and item count badge when dragging multiple items.
fn drag_card(
    paths: &[PathBuf],
    scale: i32,
    fill: [u8; 3],
    accent: [u8; 3],
    text_col: [u8; 3],
    on_accent: [u8; 3],
) -> Card {
    let s = scale.max(1) as f32;
    let folder = paths.first().is_some_and(|p| p.is_dir());
    let count = paths.len();
    let raw_name = paths
        .first()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| if folder { "Folder".into() } else { "File".into() });
    let label = truncate_name(&raw_name, 26);
    let badge_str = (count > 1).then(|| if count > 99 { "99+".into() } else { count.to_string() });

    let (label_buf, label_w, badge) = with_text_engine(|eng| {
        let (lb, lw) = shape_text(eng, &label, 13.0 * s, false);
        let badge = badge_str.as_ref().map(|b| shape_text(eng, b, 11.5 * s, true));
        (lb, lw, badge)
    });

    let pad_l = 5.0 * s;
    let pad_t = 4.0 * s;
    let pad_r = 7.0 * s;
    let pad_b = 9.0 * s;
    let stack_dx = if count > 1 { 3.5 * s } else { 0.0 };
    let stack_dy = if count > 1 { 3.5 * s } else { 0.0 };

    let card_h = 36.0 * s;
    let icon_w = 20.0 * s;
    let badge_w = badge.as_ref().map(|(_, bw)| (*bw + 12.0 * s).max(20.0 * s)).unwrap_or(0.0);
    let badge_gap = if badge.is_some() { 8.0 * s } else { 0.0 };
    let inner_w = 10.0 * s + icon_w + 8.0 * s + label_w.min(185.0 * s) + badge_gap + badge_w + 11.0 * s;
    let card_w = inner_w.clamp(112.0 * s, 272.0 * s);

    let logical_w = ((pad_l + card_w + stack_dx + pad_r) / s).ceil() as i32;
    let logical_h = ((pad_t + card_h + stack_dy + pad_b) / s).ceil() as i32;
    let bw = (logical_w * scale) as usize;
    let bh = (logical_h * scale) as usize;
    let mut pixels = vec![0u8; bw * bh * 4];

    let radius = 9.0 * s;
    let border_col = [
        ((fill[0] as u16 + accent[0] as u16 * 2) / 3) as u8,
        ((fill[1] as u16 + accent[1] as u16 * 2) / 3) as u8,
        ((fill[2] as u16 + accent[2] as u16 * 2) / 3) as u8,
    ];

    if count > 1 {
        draw_shadow(&mut pixels, bw, bh, pad_l + stack_dx, pad_t + stack_dy + 2.0 * s, card_w, card_h, radius, 5.0 * s);
        draw_rounded_rect(
            &mut pixels,
            bw,
            bh,
            pad_l + stack_dx,
            pad_t + stack_dy,
            card_w,
            card_h,
            radius,
            fill,
            210,
            Some((border_col, 175, 1.0 * s)),
        );
    }

    draw_shadow(&mut pixels, bw, bh, pad_l, pad_t + 2.5 * s, card_w, card_h, radius, 5.5 * s);
    draw_rounded_rect(
        &mut pixels,
        bw,
        bh,
        pad_l,
        pad_t,
        card_w,
        card_h,
        radius,
        fill,
        238,
        Some((border_col, 240, 1.1 * s)),
    );

    let icon_x = pad_l + 9.0 * s;
    let icon_y = pad_t + (card_h - icon_w) * 0.5;
    draw_item_icon(&mut pixels, bw, bh, icon_x, icon_y, s, folder);

    let text_x = icon_x + icon_w + 8.0 * s;
    let text_y = pad_t + (card_h - 13.0 * s * 1.25) * 0.5;
    with_text_engine(|eng| {
        draw_text_buf(eng, &label_buf, &mut pixels, bw, bh, text_x, text_y, text_col);
        if let Some((ref bbuf, b_text_w)) = badge {
            let pill_h = 20.0 * s;
            let pill_x = pad_l + card_w - 9.0 * s - badge_w;
            let pill_y = pad_t + (card_h - pill_h) * 0.5;
            draw_rounded_rect(&mut pixels, bw, bh, pill_x, pill_y, badge_w, pill_h, pill_h * 0.5, accent, 255, None);
            let bx = pill_x + (badge_w - b_text_w) * 0.5;
            let by = pill_y + (pill_h - 11.5 * s * 1.25) * 0.5;
            draw_text_buf(eng, bbuf, &mut pixels, bw, bh, bx, by, on_accent);
        }
    });

    Card { width: bw as i32, height: bh as i32, pixels }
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
            wl_pointer::Event::Button { serial, state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. } => {
                state.press = Some(serial);
                state.touch_id = None;
            }
            wl_pointer::Event::Button { .. } | wl_pointer::Event::Leave { .. } => {
                if state.touch_id.is_none() {
                    state.press = None;
                }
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
            wl_data_device::Event::DataOffer { id } => state.offers.push(Offer { offer: id, files: false }),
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
                if state.drag.is_some() {
                    offer.offer.set_actions(DndAction::Copy | DndAction::Move, DndAction::Move);
                } else {
                    offer.offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                state.over = Some(offer);
                state.say(Event::Over(iced::Point::new(x as f32, y as f32)));
            }
            wl_data_device::Event::Motion { x, y, .. } if state.over.is_some() => {
                state.say(Event::Over(iced::Point::new(x as f32, y as f32)));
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
        if let wl_data_offer::Event::Offer { mime_type } = event {
            if let Some(o) = state.offers.iter_mut().find(|o| &o.offer == offer) {
                o.files |= mime_type == URIS;
            }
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
        for (paths, scale) in [(single.as_slice(), 1), (single.as_slice(), 2), (several.as_slice(), 2)] {
            let c = drag_card(paths, scale, [30, 40, 35], [200, 170, 90], [235, 240, 235], [20, 25, 22]);
            assert!(c.width > 0 && c.height > 0);
            assert_eq!(c.pixels.len(), (c.width * c.height * 4) as usize);
            assert!(c.pixels.chunks(4).any(|px| px[3] > 200));
            assert_eq!(c.pixels[3], 0, "the outer corner is clear");
        }
    }
}
