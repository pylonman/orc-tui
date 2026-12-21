//! The book → chapter → entry lists shared by bookmarks and find results.

use std::collections::HashSet;
use unicode_width::UnicodeWidthStr;
use super::Browser;
use super::browse::chapter_label;
use super::widgets::cut_end;

/// A row of a list grouped by book, then chapter: the bookmarks and the find results. Entries
/// are numbered in the order the list shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TreeRow {
    /// A book: its first entry and how many it holds.
    Book { first: usize, count: usize },
    /// A chapter of the book above: its first entry and how many it holds.
    Chapter { first: usize, count: usize },
    /// An entry.
    Item(usize),
    /// The only entry of a chapter, shown in its place like a book among library folders.
    Single(usize),
}

impl TreeRow {
    fn depth(self) -> usize {
        match self {
            TreeRow::Book { .. } => 0,
            TreeRow::Chapter { .. } | TreeRow::Single(_) => 1,
            TreeRow::Item(_) => 2,
        }
    }

    /// The entry this row shows, if it's not a book or chapter.
    pub(super) fn entry(self) -> Option<usize> {
        match self {
            TreeRow::Item(i) | TreeRow::Single(i) => Some(i),
            TreeRow::Book { .. } | TreeRow::Chapter { .. } => None,
        }
    }
}

/// Where an entry's text starts in a grouped list: a little in from its chapter's name.
pub(super) const TREE_ITEM_INDENT: usize = 7;

/// Where a chapter's only entry starts, level with the other chapters' names.
pub(super) const TREE_SINGLE_INDENT: usize = 5;

/// What a key did in a grouped list.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum TreeKey {
    /// Moved or opened or closed something, or nothing.
    Stay,
    /// Go to this entry.
    Go(usize),
    /// ← on a closed book: leave the list.
    Leave,
}

/// Which books and chapters of a grouped list are open, and its highlighted and first visible
/// rows. Everything starts closed. A list's entries are given as (book, chapter) keys in the
/// order shown, with each book's and each chapter's entries together.
#[derive(Default)]
pub(super) struct Tree {
    /// Open books by group name, and open chapters by topic number.
    books: HashSet<String>,
    chapters: HashSet<i32>,
    pub(super) sel: usize,
    pub(super) top: usize,
}

impl Tree {
    /// The rows shown: every book, the chapters of open books and the entries of open chapters.
    /// A chapter holding one entry shows it instead, with nothing to open.
    pub(super) fn rows(&self, keys: &[(&str, i32)]) -> Vec<TreeRow> {
        let mut rows = Vec::new();
        let mut i = 0;
        while i < keys.len() {
            let book = keys[i].0;
            let end = i + keys[i..].iter().take_while(|k| k.0 == book).count();
            rows.push(TreeRow::Book { first: i, count: end - i });
            let mut j = i;
            while self.books.contains(book) && j < end {
                let topic = keys[j].1;
                let chapter_end = j + keys[j..end].iter().take_while(|k| k.1 == topic).count();
                if chapter_end - j == 1 {
                    rows.push(TreeRow::Single(j));
                    j = chapter_end;
                    continue;
                }
                rows.push(TreeRow::Chapter { first: j, count: chapter_end - j });
                if self.chapters.contains(&topic) {
                    rows.extend((j..chapter_end).map(TreeRow::Item));
                }
                j = chapter_end;
            }
            i = end;
        }
        rows
    }

    /// True for an open book or chapter.
    fn is_open(&self, keys: &[(&str, i32)], row: TreeRow) -> bool {
        match row {
            TreeRow::Book { first, .. } => self.books.contains(keys[first].0),
            TreeRow::Chapter { first, .. } => self.chapters.contains(&keys[first].1),
            TreeRow::Item(_) | TreeRow::Single(_) => false,
        }
    }

    fn set_open(&mut self, keys: &[(&str, i32)], row: TreeRow, open: bool) {
        match row {
            TreeRow::Book { first, .. } if open => _ = self.books.insert(keys[first].0.to_string()),
            TreeRow::Book { first, .. } => _ = self.books.remove(keys[first].0),
            TreeRow::Chapter { first, .. } if open => _ = self.chapters.insert(keys[first].1),
            TreeRow::Chapter { first, .. } => _ = self.chapters.remove(&keys[first].1),
            TreeRow::Item(_) | TreeRow::Single(_) => {}
        }
    }

    /// Opens the only book, and then its chapter if it has only one, so a list from a single
    /// book or chapter doesn't start folded away.
    pub(super) fn open_single(&mut self, keys: &[(&str, i32)]) {
        let Some(&(book, topic)) = keys.first() else { return };
        if keys.iter().all(|k| k.0 == book) {
            self.books.insert(book.to_string());
            if keys.iter().all(|k| k.1 == topic) {
                self.chapters.insert(topic);
            }
        }
    }

    /// Opens the book and chapter of entry `i` and highlights it.
    pub(super) fn reveal(&mut self, keys: &[(&str, i32)], i: usize) {
        let Some(&(book, topic)) = keys.get(i) else { return };
        self.books.insert(book.to_string());
        self.chapters.insert(topic);
        if let Some(row) = self.rows(keys).iter().position(|r| r.entry() == Some(i)) {
            self.sel = row;
        }
    }

    /// The entry highlighted, if the highlight is on one.
    pub(super) fn selected_item(&self, keys: &[(&str, i32)]) -> Option<usize> {
        // The highlight can be past the end until the next draw, after a removal.
        let rows = self.rows(keys);
        rows.get(self.sel.min(rows.len().saturating_sub(1))).and_then(|r| r.entry())
    }

    /// Keys that work like the library's: → opens a book or chapter, ← closes it, or on an entry
    /// or a closed chapter goes up to what holds it, and on a closed book leaves the list. Enter
    /// opens or closes; on an entry (or a chapter's only entry), → and Enter go to it.
    pub(super) fn on_key(&mut self, keys: &[(&str, i32)], left: bool, right: bool, enter: bool) -> TreeKey {
        let rows = self.rows(keys);
        self.sel = self.sel.min(rows.len().saturating_sub(1));
        let Some(&row) = rows.get(self.sel) else { return if left { TreeKey::Leave } else { TreeKey::Stay } };
        let open = self.is_open(keys, row);
        match row {
            TreeRow::Item(i) | TreeRow::Single(i) if right || enter => return TreeKey::Go(i),
            TreeRow::Book { .. } | TreeRow::Chapter { .. } if (left || enter) && open => self.set_open(keys, row, false),
            TreeRow::Book { .. } | TreeRow::Chapter { .. } if (right || enter) && !open => self.set_open(keys, row, true),
            _ if left => match rows[..self.sel].iter().rposition(|r| r.depth() < row.depth()) {
                Some(parent) => self.sel = parent,
                None => return TreeKey::Leave,
            },
            _ => {}
        }
        TreeKey::Stay
    }
}

impl Browser<'_> {
    pub(super) fn chapter_name(&self, topic: i32) -> String {
        self.title.topic(topic).map(chapter_label).unwrap_or_else(|| format!("Topic {topic}"))
    }

    /// The text of a book or chapter row in a grouped list, `width` columns wide: ▸ (closed) or
    /// ▾ (open), its name, and at the right how many entries it holds.
    pub(super) fn tree_group_text(&self, keys: &[(&str, i32)], tree: &Tree, row: TreeRow, width: usize) -> String {
        let (name, count) = match row {
            TreeRow::Book { first, count } => (self.label_for(keys[first].0), count),
            TreeRow::Chapter { first, count } => (self.chapter_name(keys[first].1), count),
            TreeRow::Item(_) | TreeRow::Single(_) => return String::new(),
        };
        let mark = if tree.is_open(keys, row) { "▾" } else { "▸" };
        let lead = format!("{}{mark} ", " ".repeat(1 + 2 * row.depth()));
        let count = format!("{count}  ");
        let room = width.saturating_sub(lead.width() + count.width() + 1);
        let name = cut_end(&name, room);
        let pad = width.saturating_sub(lead.width() + name.width() + count.width());
        format!("{lead}{name}{}{count}", " ".repeat(pad))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::{Bookmark, Place};
    use crate::layout::Anchor;
    use crate::orc::LibraryEntry;
    use crate::tui::bookmark_list::bookmark_order;

    const KEYS: [(&str, i32); 5] = [("A", 1), ("A", 1), ("A", 2), ("B", 7), ("B", 7)];

    #[test]
    fn opens_and_closes_like_the_library() {
        use TreeRow::*;
        let mut t = Tree::default();
        let (left, right, enter) = ((true, false, false), (false, true, false), (false, false, true));
        let key = |t: &mut Tree, (l, r, e)| t.on_key(&KEYS, l, r, e);
        assert_eq!(t.rows(&KEYS), [Book { first: 0, count: 3 }, Book { first: 3, count: 2 }], "books start closed");

        assert_eq!(key(&mut t, right), TreeKey::Stay);
        assert_eq!(t.rows(&KEYS)[1..3], [Chapter { first: 0, count: 2 }, Single(2)], "a lone entry stands for its chapter");
        assert_eq!(key(&mut t, right), TreeKey::Stay, "→ on an open book does nothing");
        assert_eq!(t.rows(&KEYS).len(), 4);
        t.sel = 1;
        key(&mut t, right);
        assert_eq!(t.rows(&KEYS)[2..4], [Item(0), Item(1)]);
        t.sel = 3;
        assert_eq!(key(&mut t, right), TreeKey::Go(1), "→ on an entry goes to it");
        assert_eq!(key(&mut t, enter), TreeKey::Go(1));

        // A chapter's only entry opens nothing: → goes to it and ← goes up to the book.
        t.sel = 4;
        assert_eq!(key(&mut t, right), TreeKey::Go(2));
        assert_eq!(key(&mut t, enter), TreeKey::Go(2));
        assert_eq!(t.selected_item(&KEYS), Some(2));
        key(&mut t, left);
        assert_eq!(t.sel, 0);
        t.sel = 3;

        // ← climbs: entry → its chapter → closes it → its book → closes it → leaves.
        key(&mut t, left);
        assert_eq!(t.sel, 1);
        key(&mut t, left);
        assert!(t.chapters.is_empty());
        assert_eq!(t.sel, 1);
        key(&mut t, left);
        assert_eq!(t.sel, 0);
        key(&mut t, left);
        assert!(t.books.is_empty());
        assert_eq!(key(&mut t, left), TreeKey::Leave);

        // Enter opens and closes.
        t.sel = 1;
        key(&mut t, enter);
        assert!(t.books.contains("B"));
        key(&mut t, enter);
        assert!(t.books.is_empty());
    }

    #[test]
    fn reveals_an_entry_and_opens_a_lone_book() {
        let mut t = Tree::default();
        t.reveal(&KEYS, 4);
        assert_eq!(t.rows(&KEYS)[t.sel], TreeRow::Item(4));
        assert_eq!(t.selected_item(&KEYS), Some(4));
        t.reveal(&KEYS, 2);
        assert_eq!(t.rows(&KEYS)[t.sel], TreeRow::Single(2));

        let mut t = Tree::default();
        t.open_single(&KEYS);
        assert!(t.books.is_empty(), "two books stay closed");
        t.open_single(&KEYS[..3]);
        assert!(t.books.contains("A") && t.chapters.is_empty(), "one book opens, but not one of two chapters");
        t.open_single(&KEYS[3..]);
        assert!(t.chapters.contains(&7), "a lone chapter opens too");
    }

    #[test]
    fn bookmarks_are_listed_in_library_order() {
        let book =
            |id: &str, group: &str| LibraryEntry { id: id.into(), kind: 'G', group: group.into(), label: group.into(), children: vec![] };
        let library = vec![
            LibraryEntry {
                id: "1".into(),
                kind: '+',
                group: String::new(),
                label: "F".into(),
                children: vec![book("1.1", "WE"), book("1.2", "AS")],
            },
            book("2", "TF"),
        ];
        let mark = |book: &str, topic, (p, w)| Bookmark {
            place: Place { book: book.into(), topic, anchor: Anchor::new(p, w) },
            excerpt: String::new(),
        };
        // Newest first, as stored.
        let marks = [mark("TF", 9, (0, 0)), mark("AS", 5, (3, 0)), mark("WE", 2, (0, 0)), mark("AS", 5, (1, 4)), mark("AS", 4, (9, 9))];
        assert_eq!(bookmark_order(&library, &marks), [2, 4, 3, 1, 0]);
    }
}
