//! Dragging files out to other programs. iced has no drag and drop between
//! programs on Wayland, so this speaks `wl_data_device` itself, on the window's
//! own connection with an event queue of its own.
//!
//! Inside the window a drag is Strider's (dnd.rs). When the pointer leaves the
//! window it is handed to the compositor, which takes the pointer from here
//! on. Only copying is offered: no other program is invited to move or remove
//! what is dragged.
//!
//! Everything here runs on the main thread, which also reads the connection
//! (winit does), so the queue only has to be emptied now and then.

use std::cell::RefCell;
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};

use iced::window::raw_window_handle::{RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_pointer, wl_registry,
    wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child};

const URIS: &str = "text/uri-list";
const TEXT: &str = "text/plain;charset=utf-8";
/// The dragged picture's width and height.
const ICON: usize = 48;

thread_local! {
    static OUT: RefCell<Option<Out>> = const { RefCell::new(None) };
}

struct Out {
    connection: Connection,
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    window: wl_surface::WlSurface,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    manager: wl_data_device_manager::WlDataDeviceManager,
    seat: wl_seat::WlSeat,
    state: State,
}

#[derive(Default)]
struct State {
    pointer: Option<wl_pointer::WlPointer>,
    /// The last press on the window, which is what lets a drag start.
    press: Option<u32>,
    drag: Option<Drag>,
    offers: Vec<wl_data_offer::WlDataOffer>,
}

struct Drag {
    source: wl_data_source::WlDataSource,
    device: wl_data_device::WlDataDevice,
    icon: wl_surface::WlSurface,
    buffer: wl_buffer::WlBuffer,
    paths: Vec<PathBuf>,
    /// Dropped: the other program may still be reading.
    dropped: bool,
}

impl Drag {
    fn end(self) {
        self.source.destroy();
        self.device.release();
        self.icon.destroy();
        self.buffer.destroy();
    }
}

/// Hook into a window once it is open. Anything but Wayland, or a compositor
/// without data devices, leaves dragging out off.
pub fn attach(window: &dyn iced::window::Window) {
    let (Ok(display), Ok(surface)) = (window.display_handle(), window.window_handle()) else { return };
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) = (display.as_raw(), surface.as_raw()) else {
        return;
    };
    // SAFETY: both pointers are the open window's, which lasts as long as the
    // program does. What is made from them is never torn down (see `forget`).
    let opened = unsafe { open(display.display.as_ptr().cast(), surface.surface.as_ptr().cast()) };
    match opened {
        Ok(out) => OUT.with(|o| {
            // A second attach would be a second window; the first stays.
            if o.borrow().is_none() {
                *o.borrow_mut() = Some(out);
            } else {
                std::mem::forget(out);
            }
        }),
        Err(why) => tracing::info!("files can't be dragged to other programs: {why}"),
    }
}

/// Leave the window's connection alone on the way out: winit closes it, and
/// destroying our objects after that would touch freed memory.
pub fn forget() {
    OUT.with(|o| std::mem::forget(o.borrow_mut().take()));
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
    let manager = globals.bind(&qh, 3..=3, ()).map_err(|e| why(&e))?;
    let seat = globals.bind(&qh, 1..=5, ()).map_err(|e| why(&e))?;
    let mut state = State::default();
    queue.roundtrip(&mut state).map_err(|e| why(&e))?;
    Ok(Out { connection, queue, qh, window, compositor, shm, manager, seat, state })
}

/// Handle what has arrived: presses, and other programs asking for the files.
pub fn poll() {
    OUT.with(|o| {
        if let Some(out) = o.borrow_mut().as_mut() {
            let Out { queue, state, .. } = out;
            let _ = queue.dispatch_pending(state);
            let _ = out.connection.flush();
        }
    });
}

/// Whether a drag is out of the window, or a program is still reading it.
pub fn active() -> bool {
    OUT.with(|o| o.borrow().as_ref().is_some_and(|out| out.state.drag.is_some()))
}

/// Hand a drag to the compositor. False when it can't be.
pub fn start(paths: &[PathBuf]) -> bool {
    poll();
    OUT.with(|o| o.borrow_mut().as_mut().is_some_and(|out| out.start(paths)))
}

impl Out {
    fn start(&mut self, paths: &[PathBuf]) -> bool {
        let Some(serial) = self.state.press.take() else {
            tracing::debug!("no press to start a drag from");
            return false;
        };
        tracing::debug!(serial, "drag handed to the compositor");
        if paths.is_empty() {
            return false;
        }
        // One dropped earlier and never collected gives way.
        if let Some(old) = self.state.drag.take() {
            old.end();
        }
        let p = fellowship_theme::colours();
        let pixels = picture(paths.first().is_some_and(|p| p.is_dir()), paths.len() > 1, rgb(p.raised), rgb(p.accent));
        let Some(buffer) = self.buffer(&pixels) else { return false };
        let source = self.manager.create_data_source(&self.qh, ());
        source.offer(URIS.into());
        source.offer(TEXT.into());
        source.set_actions(wl_data_device_manager::DndAction::Copy);
        let device = self.manager.get_data_device(&self.seat, &self.qh, ());
        let icon = self.compositor.create_surface(&self.qh, ());
        device.start_drag(Some(&source), &self.window, Some(&icon), serial);
        if icon.version() >= 5 {
            icon.attach(Some(&buffer), 0, 0);
            icon.offset(10, 10);
        } else {
            icon.attach(Some(&buffer), 10, 10);
        }
        icon.damage(0, 0, ICON as i32, ICON as i32);
        icon.commit();
        self.state.drag = Some(Drag { source, device, icon, buffer, paths: paths.to_vec(), dropped: false });
        let _ = self.connection.flush();
        true
    }

    fn buffer(&self, pixels: &[u8]) -> Option<wl_buffer::WlBuffer> {
        // SAFETY: a new descriptor, owned from here on.
        let fd = unsafe { libc::memfd_create(c"fellowship-drag".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        let mut file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        file.write_all(pixels).ok()?;
        let side = ICON as i32;
        let pool = self.shm.create_pool(file.as_fd(), side * side * 4, &self.qh, ());
        let buffer = pool.create_buffer(0, side, side, side * 4, wl_shm::Format::Argb8888, &self.qh, ());
        pool.destroy();
        Some(buffer)
    }
}

fn rgb(c: fellowship_theme::Rgb) -> [u8; 3] {
    [c.0, c.1, c.2]
}

/// A sheet with a turned corner, or a folder; two of them for several items.
/// ARGB, little-endian, as wl_shm wants it.
fn picture(folder: bool, several: bool, fill: [u8; 3], line: [u8; 3]) -> Vec<u8> {
    let inside = |x: i32, y: i32| -> bool {
        if folder {
            (4..40).contains(&x) && (14..36).contains(&y) || (4..18).contains(&x) && (9..14).contains(&y)
        } else {
            (8..36).contains(&x) && (4..40).contains(&y) && x - y < 22
        }
    };
    let shade = |x: i32, y: i32| -> Option<[u8; 3]> {
        if !inside(x, y) {
            return None;
        }
        let edge = [(2, 0), (-2, 0), (0, 2), (0, -2)].iter().any(|(dx, dy)| !inside(x + dx, y + dy));
        Some(if edge { line } else { fill })
    };
    let mut out = vec![0; ICON * ICON * 4];
    for (i, px) in out.chunks_mut(4).enumerate() {
        let (x, y) = ((i % ICON) as i32, (i / ICON) as i32);
        let colour = shade(x, y).or_else(|| several.then(|| shade(x - 6, y - 6)).flatten());
        if let Some([r, g, b]) = colour {
            px.copy_from_slice(&[b, g, r, 255]);
        }
    }
    out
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

fn contents(mime: &str, paths: &[PathBuf]) -> Option<Vec<u8>> {
    match mime {
        URIS => Some(paths.iter().map(|p| uri(p) + "\r\n").collect::<String>().into_bytes()),
        TEXT => Some(paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n").into_bytes()),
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
            let has = caps.contains(wl_seat::Capability::Pointer);
            if has && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            } else if !has {
                if let Some(pointer) = state.pointer.take().filter(|p| p.version() >= 3) {
                    pointer.release();
                }
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(state: &mut Self, _: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_pointer::Event::Button { serial, state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. } => state.press = Some(serial),
            wl_pointer::Event::Button { .. } | wl_pointer::Event::Leave { .. } => state.press = None,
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
        let Some(drag) = state.drag.as_mut().filter(|d| &d.source == source) else { return };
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
            wl_data_source::Event::DndDropPerformed => drag.dropped = true,
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished => {
                tracing::debug!(dropped = drag.dropped, "drag to another program over");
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
            wl_data_device::Event::DataOffer { id } => state.offers.push(id),
            // Nothing is taken in here: what comes back over the window is
            // refused by never being accepted.
            wl_data_device::Event::Leave | wl_data_device::Event::Drop | wl_data_device::Event::Selection { .. } => {
                state.offers.drain(..).for_each(|offer| offer.destroy());
            }
            _ => {}
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

delegate_noop!(State: ignore wl_data_offer::WlDataOffer);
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
    fn several_files_are_one_list() {
        let paths = [PathBuf::from("/a"), PathBuf::from("/b c")];
        assert_eq!(contents(URIS, &paths).unwrap(), b"file:///a\r\nfile:///b%20c\r\n");
        assert_eq!(contents(TEXT, &paths).unwrap(), b"/a\n/b c");
        assert!(contents("image/png", &paths).is_none());
    }

    #[test]
    fn the_picture_fills_its_buffer_and_is_not_blank() {
        for (folder, several) in [(false, false), (true, false), (false, true)] {
            let p = picture(folder, several, [1, 2, 3], [4, 5, 6]);
            assert_eq!(p.len(), ICON * ICON * 4);
            assert!(p.chunks(4).any(|px| px[3] == 255));
            assert_eq!(p[3], 0, "the corner is clear");
        }
    }
}
