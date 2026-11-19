//! Picture thumbnails for the icon view, made in the background.
//!
//! The thumbnails live in the shared freedesktop cache
//! (`$XDG_CACHE_HOME/thumbnails/normal` for 128 px, `large` for 256 px),
//! named by the MD5 of the picture's URI and stamped with its modification
//! time, so any file manager or file dialog can reuse them and a picture
//! that changes is never shown stale.
//!
//! A few worker threads take jobs from a queue that the view replaces as you
//! scroll: only the pictures in sight are asked for, newest request first,
//! and nothing heavy ever runs on the window's own thread.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use crate::md5;

/// Pictures bigger than this aren't thumbnailed (old Nautilus had a limit
/// too); they keep their type icon.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Size {
    Normal,
    Large,
}

impl Size {
    pub fn for_icon(px: f32) -> Size {
        if px > 128.0 { Size::Large } else { Size::Normal }
    }
    fn pixels(self) -> u32 {
        match self {
            Size::Normal => 128,
            Size::Large => 256,
        }
    }
    fn folder(self) -> &'static str {
        match self {
            Size::Normal => "normal",
            Size::Large => "large",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub path: PathBuf,
    /// The picture's modification time, in seconds since 1970.
    pub mtime: u64,
    pub size: Size,
}

/// A finished thumbnail, or `None` in `pixels` if the picture couldn't be
/// read.
#[derive(Debug, Clone)]
pub struct Done {
    pub path: PathBuf,
    pub mtime: u64,
    pub size: Size,
    pub pixels: Option<(u32, u32, Vec<u8>)>,
    pub from_cache: bool,
    pub ms: u64,
}

struct Queue {
    jobs: VecDeque<Job>,
}

pub struct Thumbnailer {
    queue: Arc<(Mutex<Queue>, Condvar)>,
}

impl Thumbnailer {
    /// Start the workers. Results arrive on the returned stream.
    pub fn start() -> (Thumbnailer, iced::futures::channel::mpsc::UnboundedReceiver<Done>) {
        let queue = Arc::new((Mutex::new(Queue { jobs: VecDeque::new() }), Condvar::new()));
        let (tx, rx) = iced::futures::channel::mpsc::unbounded();
        let workers = std::thread::available_parallelism().map(|n| (n.get() / 2).clamp(1, 4)).unwrap_or(2);
        for _ in 0..workers {
            let queue = queue.clone();
            let tx = tx.clone();
            std::thread::spawn(move || {
                loop {
                    let job = {
                        let (lock, ready) = &*queue;
                        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(job) = q.jobs.pop_front() {
                                break job;
                            }
                            q = ready.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let started = std::time::Instant::now();
                    let (pixels, from_cache) = make(&job);
                    let done = Done { path: job.path, mtime: job.mtime, size: job.size, pixels, from_cache, ms: started.elapsed().as_millis() as u64 };
                    if tx.unbounded_send(done).is_err() {
                        return;
                    }
                }
            });
        }
        (Thumbnailer { queue }, rx)
    }

    /// Replace whatever is still waiting with these jobs: the pictures in
    /// sight now. Jobs already being made finish anyway.
    pub fn want(&self, jobs: Vec<Job>) {
        let (lock, ready) = &*self.queue;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.jobs = jobs.into();
        ready.notify_all();
    }
}

/// `file:///home/chris/My%20Photos/a.jpg`, as the thumbnail spec names it.
pub fn uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~!$&'()*+,;=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn cache_home() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| crate::places::home().join(".cache"))
        .join("thumbnails")
}

pub fn cache_file(path: &Path, size: Size) -> PathBuf {
    cache_home().join(size.folder()).join(format!("{}.png", md5::hex(uri(path).as_bytes())))
}

/// The thumbnail: from the cache when it's still current, else made from the
/// picture and saved for next time.
fn make(job: &Job) -> (Option<(u32, u32, Vec<u8>)>, bool) {
    // Tests can hold each new thumbnail back, standing in for big photos.
    if let Some(ms) = std::env::var("FELLOWSHIP_FILES_THUMB_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        let cached = read_cached(&cache_file(&job.path, job.size), job.mtime);
        if cached.is_some() {
            return (cached, true);
        }
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    let file = cache_file(&job.path, job.size);
    if let Some(found) = read_cached(&file, job.mtime) {
        return (Some(found), true);
    }
    let made = scale(&job.path, job.size.pixels());
    if let Some((w, h, rgba)) = &made {
        if let Err(e) = save(&file, &job.path, job.mtime, *w, *h, rgba) {
            tracing::debug!("couldn't keep the thumbnail for {}: {e}", job.path.display());
        }
    }
    (made, false)
}

fn read_cached(file: &Path, mtime: u64) -> Option<(u32, u32, Vec<u8>)> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).ok()?));
    let mut reader = decoder.read_info().ok()?;
    let current = reader
        .info()
        .uncompressed_latin1_text
        .iter()
        .find(|t| t.keyword == "Thumb::MTime")
        .is_some_and(|t| t.text.trim() == mtime.to_string());
    if !current {
        return None;
    }
    let mut buf = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (frame.width, frame.height);
    let data = &buf[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data.chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        _ => return None,
    };
    (frame.bit_depth == png::BitDepth::Eight).then_some((w, h, rgba))
}

fn scale(path: &Path, max: u32) -> Option<(u32, u32, Vec<u8>)> {
    let size = std::fs::metadata(path).ok()?.len();
    if size == 0 || size > MAX_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    let small = if picture.width() > max || picture.height() > max { picture.thumbnail(max, max) } else { picture };
    let rgba = small.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// Write the thumbnail as the spec asks: a PNG carrying the picture's URI and
/// modification time, readable only by its owner, swapped into place whole.
fn save(file: &Path, source: &Path, mtime: u64, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let dir = file.parent().unwrap_or(Path::new("."));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let tmp = dir.join(format!(".{}.fellowship-{}", file.file_name().and_then(|n| n.to_str()).unwrap_or("thumb"), std::process::id()));
    {
        let out = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(out), w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let text = |k: &str, v: String| (k.to_string(), v);
        for (k, v) in [
            text("Thumb::URI", uri(source)),
            text("Thumb::MTime", mtime.to_string()),
            text("Thumb::Size", std::fs::metadata(source).map(|m| m.len()).unwrap_or(0).to_string()),
            text("Software", "Fellowship Files".into()),
        ] {
            encoder.add_text_chunk(k, v).map_err(std::io::Error::other)?;
        }
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(rgba).map_err(std::io::Error::other)?;
        writer.finish().map_err(std::io::Error::other)?;
    }
    std::fs::rename(&tmp, file)

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_and_names_follow_the_spec() {
        assert_eq!(uri(Path::new("/home/jens/photos/me.png")), "file:///home/jens/photos/me.png");
        assert_eq!(uri(Path::new("/tmp/My Photos/é.jpg")), "file:///tmp/My%20Photos/%C3%A9.jpg");
        // The spec's own example.
        assert!(cache_file(Path::new("/home/jens/photos/me.png"), Size::Normal).ends_with("normal/c6ee772d9e49320e97ec29a7eb5b1697.png"));
    }

    #[test]
    fn a_thumbnail_is_saved_and_only_trusted_for_its_mtime() {
        let dir = std::env::temp_dir().join(format!("fellowship-thumb-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.png");
        let rgba = vec![200u8; 4 * 4 * 4];
        save(&file, Path::new("/x/y.jpg"), 1234, 4, 4, &rgba).unwrap();
        assert_eq!(read_cached(&file, 1234).map(|(w, h, p)| (w, h, p.len())), Some((4, 4, 64)));
        assert!(read_cached(&file, 1235).is_none(), "a changed picture's old thumbnail must not be used");
        std::fs::remove_dir_all(dir).ok();
    }
}
