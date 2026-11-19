//! Extract Here and Compress… (Chris's priority, 2026-11-19), as Strider's
//! own menu items rather than Engrampa's. The image's archivers do the
//! work: `tar` for tar files (compressed or not), `7z` for zip, 7z, rar,
//! ISO and the rest, `zip` to make zip files. Extracting unpacks into a
//! hidden folder beside the archive first, then, as Engrampa does, keeps a
//! single top-level item as it is or puts several in a folder named after
//! the archive, so nothing half-unpacked is left in sight and no name is
//! overwritten. Both are ordinary operations: progress, Cancel, and undo
//! (which moves what was made to the Trash).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    #[default]
    Zip,
    TarXz,
    TarGz,
    SevenZ,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Zip, Format::TarXz, Format::TarGz, Format::SevenZ];

    pub fn ext(self) -> &'static str {
        match self {
            Format::Zip => ".zip",
            Format::TarXz => ".tar.xz",
            Format::TarGz => ".tar.gz",
            Format::SevenZ => ".7z",
        }
    }
}

impl std::fmt::Display for Format {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Format::Zip => ".zip (opens anywhere)",
            Format::TarXz => ".tar.xz (smallest, Linux)",
            Format::TarGz => ".tar.gz (Linux)",
            Format::SevenZ => ".7z (small, needs 7-Zip on Windows)",
        })
    }
}

const TAR: [&str; 12] = [".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tbz", ".tbz2", ".tar.zst", ".tzst", ".tar.lz", ".tar.lzma"];
const SEVEN: [&str; 14] = [".zip", ".7z", ".rar", ".jar", ".iso", ".cab", ".gz", ".xz", ".bz2", ".zst", ".lzma", ".cpio", ".arj", ".apk"];

fn lower(name: &str) -> String {
    name.to_lowercase()
}

pub fn is_archive(name: &str) -> bool {
    let n = lower(name);
    TAR.iter().chain(SEVEN.iter()).any(|e| n.ends_with(e) && n.len() > e.len())
}

/// "Holiday.tar.gz" → "Holiday": the folder an archive of many items unpacks into.
pub fn stem(name: &str) -> String {
    let n = lower(name);
    let ext = TAR.iter().chain(SEVEN.iter()).filter(|e| n.ends_with(*e)).map(|e| e.len()).max().unwrap_or(0);
    let stem = &name[..name.len() - ext];
    if stem.is_empty() { name.to_string() } else { stem.to_string() }
}

/// The name free in `dir`: "Holiday", "Holiday (2)", "notes (2).txt".
pub fn free_name(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    let (base, ext) = match name.rfind('.') {
        Some(dot) if !is_dir && dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    (2..).map(|n| dir.join(format!("{base} ({n}){ext}"))).find(|p| p.symlink_metadata().is_err()).unwrap()
}

fn have(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}

/// Run a tool, stopping it if the operation is cancelled. Its own words
/// come back when it fails.
fn run(mut cmd: Command, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{program} couldn\u{2019}t be started: {e}"))?;
    let mut err = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(e) = &mut err {
            let _ = std::io::Read::read_to_string(e, &mut text);
        }
        text
    });
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(String::new());
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => {
                let text = reader.join().unwrap_or_default();
                let last = text.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("it stopped with an error").to_string();
                return Err(last);
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Unpack `archive` beside itself (in `dest`). Returns what it made.
pub fn extract(archive: &Path, dest: &Path, cancel: &Arc<AtomicBool>) -> Result<PathBuf, String> {
    let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let n = lower(&name);
    let tmp = dest.join(format!(".strider-extract-{}-{}", std::process::id(), stem(&name)));
    std::fs::create_dir(&tmp).map_err(|e| format!("\u{201c}{name}\u{201d} can\u{2019}t be extracted here: {e}"))?;
    let tar = TAR.iter().any(|e| n.ends_with(e));
    let cmd = if tar {
        let mut c = Command::new("tar");
        c.arg("-xf").arg(archive).arg("-C").arg(&tmp).arg("--no-same-owner");
        c
    } else if have("7z") {
        let mut c = Command::new("7z");
        c.args(["x", "-y", "-bd", "-bso0", "-bsp0"]).arg(format!("-o{}", tmp.display())).arg(archive);
        c
    } else if n.ends_with(".zip") || n.ends_with(".jar") {
        let mut c = Command::new("unzip");
        c.arg("-q").arg(archive).arg("-d").arg(&tmp);
        c
    } else {
        let _ = std::fs::remove_dir(&tmp);
        return Err(format!("\u{201c}{name}\u{201d} needs 7-Zip (the 7zip package) to be extracted."));
    };
    if let Err(why) = run(cmd, cancel) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(if why.is_empty() { why } else { format!("\u{201c}{name}\u{201d} couldn\u{2019}t be extracted: {why}") });
    }
    let top: Vec<PathBuf> = std::fs::read_dir(&tmp).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    let made = match top.as_slice() {
        [] => {
            let _ = std::fs::remove_dir(&tmp);
            return Err(format!("\u{201c}{name}\u{201d} is empty."));
        }
        [one] => {
            let item = one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let target = free_name(dest, &item, one.is_dir());
            std::fs::rename(one, &target).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir(&tmp);
            target
        }
        _ => {
            let target = free_name(dest, &stem(&name), true);
            std::fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
            target
        }
    };
    Ok(made)
}

/// Pack `sources` (all in one folder) into `target`, written under a
/// hidden name and renamed when whole.
pub fn compress(sources: &[PathBuf], target: &Path, format: Format, cancel: &Arc<AtomicBool>) -> Result<PathBuf, String> {
    let dir = sources.first().and_then(|p| p.parent()).ok_or("Nothing to compress.")?.to_path_buf();
    if sources.iter().any(|p| p.parent() != Some(dir.as_path())) {
        return Err("Compress items from one folder at a time.".into());
    }
    let names: Vec<std::ffi::OsString> = sources.iter().filter_map(|p| p.file_name().map(|n| n.to_os_string())).collect();
    let out_dir = target.parent().unwrap_or(&dir);
    let final_name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // The hidden name keeps the extension: tar picks its compression from it.
    let part = out_dir.join(format!(".strider-{}-{final_name}", std::process::id()));
    let _ = std::fs::remove_file(&part);
    let cmd = match format {
        Format::TarXz | Format::TarGz => {
            let mut c = Command::new("tar");
            c.arg("-caf").arg(&part).arg("-C").arg(&dir).arg("--").args(&names);
            c
        }
        Format::Zip if have("zip") => {
            let mut c = Command::new("zip");
            c.current_dir(&dir).args(["-r", "-q", "-y"]).arg(&part).arg("--").args(&names);
            c
        }
        Format::Zip | Format::SevenZ => {
            let mut c = Command::new("7z");
            c.current_dir(&dir).args(["a", "-y", "-bd", "-bso0", "-bsp0", if format == Format::Zip { "-tzip" } else { "-t7z" }]).arg(&part).arg("--").args(&names);
            c
        }
    };
    if let Err(why) = run(cmd, cancel) {
        let _ = std::fs::remove_file(&part);
        return Err(if why.is_empty() { why } else { format!("\u{201c}{final_name}\u{201d} couldn\u{2019}t be made: {why}") });
    }
    let target = free_name(out_dir, &final_name, false);
    std::fs::rename(&part, &target).map_err(|e| e.to_string())?;
    Ok(target)
}

/// "Compress…": the archive's name and kind, for what's selected.
pub struct CompressForm {
    pub sources: Vec<PathBuf>,
    pub name: String,
    pub format: Format,
    pub error: Option<String>,
}

pub const COMPRESS_ID: &str = "compress-name";

impl CompressForm {
    pub fn new(sources: Vec<PathBuf>) -> Self {
        let name = match sources.as_slice() {
            [one] => {
                let n = one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if one.is_dir() { n } else { n.rsplit_once('.').filter(|(s, _)| !s.is_empty()).map(|(s, _)| s.to_string()).unwrap_or(n) }
            }
            _ => "Archive".into(),
        };
        CompressForm { sources, name, format: Format::Zip, error: None }
    }

    /// Where the archive goes, or why it can't.
    pub fn target(&self) -> Result<PathBuf, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Give the archive a name.".into());
        }
        if name.contains('/') {
            return Err("A name can\u{2019}t contain \u{201c}/\u{201d}.".into());
        }
        let dir = self.sources.first().and_then(|p| p.parent()).ok_or("Nothing to compress.")?;
        let file = if lower(name).ends_with(self.format.ext()) { name.to_string() } else { format!("{name}{}", self.format.ext()) };
        let target = dir.join(&file);
        if target.symlink_metadata().is_ok() {
            return Err(format!("\u{201c}{file}\u{201d} is already here. Choose another name."));
        }
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_archive("Holiday.tar.gz"));
        assert!(is_archive("photos.ZIP"));
        assert!(!is_archive("notes.txt"));
        assert!(!is_archive(".zip"));
        assert_eq!(stem("Holiday.tar.gz"), "Holiday");
        assert_eq!(stem("photos.zip"), "photos");
    }

    #[test]
    fn round_trips_through_each_format() {
        let root = std::env::temp_dir().join(format!("strider-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/Trip")).unwrap();
        std::fs::write(root.join("src/Trip/a.txt"), "alpha").unwrap();
        std::fs::write(root.join("src/b.txt"), "beta").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        for format in Format::ALL {
            if format == Format::SevenZ && !have("7z") {
                continue;
            }
            let sources = vec![root.join("src/Trip"), root.join("src/b.txt")];
            let made = compress(&sources, &root.join(format!("src/Both{}", format.ext())), format, &cancel).unwrap();
            let out = root.join(format!("out-{}", format.ext().trim_start_matches('.')));
            std::fs::create_dir_all(&out).unwrap();
            // Two items inside: they come out in a folder named after the archive.
            let folder = extract(&made, &out, &cancel).unwrap();
            assert_eq!(folder, out.join("Both"), "{format:?}");
            assert_eq!(std::fs::read_to_string(folder.join("Trip/a.txt")).unwrap(), "alpha");
            assert_eq!(std::fs::read_to_string(folder.join("b.txt")).unwrap(), "beta");
            // Again: the name is taken, so it's "Both (2)", and nothing hidden is left.
            assert_eq!(extract(&made, &out, &cancel).unwrap(), out.join("Both (2)"));
            let hidden = std::fs::read_dir(&out).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with('.')).count();
            assert_eq!(hidden, 0);
            std::fs::remove_file(&made).unwrap();
        }
        // One folder inside: it comes out as itself.
        let one = compress(&[root.join("src/Trip")], &root.join("src/Trip.zip"), Format::Zip, &cancel).unwrap();
        let out = root.join("single");
        std::fs::create_dir_all(&out).unwrap();
        assert_eq!(extract(&one, &out, &cancel).unwrap(), out.join("Trip"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
