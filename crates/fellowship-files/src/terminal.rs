//! Open in Terminal: a terminal in a folder, a text file in an editor in
//! one, and a program run in one. Nothing is run unless it was asked for by
//! name in the menu.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use fellowship_apps::OwnSession;
use gio::prelude::*;

/// What a terminal can do with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct For {
    /// It is text: it opens in an editor.
    pub open: bool,
    /// It is a program or a script that may be run.
    pub run: bool,
}

/// Terminals, best first: FellowshipOS's, then whatever the system offers.
/// Each takes the command after `-e`.
const TERMINALS: [&str; 4] = ["foot", "x-terminal-emulator", "konsole", "xterm"];
const EDITORS: [&str; 4] = ["sensible-editor", "nano", "vim", "vi"];

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// The terminal there is, if any.
fn terminal() -> Option<&'static str> {
    TERMINALS.into_iter().find(|t| on_path(t))
}

pub fn available() -> bool {
    terminal().is_some()
}

/// Where a path is on this computer: itself, or, for a place on a server,
/// where GVfs shows it. None when it is nowhere a terminal could go.
pub fn local(path: &Path) -> Option<PathBuf> {
    if !crate::places::is_uri(path) {
        return Some(path.to_path_buf());
    }
    gio::File::for_uri(&path.to_string_lossy()).path()
}

/// What a terminal can do with this file. Reads its first bytes: the name
/// doesn't say whether a file is a program, and on a USB stick every file is
/// marked as one.
pub fn for_file(path: &Path, mime: &str) -> For {
    use std::os::unix::fs::PermissionsExt;
    // Only plain files: opening a pipe to look inside would wait for ever.
    let Ok(meta) = std::fs::metadata(path) else { return For::default() };
    if !meta.is_file() {
        return For::default();
    }
    let mut start = Vec::new();
    if std::fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut start)).is_err() {
        return For::default();
    }
    let marked = meta.permissions().mode() & 0o111 != 0;
    let program = start.starts_with(b"\x7fELF") || start.starts_with(b"#!");
    let says_text = gio::content_type_is_a(mime, "text/plain");
    For { open: says_text || is_text(&start), run: marked && program }
}

/// Text, going by its beginning. An empty file is.
fn is_text(start: &[u8]) -> bool {
    if start.contains(&0) {
        return false;
    }
    match std::str::from_utf8(start) {
        Ok(_) => true,
        // A letter cut in two at the end of what was read.
        Err(e) => e.error_len().is_none() && e.valid_up_to() > 0,
    }
}

/// The words of `$VISUAL` or `$EDITOR`, else an editor that is installed.
fn editor() -> Option<Vec<String>> {
    let chosen = ["VISUAL", "EDITOR"].into_iter().find_map(|v| std::env::var(v).ok().filter(|e| !e.trim().is_empty()));
    match chosen {
        Some(words) => Some(words.split_whitespace().map(Into::into).collect()),
        None => EDITORS.into_iter().find(|e| on_path(e)).map(|e| vec![e.to_string()]),
    }
}

/// A terminal in a folder.
pub fn open_folder(dir: &Path) -> Result<(), String> {
    start(dir, &[])
}

/// A text file in an editor, in a terminal in its folder.
pub fn open_file(file: &Path) -> Result<(), String> {
    let mut words = editor().ok_or("No text editor for the terminal is installed.")?;
    // A whole path, so a name that begins with a dash is still a file.
    words.push(file.to_str().ok_or("Its name can\u{2019}t be passed to an editor.")?.to_string());
    start(file.parent().unwrap_or(Path::new("/")), &words)
}

/// Run a program in a terminal in its folder, which stays until Enter, so
/// what it said can be read.
pub fn run_file(file: &Path) -> Result<(), String> {
    // The file is an argument, never part of the script.
    const KEEP: &str = r#""$1"; code=$?; printf '\n[Finished with code %s. Press Enter to close.]' "$code"; read -r _"#;
    let path = file.to_str().ok_or("Its name can\u{2019}t be passed to a terminal.")?;
    start(file.parent().unwrap_or(Path::new("/")), &["sh", "-c", KEEP, "sh", path].map(String::from))
}

fn start(dir: &Path, words: &[String]) -> Result<(), String> {
    let program = terminal().ok_or("No terminal is installed.")?;
    let mut command = Command::new(program);
    if !words.is_empty() {
        command.arg("-e").args(words);
    }
    // Some shells believe PWD over where they were started.
    command.current_dir(dir).env("PWD", dir);
    let mut child = command.own_session().spawn().map_err(|e| format!("Couldn\u{2019}t open a terminal in {}: {e}", dir.display()))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn what_a_terminal_can_do_with_a_file() {
        let dir = std::env::temp_dir().join(format!("strider-terminal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, body: &[u8], mode: u32| {
            let p = dir.join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            p
        };
        let on = |p: PathBuf, mime| {
            let f = for_file(&p, mime);
            (f.open, f.run)
        };
        let unknown = crate::mime::UNKNOWN;
        assert_eq!(on(file("script", b"#!/bin/sh\necho hi\n", 0o755), unknown), (true, true));
        assert_eq!(on(file("script.sh", b"#!/bin/sh\n", 0o644), "application/x-shellscript"), (true, false), "not marked to run");
        assert_eq!(on(file("tool", b"\x7fELF\x02\x01\x00\x00", 0o755), "application/x-executable"), (false, true));
        assert_eq!(on(file("README", "caf\u{e9}".as_bytes(), 0o644), unknown), (true, false));
        assert_eq!(on(file("notes.txt", b"on a USB stick", 0o777), "text/plain"), (true, false), "marked to run, but not a program");
        assert_eq!(on(file("photo.jpg", b"\xff\xd8\xff\xe0\x00\x10", 0o755), "image/jpeg"), (false, false));
        assert_eq!(on(dir.clone(), "inode/directory"), (false, false));
        assert_eq!(on(dir.join("gone"), "text/plain"), (false, false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_letter_cut_in_two_is_still_text() {
        let mut start = vec![b'a'; 4095];
        start.push(0xc3);
        assert!(is_text(&start));
        assert!(!is_text(b"\xff\xfe\xfd"));
        assert!(is_text(b""));
    }
}
