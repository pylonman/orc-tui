//! Reading the contents index, CNT.IDX, into the tree of folders and books shown as the library.

use super::find_files::TitleLocation;
use super::cp1252::cp1252_to_string;
use super::title::Title;
use std::fs;
use std::io;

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

fn lines(data: &[u8]) -> Vec<&[u8]> {
    data.split(|&b| b == b'\n').map(|l| l.strip_suffix(b"\r").unwrap_or(l)).collect()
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
pub fn load_library(loc: &TitleLocation, title: &Title) -> io::Result<Vec<LibraryEntry>> {
    let mut roots = Vec::new();
    // Line 1: the data file's name (Obj.aaa). Then records: "@", id, type, group, 3 unused,
    // label, 4 numbers. A line starting with "!" ends the list.
    let data = fs::read(&loc.index)?;
    let lines = lines(&data);
    let text = |i: usize| String::from_utf8_lossy(lines[i]).into_owned();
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
            label: cp1252_to_string(lines[i + 7]),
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
    Ok(roots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orc::title::Group;

    /// A hand-built CNT.IDX: a folder holding two books, one of them under a subfolder, and an
    /// entry whose group OBJ.aaa doesn't have.
    #[test]
    fn the_contents_index_is_read_into_a_tree() {
        let record = |id: &str, kind: &str, group: &str, label: &[u8]| {
            let mut r = format!("@\r\n{id}\r\n{kind}\r\n{group}\r\n\r\n\r\n\r\n").into_bytes();
            r.extend(label);
            r.extend(b"\r\n0\r\n0\r\n0\r\n0\r\n");
            r
        };
        let mut index = b"Obj.aaa\r\n!\r\n".to_vec();
        index.extend(record("0010", "+", "", b"Novels"));
        index.extend(record("0010.0001", "G", "anthem", b"Anthem"));
        index.extend(record("0010.0002", "+", "", b"Long"));
        index.extend(record("0010.0002.0001", "G", "ATLAS", b"Atlas Shrugged \x96 1957"));
        index.extend(record("0010.0003", "G", "LOST", b"Not on this CD"));
        index.extend(b"!\r\n");
        index.extend(record("0020", "+", "", b"After the end"));
        let dir = crate::settings::config_dir().expect("test folder");
        std::fs::create_dir_all(&dir).expect("test folder");
        let loc = TitleLocation { title: dir.join("OBJ.aaa"), index: dir.join("CNT.IDX") };
        std::fs::write(&loc.index, &index).expect("write CNT.IDX");

        let mut title = Title::empty();
        for name in ["ANTHEM", "ATLAS"] {
            title.groups.push(Group { name: name.into(), first: 0, last: 0 });
        }
        let library = load_library(&loc, &title).expect("CNT.IDX");
        assert_eq!(library.len(), 1, "one folder, and nothing after the end");
        let novels = &library[0];
        assert!(novels.is_folder());
        let shown: Vec<_> = novels.children.iter().map(|e| (e.id.as_str(), e.label.as_str())).collect();
        assert_eq!(shown, [("0010.0001", "Anthem"), ("0010.0002", "Long")]);
        let books: Vec<_> = books(&library).map(|e| (e.group.as_str(), e.label.as_str())).collect();
        assert_eq!(books, [("ANTHEM", "Anthem"), ("ATLAS", "Atlas Shrugged – 1957")], "OBJ.aaa's spelling");

        std::fs::remove_file(&loc.index).expect("remove CNT.IDX");
        assert!(load_library(&loc, &title).is_err(), "a missing CNT.IDX is an error");
    }
}
