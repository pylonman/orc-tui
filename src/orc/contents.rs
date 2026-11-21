//! Reading the contents index, CNT.IDX, into the tree of folders and books shown as the library.

use super::find_files::TitleLocation;
use super::title::{cp1252_to_string, Title};
use std::fs;
use std::path::Path;

/// One entry of the contents tree: a folder or a book backed by a group.
#[derive(Clone)]
pub struct LibraryEntry {
    /// Dotted hierarchy, e.g. "0020.0001".
    pub id: String,
    /// '+' for a folder; anything else is a book. (The CD's CNT.IDX marks every book 'G'.)
    pub kind: char,
    /// For a book, the name of its group in OBJ.aaa, spelled as OBJ.aaa spells it (CNT.IDX's own
    /// spelling often differs in case), so book names can be compared with `==`.
    pub group: String,
    pub label: String,
    pub children: Vec<LibraryEntry>,
}

impl LibraryEntry {
    pub fn is_folder(&self) -> bool {
        self.kind == '+'
    }
}

/// The books in a contents tree, in library order (depth-first).
pub fn books(entries: &[LibraryEntry]) -> impl Iterator<Item = &LibraryEntry> {
    let mut stack = vec![entries.iter()];
    std::iter::from_fn(move || loop {
        match stack.last_mut()?.next() {
            Some(e) => {
                stack.push(e.children.iter());
                return Some(e);
            }
            None => _ = stack.pop(),
        }
    })
    .filter(|e| !e.is_folder())
}

fn read_lines(path: &Path) -> Vec<Vec<u8>> {
    let Ok(data) = fs::read(path) else { return Vec::new() };
    data.split(|&b| b == b'\n').map(|l| l.strip_suffix(b"\r").unwrap_or(l).to_vec()).collect()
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

/// Reads CNT.IDX into a tree.
pub fn load_library(loc: &TitleLocation, title: &Title) -> Vec<LibraryEntry> {
    let mut roots = Vec::new();
    // Line 1: the data file's name (Obj.aaa). Then records: "@", id, type, group, 3 unused,
    // label, 4 numbers. A line starting with "!" ends the list.
    let lines = read_lines(&loc.index);
    let text = |i: usize| String::from_utf8_lossy(&lines[i]).into_owned();
    let mut i = 1;
    while i < lines.len() {
        if lines[i].first() == Some(&b'!') {
            if i > 1 {
                break;
            }
            i += 1; // the "!" right after the first line is a header marker
            continue;
        }
        if lines[i] != b"@" || i + 7 >= lines.len() {
            i += 1;
            continue;
        }
        let mut e = LibraryEntry {
            id: text(i + 1),
            kind: lines[i + 2].first().map_or('+', |&c| char::from(c)),
            group: text(i + 3),
            label: cp1252_to_string(&lines[i + 7]),
            children: Vec::new(),
        };
        // Books take OBJ.aaa's spelling of their group; index entries with no group in OBJ.aaa are
        // skipped.
        let keep = e.is_folder() || title.group(&e.group).map(|g| e.group.clone_from(&g.name)).is_some();
        if keep {
            insert(&mut roots, e);
        }
        i += 12;
    }
    roots
}
