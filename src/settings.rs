//! User settings, stored as a small TOML file in the platform's config folder:
//! - Linux and other Unix: `$XDG_CONFIG_HOME/orc-tui/settings.toml`, else `~/.config/orc-tui/settings.toml`
//! - macOS: `~/Library/Application Support/orc-tui/settings.toml`
//! - Windows: `%APPDATA%\orc-tui\settings.toml`
//!
//! Only flat `key = "value"` lines are understood; keys this version doesn't use are kept when
//! the file is rewritten.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const APP: &str = "orc-tui";

#[derive(Default)]
pub struct Settings {
    values: BTreeMap<String, String>,
}

/// The app's config folder (see the module docs), or None if it can't be determined.
pub fn config_dir() -> Option<PathBuf> {
    // Tests save settings and bookmarks too; they must never touch the user's real ones.
    if cfg!(test) {
        return Some(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/target/test-config")).join(APP));
    }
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

/// Moves the settings and bookmarks saved under the app's old name (orc-rs) to its config folder,
/// the first time it runs under the new name.
pub fn move_old_config() {
    let Some(dir) = config_dir() else { return };
    let old = dir.with_file_name("orc-rs");
    if old.is_dir() && !dir.exists() {
        let _ = fs::rename(old, dir);
    }
}

/// Location of the settings file, or None if no config folder can be determined.
pub fn path() -> Option<PathBuf> {
    Some(config_dir()?.join("settings.toml"))
}

/// Writes a file in the config folder via a temporary file, so a crash can't leave it
/// half-written.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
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
    /// Loads the settings file; a missing or unreadable file gives empty settings.
    pub fn load() -> Settings {
        let mut s = Settings::default();
        let Some(text) = path().and_then(|p| fs::read_to_string(p).ok()) else { return s };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                s.values.insert(k.trim().to_string(), unquote(v));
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

    pub fn remove(&mut self, key: &str) {
        self.values.remove(key);
    }

    /// Writes the settings file (via a temporary file, so a crash can't leave it half-written)
    /// and returns its path.
    pub fn save(&self) -> io::Result<PathBuf> {
        let path = path().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no config folder found"))?;
        let mut text = String::from("# orc-tui settings\n");
        for (k, v) in &self.values {
            text.push_str(&format!("{k} = {}\n", quote(v)));
        }
        write_atomic(&path, &text)?;
        Ok(path)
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
    fn unquote_reads_unquoted_and_unknown_escapes() {
        assert_eq!(unquote("  Wide "), "Wide");
        assert_eq!(unquote("\"a\\qb\""), "a\\qb");
    }
}
