//! User settings, stored as a small TOML file in the platform's config folder:
//! - Linux and other Unix: `$XDG_CONFIG_HOME/orc-tui/settings.toml`, else `~/.config/orc-tui/settings.toml`
//! - macOS: `~/Library/Application Support/orc-tui/settings.toml`
//! - Windows: `%APPDATA%\orc-tui\settings.toml`
//!
//! Only `[group]` headers, `key = value` lines and `#` comments (on a line of their own or after a
//! value, but not inside a quoted one) are understood. Settings are named by group and
//! key, as in `ui.theme`; `data_folder` comes before any group. Keys this version doesn't use are
//! kept when the file is rewritten.
//!
//! The bookmarks and notes files are read and written here too (`load_config`, `save_config`). A
//! file that can't be read, such as one an editor saved in another encoding, is never written over,
//! nor is a bookmarks or notes file with something in it that isn't understood (`Problem`).

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

const APP: &str = "orc-tui";

/// The order the settings file is written in: each group, then its keys. Groups and keys not
/// listed here follow, in alphabetical order.
const LAYOUT: &[(&str, &[&str])] = &[
    ("", &["data_folder"]),
    ("ui", &["theme", "colors", "text_width", "line_spacing", "margin_notes", "ruler", "hide_page_markers", "reduced_memory"]),
    ("last_place", &["book", "topic", "paragraph", "word"]),
];

#[derive(Default)]
pub struct Settings {
    values: BTreeMap<String, String>,
}

/// The app's config folder (see the module docs), or None if it can't be determined.
#[cfg(not(test))]
pub fn config_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        env("APPDATA")?
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))?
    };
    Some(dir.join(APP))
}

/// Tests save settings and bookmarks too, so they get a folder under `target/` instead of the
/// user's. Each test has its own (with `data_dir` beside it), emptied when the test first uses it: libtest runs each test on
/// a thread named after it, so tests running side by side don't see each other's files, nor
/// files left from an earlier run.
#[cfg(test)]
pub fn config_dir() -> Option<PathBuf> {
    thread_local! {
        static DIR: PathBuf = {
            let test = std::thread::current().name().unwrap_or("unnamed").replace("::", ".");
            let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/test-config")).join(test);
            let _ = fs::remove_dir_all(&dir);
            dir.join(APP)
        };
    }
    Some(DIR.with(PathBuf::clone))
}

/// The folder the CD's data files are copied to (see `copy`), or None if it can't be determined:
/// `$XDG_DATA_HOME/orc-tui`, else `~/.local/share/orc-tui` on Linux and other Unix;
/// `~/Library/Application Support/orc-tui` on macOS; `%LOCALAPPDATA%\orc-tui` on Windows.
#[cfg(not(test))]
pub fn data_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        env("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support")
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local/share")))?
    };
    Some(dir.join(APP))
}

/// For tests, a folder next to the test's own config folder (see `config_dir`).
#[cfg(test)]
pub fn data_dir() -> Option<PathBuf> {
    Some(config_dir()?.with_file_name("orc-tui-data"))
}

/// Location of the settings file, or None if no config folder can be determined.
pub fn path() -> Option<PathBuf> {
    config_file("settings.toml")
}

/// The file `name` in the config folder, or None if no config folder can be determined.
pub fn config_file(name: &str) -> Option<PathBuf> {
    Some(config_dir()?.join(name))
}

/// Config files that couldn't be read when they were loaded, or not all of them, and why.
/// `save_config` doesn't replace them: that would lose what wasn't loaded.
static UNREADABLE: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

fn unreadable_list() -> MutexGuard<'static, Vec<(PathBuf, String)>> {
    UNREADABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The config files that couldn't be read when they were loaded, by name, with why.
pub fn unreadable() -> Vec<(String, String)> {
    let dir = config_dir();
    unreadable_list()
        .iter()
        .filter(|(path, _)| path.parent() == dir.as_deref())
        .map(|(path, why)| (path.file_name().unwrap_or_default().to_string_lossy().into_owned(), why.clone()))
        .collect()
}

/// A config file's text: empty if there's no file yet. A byte order mark at the start, which
/// some editors add, is dropped.
fn read_text(path: &Path) -> io::Result<String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e),
    };
    let text = String::from_utf8(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "it isn't UTF-8 text"))?;
    Ok(match text.strip_prefix('\u{FEFF}') {
        Some(rest) => rest.to_string(),
        None => text,
    })
}

/// Reads a config file to load it: empty if there's no file yet or no config folder. A file that
/// can't be read is remembered, and `save_config` won't replace it for the rest of the session.
pub fn load_config(path: Option<PathBuf>) -> io::Result<String> {
    let Some(path) = path else { return Ok(String::new()) };
    read_text(&path).inspect_err(|e| set_unreadable(path, e.to_string()))
}

/// Remembers that the config file at `path` couldn't be read, or not all of it, and why, so
/// `save_config` won't replace it for the rest of the session. The first reason is kept.
pub fn set_unreadable(path: PathBuf, why: String) {
    let mut list = unreadable_list();
    if !list.iter().any(|(p, _)| *p == path) {
        list.push((path, why));
    }
}

/// The first thing in a config file that couldn't be understood, and its line. Saving the file
/// would lose it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Problem(Option<String>);

impl Problem {
    /// Records a problem on line `line` (from 1), unless there's one already.
    pub fn add(&mut self, line: usize, what: &str) {
        self.0.get_or_insert_with(|| format!("line {line}: {what}"));
    }

    /// Stops the file at `path` from being replaced this session, if there was a problem.
    pub fn protect(self, path: Option<PathBuf>) {
        if let (Some(why), Some(path)) = (self.0, path) {
            set_unreadable(path, why);
        }
    }
}

fn no_config_folder() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "no config folder found")
}

/// Writes a config file (see `write_atomic`), unless it couldn't be read when it was loaded.
pub fn save_config(path: Option<PathBuf>, text: &str) -> io::Result<()> {
    let path = path.ok_or_else(no_config_folder)?;
    if unreadable_list().iter().any(|(p, _)| *p == path) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        return Err(io::Error::other(format!("{name} couldn't be read when ORC-TUI started, so it isn't replaced")));
    }
    write_atomic(&path, text)
}

/// Held while the settings file is written. The reading place can be saved from another thread
/// when the app is told to stop, and every write goes through the same temporary file name.
static SAVE_LOCK: Mutex<()> = Mutex::new(());

fn save_lock() -> MutexGuard<'static, ()> {
    SAVE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `Settings::update` on the file at `path`. A file that can't be read is left alone rather than
/// replaced by one holding only the change.
fn update_at(path: &Path, change: impl FnOnce(&mut Settings)) -> io::Result<()> {
    let _lock = save_lock();
    let mut settings = Settings::parse(&read_text(path)?);
    change(&mut settings);
    write_atomic(path, &settings.format())
}

/// Writes a file in the config folder via a temporary file, flushed to disk before it replaces
/// the old one, so neither a crash nor a power cut can leave the file half-written. If writing
/// fails, the temporary file is deleted.
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // The process ID keeps two copies of the app saving at once from sharing the temporary file,
    // where one could move the other's half-written file into place.
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let write = || {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    }; // closed when it returns: Windows can't rename a file that is still open
    let result = write().and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// `line` without the `#` comment at its end, if any. A `#` inside a quoted value is part of it.
pub fn without_comment(line: &str) -> &str {
    let (mut quoted, mut escaped) = (false, false);
    for (i, c) in line.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '#' if !quoted => return &line[..i],
            _ => {}
        }
    }
    line
}

/// Reads a value written by `quote`; a value without quotes is taken as it is.
pub fn unquote(v: &str) -> String {
    let v = v.trim();
    let Some(inner) = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return v.to_string() };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(e @ ('"' | '\\')) => out.push(e),
            Some(e) => {
                out.push('\\');
                out.push(e);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Writes a value as a TOML basic string. Line breaks are escaped so a value always stays on its
/// own `key = "value"` line.
pub fn quote(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('"');
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl Settings {
    /// Loads the settings file; a missing or unreadable file gives empty settings, and one that
    /// can't be read isn't replaced by `save` (see `load_config`).
    pub fn load() -> Settings {
        Settings::parse(&load_config(path()).unwrap_or_default())
    }

    fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        let mut group = String::new();
        for line in text.lines() {
            let line = without_comment(line).trim();
            if line.is_empty() {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                group = name.trim().to_string();
            } else if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                let key = if group.is_empty() { k.to_string() } else { format!("{group}.{k}") };
                s.values.insert(key, unquote(v));
            }
        }
        s
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn set(&mut self, key: &str, value: &str) {
        self.values.insert(key.to_string(), value.to_string());
    }

    /// The folder the data was opened from last time.
    pub fn data_folder(&self) -> Option<&str> {
        self.get("data_folder")
    }

    pub fn set_data_folder(&mut self, folder: &str) {
        self.set("data_folder", folder);
    }

    /// Writes the settings file (with `save_config`, so it's never left half-written, nor written
    /// over if it couldn't be read) and returns its path.
    pub fn save(&self) -> io::Result<PathBuf> {
        let path = path().ok_or_else(no_config_folder)?;
        let _lock = save_lock();
        save_config(Some(path.clone()), &self.format())?;
        Ok(path)
    }

    /// Reads the settings file, applies `change` and writes it back, with no other write in
    /// between. Used to save the reading place when the app is told to stop (see `tui::shutdown`).
    pub fn update(change: impl FnOnce(&mut Settings)) -> io::Result<()> {
        update_at(&path().ok_or_else(no_config_folder)?, change)
    }

    /// The settings file's text, laid out as in `LAYOUT`. Numbers and true/false are written
    /// without quotes.
    fn format(&self) -> String {
        let mut groups: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
        for (key, v) in &self.values {
            let (group, k) = key.split_once('.').unwrap_or(("", key));
            groups.entry(group).or_default().push((k, v));
        }
        let rank = |order: &[&str], name: &str| order.iter().position(|&o| o == name).unwrap_or(order.len());
        let order: Vec<&str> = LAYOUT.iter().map(|&(g, _)| g).collect();
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by_key(|&(g, _)| (rank(&order, g), g));
        let mut text = String::from("# orc-tui settings\n");
        for (group, mut keys) in groups {
            let known = LAYOUT.iter().find(|&&(g, _)| g == group).map_or(&[][..], |&(_, k)| k);
            keys.sort_by_key(|&(k, _)| (rank(known, k), k));
            if !group.is_empty() {
                text.push_str(&format!("\n[{group}]\n"));
            }
            for (k, v) in keys {
                let number = !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) && (v == "0" || !v.starts_with('0'));
                let bare = number || v == "true" || v == "false";
                text.push_str(&format!("{k} = {}\n", if bare { v.to_string() } else { quote(v) }));
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_round_trip() {
        for s in ["", "plain", "a \"b\" c", "C:\\ORC\\", "\\\"", "\\n is not a newline", "two\nlines\r\n\tend", "ends with \\"] {
            let q = quote(s);
            assert!(!q.contains('\n') && !q.contains('\r'), "{q:?}");
            assert_eq!(unquote(&q), s);
        }
    }

    #[test]
    fn settings_are_written_in_groups() {
        let text = "# orc-tui settings\ndata_folder = \"C:\\\\ORC\"\nmystery = \"kept\"\n\n[ui]\nruler = true\ntheme = \"Midnight\"\n\n\
                    [last_place]\nword = 0\nbook = \"OPAR\"\ntopic = 478\n\n[zzz]\nmore = \"007\"\n";
        let s = Settings::parse(text);
        assert_eq!(s.get("data_folder"), Some("C:\\ORC"));
        assert_eq!(s.get("ui.theme"), Some("Midnight"));
        assert_eq!(s.get("last_place.topic"), Some("478"));
        assert_eq!(s.get("theme"), None);
        assert_eq!(
            s.format(),
            "# orc-tui settings\ndata_folder = \"C:\\\\ORC\"\nmystery = \"kept\"\n\n[ui]\ntheme = \"Midnight\"\nruler = true\n\n\
             [last_place]\nbook = \"OPAR\"\ntopic = 478\nword = 0\n\n[zzz]\nmore = \"007\"\n"
        );
    }

    #[test]
    fn comments_end_a_line_unless_quoted() {
        let text = "# settings\n[ui] # display\nruler = true # show it\ntheme = \"a \\\" # b\" # c\n\
                    [last_place]\n#topic = 5\nword = 3#\n[x]\ndata_folder = \"/mnt/disk#1/ORC\"  # the CD\n";
        let s = Settings::parse(text);
        assert_eq!(s.get("ui.ruler"), Some("true"));
        assert_eq!(s.get("ui.theme"), Some("a \" # b"));
        assert_eq!(s.get("last_place.topic"), None);
        assert_eq!(s.get("last_place.word"), Some("3"));
        assert_eq!(s.get("x.data_folder"), Some("/mnt/disk#1/ORC"));
    }

    #[test]
    fn unquote_reads_unquoted_and_unknown_escapes() {
        assert_eq!(unquote("  Wide "), "Wide");
        assert_eq!(unquote("\"a\\qb\""), "a\\qb");
    }

    #[test]
    fn update_changes_only_what_it_sets() {
        let mut s = Settings::default();
        s.set("ui.theme", "Nord");
        s.set("last_place.topic", "1");
        s.save().expect("save");
        Settings::update(|s| s.set("last_place.topic", "5")).expect("update");
        let s = Settings::load();
        assert_eq!(s.get("ui.theme"), Some("Nord"));
        assert_eq!(s.get("last_place.topic"), Some("5"));
    }

    #[test]
    fn updates_from_two_threads_both_land() {
        let path = path().expect("test config folder");
        let threads: Vec<_> = ["a.x", "b.y"]
            .into_iter()
            .map(|key| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for i in 0..50 {
                        update_at(&path, |s| s.set(key, &i.to_string())).expect("update");
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().expect("thread");
        }
        let s = Settings::parse(&fs::read_to_string(&path).expect("settings file"));
        assert_eq!((s.get("a.x"), s.get("b.y")), (Some("49"), Some("49")));
        let dir = path.parent().expect("config folder");
        let names: Vec<_> = fs::read_dir(dir).expect("config folder").map(|e| e.expect("entry").file_name()).collect();
        assert_eq!(names, ["settings.toml"], "no temporary file left");
    }

    #[test]
    fn a_file_that_cant_be_read_isnt_replaced() {
        let path = config_file("bookmarks.toml").expect("config folder");
        fs::create_dir_all(path.parent().expect("config folder")).expect("config folder");
        // Saved by an editor in Windows-1252: é is one byte, not UTF-8.
        let text = b"[[bookmark]]\nexcerpt = \"caf\xe9\"\n";
        fs::write(&path, text).expect("write");
        let err = load_config(Some(path.clone())).expect_err("not UTF-8");
        assert_eq!(err.to_string(), "it isn't UTF-8 text");
        assert_eq!(unreadable(), [("bookmarks.toml".to_string(), "it isn't UTF-8 text".to_string())]);
        let err = save_config(Some(path.clone()), "").expect_err("not replaced");
        assert_eq!(err.to_string(), "bookmarks.toml couldn't be read when ORC-TUI started, so it isn't replaced");
        assert_eq!(fs::read(&path).expect("read"), text, "left as it was");
        // Other files still save.
        save_config(config_file("marginalia.toml"), "x").expect("other files save");
    }

    #[test]
    fn a_missing_file_is_empty_and_a_byte_order_mark_is_dropped() {
        assert_eq!(load_config(path()).expect("no file yet"), "");
        let path = path().expect("config folder");
        fs::create_dir_all(path.parent().expect("config folder")).expect("config folder");
        fs::write(&path, "\u{FEFF}data_folder = \"/ORC\"\n").expect("write");
        assert_eq!(Settings::load().data_folder(), Some("/ORC"));
        assert!(unreadable().is_empty());
    }

    #[test]
    fn a_failed_save_leaves_no_temporary_file() {
        // A folder where the file goes can't be replaced by it.
        let path = path().expect("config folder");
        fs::create_dir_all(&path).expect("folder");
        Settings::default().save().expect_err("can't replace a folder");
        let dir = path.parent().expect("config folder");
        let names: Vec<_> = fs::read_dir(dir).expect("config folder").map(|e| e.expect("entry").file_name()).collect();
        assert_eq!(names, ["settings.toml"]);
    }
}
