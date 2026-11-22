//! File types from shared-mime-info: what a file is, in words, and which icon
//! shows it. Read once from `/usr/share/mime` (and the other data folders),
//! the same database every desktop uses.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const DIRECTORY: &str = "inode/directory";
pub const UNKNOWN: &str = "application/octet-stream";

#[derive(Default)]
pub struct Database {
    /// `*.txt` style patterns by lower-case extension, best weight kept.
    extensions: HashMap<String, (u32, String)>,
    /// Whole names (`Makefile`) and other patterns, in weight order.
    patterns: Vec<(u32, String, String)>,
    icons: HashMap<String, String>,
    generic: HashMap<String, String>,
    aliases: HashMap<String, String>,
    dirs: Vec<PathBuf>,
    comments: std::cell::RefCell<HashMap<String, String>>,
}

fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|d| !d.as_os_str().is_empty()) {
        dirs.push(home.join("mime"));
    } else if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/share/mime"));
    }
    let system = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(system.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("mime")));
    dirs
}

impl Database {
    pub fn load() -> Self {
        let mut db = Database { dirs: data_dirs(), ..Default::default() };
        // Later folders are lower priority, so read them first and let the
        // earlier ones overwrite.
        for dir in db.dirs.clone().iter().rev() {
            if let Ok(text) = std::fs::read_to_string(dir.join("globs2")) {
                for line in text.lines().filter(|l| !l.starts_with('#')) {
                    let mut parts = line.splitn(4, ':');
                    let (Some(weight), Some(mime), Some(glob)) = (parts.next(), parts.next(), parts.next()) else { continue };
                    let weight: u32 = weight.parse().unwrap_or(50);
                    if let Some(ext) = glob.strip_prefix("*.").filter(|e| !e.contains(['*', '?', '['])) {
                        let ext = ext.to_lowercase();
                        let better = db.extensions.get(&ext).is_none_or(|(w, _)| weight > *w);
                        if better {
                            db.extensions.insert(ext, (weight, mime.to_string()));
                        }
                    } else {
                        db.patterns.push((weight, glob.to_string(), mime.to_string()));
                    }
                }
            }
            for (file, map) in [("icons", &mut db.icons), ("generic-icons", &mut db.generic), ("aliases", &mut db.aliases)] {
                if let Ok(text) = std::fs::read_to_string(dir.join(file)) {
                    for line in text.lines() {
                        let mut parts = if file == "aliases" { line.splitn(2, ' ') } else { line.splitn(2, ':') };
                        if let (Some(a), Some(b)) = (parts.next(), parts.next()) {
                            map.insert(a.to_string(), b.to_string());
                        }
                    }
                }
            }
        }
        db.patterns.sort_by_key(|p| std::cmp::Reverse(p.0));
        db
    }

    /// The type of a file that isn't a folder, from its name (and, with no
    /// match, whether it can be run).
    pub fn guess(&self, name: &str, executable: bool) -> String {
        for (_, glob, mime) in &self.patterns {
            if !glob.contains(['*', '?', '[']) && glob == name {
                return mime.clone();
            }
        }
        let lower = name.to_lowercase();
        // The longest extension that is known: "x.tar.gz" before "x.gz".
        let mut rest = lower.as_str();
        while let Some(dot) = rest.find('.') {
            rest = &rest[dot + 1..];
            if let Some((_, mime)) = self.extensions.get(rest) {
                return mime.clone();
            }
        }
        for (_, glob, mime) in &self.patterns {
            if glob_match(glob, name) || glob_match(glob, &lower) {
                return mime.clone();
            }
        }
        if executable { "application/x-executable".into() } else { UNKNOWN.into() }
    }

    fn canonical<'a>(&'a self, mime: &'a str) -> &'a str {
        self.aliases.get(mime).map(String::as_str).unwrap_or(mime)
    }

    /// Icon names to try for a type, best first.
    pub fn icon_names(&self, mime: &str) -> Vec<String> {
        let mime = self.canonical(mime);
        let mut names = Vec::new();
        if let Some(icon) = self.icons.get(mime) {
            names.push(icon.clone());
        }
        names.push(mime.replace('/', "-"));
        if let Some(generic) = self.generic.get(mime) {
            names.push(generic.clone());
        }
        let media = mime.split('/').next().unwrap_or("application");
        names.push(format!("{media}-x-generic"));
        names.push("text-x-generic".into());
        names
    }

    /// The type in words ("Plain text document"), from its description file.
    pub fn describe(&self, mime: &str) -> String {
        let mime = self.canonical(mime).to_string();
        if let Some(found) = self.comments.borrow().get(&mime) {
            return found.clone();
        }
        let found = self
            .dirs
            .iter()
            .find_map(|d| std::fs::read_to_string(d.join(format!("{mime}.xml"))).ok())
            .and_then(|xml| first_comment(&xml))
            .map(|c| {
                let mut chars = c.chars();
                chars.next().map(|f| f.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
            })
            .unwrap_or_else(|| match mime.as_str() {
                DIRECTORY => "Folder".into(),
                UNKNOWN => "Unknown".into(),
                other => other.to_string(),
            });
        self.comments.borrow_mut().insert(mime, found.clone());
        found
    }
}

/// The untranslated `<comment>` of a type's XML.
fn first_comment(xml: &str) -> Option<String> {
    let mut rest = xml;
    while let Some(start) = rest.find("<comment") {
        let after = &rest[start..];
        let close = after.find('>')?;
        let tag = &after[..close];
        let body = &after[close + 1..];
        let end = body.find("</comment>")?;
        if !tag.contains("xml:lang") {
            return Some(body[..end].replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">"));
        }
        rest = &body[end..];
    }
    None
}

/// `*` and `?` globs, enough for the patterns shared-mime-info uses.
fn glob_match(glob: &str, name: &str) -> bool {
    fn go(g: &[char], n: &[char]) -> bool {
        match (g.first(), n.first()) {
            (None, None) => true,
            (Some('*'), _) => go(&g[1..], n) || (!n.is_empty() && go(g, &n[1..])),
            (Some('?'), Some(_)) => go(&g[1..], &n[1..]),
            (Some(a), Some(b)) if a == b => go(&g[1..], &n[1..]),
            _ => false,
        }
    }
    if glob.contains('[') {
        return false;
    }
    go(&glob.chars().collect::<Vec<_>>(), &name.chars().collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_common_types() {
        let db = Database::load();
        if db.extensions.is_empty() {
            return; // no shared-mime-info here
        }
        assert_eq!(db.guess("notes.txt", false), "text/plain");
        assert_eq!(db.guess("Photo.JPG", false), "image/jpeg");
        assert_eq!(db.guess("backup.tar.gz", false), "application/x-compressed-tar");
        assert_eq!(db.guess("Makefile", false), "text/x-makefile");
        assert_eq!(db.guess("mystery", true), "application/x-executable");
        assert_eq!(db.describe("text/plain").to_lowercase(), "plain text document");
        assert!(glob_match("*.tar.*", "a.tar.zst"));
    }
}
