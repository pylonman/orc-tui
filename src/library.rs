//! Locating a title on disk and reading its contents index (CNT.IDX).

use crate::title::{cp1252_to_string, Title};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// One entry of the contents tree: a folder ('+') or a book backed by a group ('G').
#[derive(Clone)]
pub struct LibraryEntry {
    /// Dotted hierarchy, e.g. "0020.0001".
    pub id: String,
    pub kind: char,
    /// Group name for books.
    pub group: String,
    pub label: String,
    pub children: Vec<LibraryEntry>,
}

pub struct TitleLocation {
    /// e.g. D:\OBJ.aaa
    pub title: PathBuf,
    /// CNT.IDX, when the title has one.
    pub index: Option<PathBuf>,
}

/// Finds a file in `dir` ignoring case (the CD's index says "Obj.aaa" for "OBJ.aaa").
pub fn find_no_case(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.exists() {
        return Some(exact);
    }
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name)))
}

fn read_lines(path: &Path) -> Vec<Vec<u8>> {
    let Ok(data) = fs::read(path) else { return Vec::new() };
    data.split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l).to_vec())
        .collect()
}

fn is_title_file(p: &Path) -> bool {
    let mut magic = [0u8; 4];
    fs::File::open(p).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && magic == [0x3F, 0x5F, 0x03, 0x00]
}

/// Resolves a title from a folder or file. A folder is searched the way ui_mv32.exe does it:
/// the first line of its CNT.IDX names the title file.
pub fn locate_title(folder_or_file: &Path) -> Option<TitleLocation> {
    if folder_or_file.is_file() {
        let dir = match folder_or_file.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        return Some(TitleLocation { title: folder_or_file.to_path_buf(), index: find_no_case(dir, "CNT.IDX") });
    }
    if !folder_or_file.is_dir() {
        return None;
    }
    if let Some(idx) = find_no_case(folder_or_file, "CNT.IDX") {
        if let Some(first) = read_lines(&idx).first() {
            let name = String::from_utf8_lossy(first).into_owned();
            if let Some(title) = find_no_case(folder_or_file, &name) {
                return Some(TitleLocation { title, index: Some(idx) });
            }
        }
    }
    // No index: take the first file that is a WinHelp/MediaView container.
    fs::read_dir(folder_or_file).ok()?.flatten().map(|e| e.path()).find_map(|p| {
        let ext = p.extension()?.to_string_lossy().to_ascii_lowercase();
        ((ext == "aaa" || ext == "mvb") && is_title_file(&p)).then_some(TitleLocation { title: p, index: None })
    })
}

/// The folder the CD's setup installs to by default, under Program Files (x86).
const INSTALL_FOLDER: &str = r"Oliver Computing\The Objectivism Research CDROM";

/// Windows Installer records where the CD's setup (Obj_CDROM.msi 2.0.2.0) put ui_mv32.exe under
/// `<this key>\<user SID>\Components\<the exe's component>`. The component is
/// {E4D748C3-D45A-489A-8DF7-5BCFC1953D93}, written in the Installer's packed form; S-1-5-18 is
/// an install for all users.
const INSTALLER_USERDATA: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData";
const UI_MV32_COMPONENT: &str = "3C847D4EA54DA984D87FB5FC1C59D339";

/// Output of `reg query <key>`, or nothing if it fails.
fn reg_query(key: &str) -> String {
    std::process::Command::new("reg")
        .args(["query", key])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// The paths in `reg query` output, from value lines like "    <name>    REG_SZ    C:\...\ui_mv32.exe".
fn reg_paths(output: &str) -> Vec<PathBuf> {
    output
        .lines()
        .filter_map(|l| l.split_once("REG_SZ"))
        .map(|(_, value)| value.trim())
        .filter(|value| value.contains('\\'))
        .map(PathBuf::from)
        .collect()
}

/// The folders, for each Windows user, that the CD's setup installed ui_mv32.exe into.
fn installed_folders() -> Vec<PathBuf> {
    reg_query(INSTALLER_USERDATA)
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("HKEY_") && l.contains(r"\UserData\"))
        .flat_map(|user| reg_paths(&reg_query(&format!(r"{user}\Components\{UI_MV32_COMPONENT}"))))
        .filter_map(|exe| exe.parent().map(Path::to_path_buf))
        .collect()
}

/// Folders searched when no path is given: the current directory and the executable's directory;
/// on Windows also the CD's default install folder, then wherever the registry says its setup
/// installed the program. The registry is only asked if no earlier folder has the data.
pub fn default_search_folders() -> impl Iterator<Item = PathBuf> {
    let cwd = std::env::current_dir().ok();
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let program_files: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter(|_| cfg!(windows))
        .filter_map(std::env::var_os)
        .map(|dir| PathBuf::from(dir).join(INSTALL_FOLDER))
        .collect();
    let installed = std::iter::once_with(|| if cfg!(windows) { installed_folders() } else { Vec::new() }).flatten();
    cwd.into_iter().chain(exe_dir).chain(program_files).chain(installed)
}

/// Finds the most recent entry with the given id, depth-first.
fn find_mut<'a>(entries: &'a mut [LibraryEntry], id: &str) -> Option<&'a mut LibraryEntry> {
    for e in entries.iter_mut().rev() {
        if e.id == id {
            return Some(e);
        }
        if let Some(hit) = find_mut(&mut e.children, id) {
            return Some(hit);
        }
    }
    None
}

/// Attaches entries to their parent by dotted id ("0010.0001" goes under "0010").
fn insert(roots: &mut Vec<LibraryEntry>, e: LibraryEntry) {
    if let Some(dot) = e.id.rfind('.') {
        if let Some(parent) = find_mut(roots, &e.id[..dot]) {
            parent.children.push(e);
            return;
        }
    }
    roots.push(e);
}

/// Reads CNT.IDX into a tree. Without an index, every group in the title becomes a book.
pub fn load_library(loc: &TitleLocation, title: &Title) -> Vec<LibraryEntry> {
    let mut roots = Vec::new();
    if let Some(index) = &loc.index {
        // Line 1: title file. Then records: "@", id, type, group, 3 unused, label, 4 numbers.
        // A line starting with "!" ends the list.
        let lines = read_lines(index);
        let text = |i: usize| String::from_utf8_lossy(&lines[i]).into_owned();
        let mut i = 1;
        while i < lines.len() {
            if lines[i].first() == Some(&b'!') {
                if i > 1 {
                    break;
                }
                i += 1; // the "!" right after the title line is a header marker
                continue;
            }
            if lines[i] != b"@" || i + 7 >= lines.len() {
                i += 1;
                continue;
            }
            let e = LibraryEntry {
                id: text(i + 1),
                kind: lines[i + 2].first().map_or('+', |&c| char::from(c)),
                group: text(i + 3),
                label: cp1252_to_string(&lines[i + 7]),
                children: Vec::new(),
            };
            // Skip index entries with no group in the title.
            if e.kind == '+' || title.group(&e.group).is_some() {
                insert(&mut roots, e);
            }
            i += 12;
        }
    }
    if roots.is_empty() {
        let children = title
            .groups()
            .iter()
            .map(|g| LibraryEntry {
                id: format!("0.{}", g.name),
                kind: 'G',
                group: g.name.clone(),
                label: g.name.clone(),
                children: Vec::new(),
            })
            .collect();
        roots.push(LibraryEntry { id: "0".into(), kind: '+', group: String::new(), label: "Books".into(), children });
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_install_paths_from_reg_output() {
        // As printed by `reg query` for the key in the Installer's UserData.
        let output = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Installer\\UserData\\S-1-5-18\\Components\\3C847D4EA54DA984D87FB5FC1C59D339\r\n    \
                      8A5D74F41C5142448915DA106AC6BA2B    REG_SZ    C:\\Program Files (x86)\\Oliver Computing\\The Objectivism Research CDROM\\ui_mv32.exe\r\n\r\n";
        assert_eq!(
            reg_paths(output),
            [PathBuf::from(r"C:\Program Files (x86)\Oliver Computing\The Objectivism Research CDROM\ui_mv32.exe")]
        );
        assert!(reg_paths("    (Default)    REG_SZ    (value not set)\r\n").is_empty());
        assert!(reg_paths("ERROR: The system was unable to find the specified registry key or value.").is_empty());
    }
}
