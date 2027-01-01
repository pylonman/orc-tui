//! Bookmarks: adding and removing them while reading, and the bookmarks list.

use crate::bookmarks::{self, Bookmark, Place};
use crate::layout::{Anchor, LaidOutChapter, LayoutKey};
use crate::orc::{books, LibraryEntry};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;
use std::collections::HashMap;
use std::io;
use unicode_width::UnicodeWidthStr;
use super::{Browser, Overlay, Status, View};
use super::browse::line_of;
use super::input::{closes, directions, Directions};
use super::mouse::Target;
use super::theme::Theme;
use super::tree::{TREE_ITEM_INDENT, TREE_SINGLE_INDENT, Tree, TreeKey, TreeRow};
use super::widgets::{cut_end, follow, row_rect};

/// Each book's place in the library, by group name.
pub(super) fn library_order(entries: &[LibraryEntry]) -> HashMap<String, usize> {
    let mut order = HashMap::new();
    for e in books(entries) {
        let n = order.len();
        order.entry(e.group.clone()).or_insert(n);
    }
    order
}

/// The bookmarks (indexes into `bookmarks`) in the order the list shows them: by book in library
/// order, then chapter, then place in the chapter.
pub(super) fn bookmark_order(library: &[LibraryEntry], bookmarks: &[Bookmark]) -> Vec<usize> {
    place_order(library, &bookmarks.iter().map(|b| &b.place).collect::<Vec<_>>())
}

/// Indexes into `places` in reading order: by book in library order (books it doesn't list last),
/// then chapter, then place in the chapter. For the bookmarks and notes lists.
pub(super) fn place_order(library: &[LibraryEntry], places: &[&Place]) -> Vec<usize> {
    let books = library_order(library);
    let mut order: Vec<usize> = (0..places.len()).collect();
    order.sort_by_cached_key(|&i| {
        let p = places[i];
        (books.get(&p.book).copied().unwrap_or(usize::MAX), p.book.as_str(), p.topic, p.anchor)
    });
    order
}

/// The (book, chapter) keys of the bookmarks in `order`.
pub(super) fn bookmark_keys<'b>(bookmarks: &'b [Bookmark], order: &[usize]) -> Vec<(&'b str, i32)> {
    order.iter().map(|&i| (bookmarks[i].place.book.as_str(), bookmarks[i].place.topic)).collect()
}

/// Marks bookmarked places in the reader.
pub(super) const BOOKMARK_MARK: &str = "★";

/// Line anchors of chapters laid out for the bookmarks list, valid for one (width,
/// hide_page_markers, double_spacing) setting.
#[derive(Default)]
pub(super) struct AnchorCache {
    key: LayoutKey,
    chapters: HashMap<i32, Vec<Option<Anchor>>>,
}

impl Browser<'_> {
    /// Bookmarks of the open chapter whose line is on screen: (index in the list, screen row).
    pub(super) fn visible_bookmarks(&self) -> Vec<(usize, usize)> {
        if self.view != View::Reader || self.book.chapters.is_empty() || self.reader.text.lines().is_empty() {
            return Vec::new();
        }
        let topic = self.book.chapters[self.reader.chapter];
        let mut out: Vec<(usize, usize)> = self
            .bookmarks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.place.topic == topic && b.place.book == self.book.group)
            .map(|(i, b)| (i, self.line_of(b.place.anchor)))
            .filter(|&(_, l)| l >= self.reader.scroll && l < self.reader.scroll + self.body_height)
            .map(|(i, l)| (i, l - self.reader.scroll))
            .collect();
        out.sort_by_key(|&(_, row)| row);
        out
    }

    /// The text of the first line on screen that has some, minus page markers and cut to 80
    /// characters, for the list.
    fn excerpt(&self) -> String {
        self.excerpt_at(self.reader.scroll)
    }

    /// The same from line `line` of the chapter on: for bookmarks and margin notes.
    pub(super) fn excerpt_at(&self, line: usize) -> String {
        const MAX: usize = 80;
        let text = (line..self.reader.text.lines().len()).find_map(|n| {
            let t: String = self.reader.text.runs(n).filter(|(_, style)| !style.page_marker).map(|(t, _)| t).collect();
            let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
            (!t.is_empty()).then_some(t)
        });
        cut_end(&text.unwrap_or_default(), MAX)
    }

    /// The `B` key while reading: bookmarks the top of the screen, unless a bookmark's star is
    /// already showing. It never removes one (that's done in the list), since Caps Lock+b sends B.
    pub(super) fn add_bookmark(&mut self) {
        if self.book.chapters.is_empty() {
            return;
        }
        if let Err(e) = self.refresh_bookmarks() {
            self.bookmarks_not_saved(&e);
            return;
        }
        if !self.visible_bookmarks().is_empty() {
            self.status = Some(Status::info("Already bookmarked · b to manage"));
            return;
        }
        let place = Place { book: self.book.group.clone(), topic: self.book.chapters[self.reader.chapter], anchor: self.current_anchor() };
        let mark = Bookmark { place, excerpt: self.excerpt() };
        self.bookmarks.insert(0, mark);
        match bookmarks::save(&self.bookmarks) {
            Ok(()) => self.status = Some(Status::info("Bookmark added; b lists this book's bookmarks")),
            Err(e) => {
                self.bookmarks.remove(0);
                self.bookmarks_not_saved(&e);
            }
        }
    }

    fn bookmarks_not_saved(&mut self, e: &io::Error) {
        self.status = Some(Status::error(format!("Couldn't save bookmarks: {e}")));
    }

    /// Reads the bookmarks again if another window has changed the file, before a change to them is
    /// saved. Indexes into `bookmarks` may then be out of date.
    fn refresh_bookmarks(&mut self) -> io::Result<()> {
        if let Some(bookmarks) = bookmarks::reload()? {
            self.bookmarks = bookmarks;
        }
        Ok(())
    }

    /// Removes a bookmark and saves the file. If the file can't be written the bookmark is kept.
    fn remove_bookmark(&mut self, index: usize) {
        let Some(mark) = self.bookmarks.get(index).cloned() else { return };
        if let Err(e) = self.refresh_bookmarks() {
            self.bookmarks_not_saved(&e);
            return;
        }
        // If it's not there, it was removed in another window.
        let Some(index) = self.bookmarks.iter().position(|b| *b == mark) else { return };
        self.bookmarks.remove(index);
        if let Err(e) = bookmarks::save(&self.bookmarks) {
            self.bookmarks.insert(index, mark);
            self.bookmarks_not_saved(&e);
        }
    }

    /// The bookmarks the list shows (indexes into `bookmarks`), in its order: every book's, or
    /// only the book whose chapter list it was opened from.
    pub(super) fn listed_bookmarks(&self) -> Vec<usize> {
        let mut order = bookmark_order(&self.library.entries, &self.bookmarks);
        if let Some(book) = &self.bookmark_book {
            order.retain(|&i| self.bookmarks[i].place.book == *book);
        }
        order
    }

    /// Opens the bookmarks list: from a book's chapter list or reader, that book's bookmarks; from
    /// the library, every book's, with the books closed (unless there is only one). From the
    /// reader, the bookmark on screen (if any) is highlighted.
    pub(super) fn open_bookmarks(&mut self) {
        self.bookmark_book = (self.view != View::Library).then(|| self.book.group.clone());
        let order = self.listed_bookmarks();
        self.bookmark_tree = Tree::default();
        let keys = bookmark_keys(&self.bookmarks, &order);
        self.bookmark_tree.open_single(&keys);
        // Opened while reading, the bookmark on screen starts highlighted, so removing it is b, Del.
        if let Some(&(index, _)) = self.visible_bookmarks().first() {
            if let Some(i) = order.iter().position(|&o| o == index) {
                self.bookmark_tree.reveal(&keys, i);
            }
        }
        self.overlay = Some(Overlay::Bookmarks);
    }

    fn open_bookmark(&mut self, index: usize) {
        let Some(p) = self.bookmarks.get(index).map(|b| b.place.clone()) else { return };
        self.overlay = None;
        let from = self.jump_origin();
        if self.go_to(&p.book, p.topic, p.anchor) {
            self.record_jump(from);
        } else if self.read_error.is_none() {
            self.status = Some(Status::error("That bookmark's book or chapter isn't in this title"));
        }
    }

    /// Keys in the bookmarks list, after moving and paging.
    pub(super) fn on_bookmarks_key(&mut self, k: &KeyEvent) {
        let Directions { left, right, .. } = directions(k);
        let order = self.listed_bookmarks();
        let keys = bookmark_keys(&self.bookmarks, &order);
        let enter = k.code == KeyCode::Enter;
        match k.code {
            // Not x, which pages down.
            KeyCode::Delete | KeyCode::Char('r' | 'R') => {
                if let Some(i) = self.bookmark_tree.selected_item(&keys) {
                    self.remove_bookmark(order[i]);
                }
            }
            KeyCode::Char('b' | 'B') => self.overlay = None,
            _ if left || right || enter => match self.bookmark_tree.on_key(&keys, left, right, enter) {
                TreeKey::Go(i) => self.open_bookmark(order[i]),
                TreeKey::Leave => self.overlay = None,
                TreeKey::Stay => {}
            },
            _ if closes(k) => self.overlay = None,
            _ => {}
        }
    }

    /// The 1-based line a bookmark or note is on when its chapter is shown `width` columns wide, matching
    /// the reader's footer, or None if the chapter couldn't be read (see `read_failed`; this runs
    /// while the list is drawn). Chapter layouts are cached until a layout setting changes.
    pub(super) fn place_line_number(&mut self, p: &Place, width: usize) -> Option<usize> {
        // Once a read has failed this frame, the rest would too.
        if self.read_error.is_some() {
            return None;
        }
        let key = self.prefs.layout_key(width);
        if self.anchor_cache.key != key {
            self.anchor_cache = AnchorCache { key, chapters: HashMap::new() };
        }
        if !self.anchor_cache.chapters.contains_key(&p.topic) {
            let text = match self.title.text(p.topic) {
                Ok(text) => text,
                Err(e) => {
                    self.read_failed(e);
                    return None;
                }
            };
            let mut text = LaidOutChapter::new(text);
            text.lay_out(self.title, key);
            let anchors = text.lines().iter().map(|l| l.anchor).collect();
            self.anchor_cache.chapters.insert(p.topic, anchors);
        }
        Some(line_of(&self.anchor_cache.chapters[&p.topic], |&a| a, p.anchor) + 1)
    }

    pub(super) fn render_bookmarks(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let width = usize::from(area.width).saturating_sub(4).clamp(40, 80);
        // Owned, as line numbers below need &mut self.
        let order = self.listed_bookmarks();
        let n = order.len();
        let name = match &self.bookmark_book {
            Some(_) => format!("Bookmarks in {}", self.book.label),
            None => "Bookmarks".to_string(),
        };
        let title = if n == 0 { name } else { format!("{name} ({n})") };
        let owned: Vec<(String, i32)> =
            order.iter().map(|&i| (self.bookmarks[i].place.book.clone(), self.bookmarks[i].place.topic)).collect();
        let keys: Vec<(&str, i32)> = owned.iter().map(|(b, t)| (b.as_str(), *t)).collect();
        let rows = self.bookmark_tree.rows(&keys);
        let height = if n == 0 { 3 } else { rows.len() };
        let hint = if n == 0 { "Esc close" } else { "→ open · ← close · Enter go · Del/r remove · Esc close" };
        let inner = self.popup(f, area, &title, hint, width, height + 2);
        if n == 0 {
            let msg = match self.bookmark_book {
                Some(_) => "  No bookmarks in this book yet. Press B while reading to add one.",
                None => "  No bookmarks yet. Press B while reading to add one.",
            };
            f.render_widget(Paragraph::new(msg).style(theme.popup.patch(theme.footer)), row_rect(inner, 1));
            return;
        }
        let visible = usize::from(inner.height).max(1);
        let text_width = usize::from(inner.width).saturating_sub(TREE_ITEM_INDENT + 2);
        // Line numbers as the reader would show them at this terminal width.
        let reader_width = self.reader_width(area.width);
        let sel = self.bookmark_tree.sel.min(rows.len().saturating_sub(1));
        let mut top = self.bookmark_tree.top;
        follow(sel, visible, &mut top);
        self.bookmark_tree.sel = sel;
        self.bookmark_tree.top = top;
        for (k, &row) in rows.iter().enumerate().skip(top).take(visible) {
            self.clicks.add(row_rect(inner, k - top), Target::Row(k));
            let base = if k == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            let Some(i) = row.entry() else {
                let text = self.tree_group_text(&keys, &self.bookmark_tree, row, usize::from(inner.width));
                f.render_widget(Paragraph::new(text).style(base), row_rect(inner, k - top));
                continue;
            };
            let b = self.bookmarks[order[i]].clone();
            let line = match self.title.topic(b.place.topic) {
                Some(_) => self.place_line_number(&b.place, reader_width).map(|n| format!("line {n}")).unwrap_or_default(),
                None => String::new(),
            };
            // A chapter's only bookmark: the chapter's name and the line, as the excerpt mostly
            // repeats the chapter's title.
            if let TreeRow::Single(_) = row {
                let name = cut_end(&self.chapter_name(b.place.topic), text_width.saturating_sub(line.width() + 2));
                let pad = text_width.saturating_sub(name.width() + line.width());
                let text = format!("{}{name}{}{line}  ", " ".repeat(TREE_SINGLE_INDENT), " ".repeat(pad + 2));
                f.render_widget(Paragraph::new(text).style(base), row_rect(inner, k - top));
                continue;
            }
            let room = text_width.saturating_sub(line.width() + 4);
            let excerpt = cut_end(&b.excerpt, room);
            let excerpt = if excerpt.is_empty() { String::new() } else { format!("“{excerpt}”") };
            let pad = text_width.saturating_sub(excerpt.width() + line.width());
            let text = format!("{}{excerpt}{}{line}  ", " ".repeat(TREE_ITEM_INDENT), " ".repeat(pad));
            let muted = if k == sel { base } else { base.patch(theme.footer) };
            f.render_widget(Paragraph::new(text).style(muted), row_rect(inner, k - top));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orc::Title;
    use crate::tui::test_support::browser;
    use ratatui::crossterm::event::KeyModifiers;

    /// Removing a bookmark keeps one another window added, and a failed save changes nothing.
    #[test]
    fn bookmarks_from_another_window_are_kept() {
        let title = Title::empty();
        let mark = |topic| Bookmark { place: Place { book: "A".into(), topic, anchor: Anchor::default() }, excerpt: String::new() };
        let mut b = browser(&title, Vec::new());
        b.bookmarks = vec![mark(1), mark(2)];
        bookmarks::save(&b.bookmarks).expect("saves");
        // Another process adds one: written behind this window's back.
        let path = bookmarks::path().expect("config folder");
        let text = std::fs::read_to_string(&path).expect("read");
        std::fs::write(&path, format!("[[bookmark]]\nbook = \"A\"\ntopic = 3\n{text}")).expect("write");
        let press = |b: &mut Browser, code| b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        b.open_bookmarks();
        for code in [KeyCode::Right, KeyCode::Down, KeyCode::Delete] {
            press(&mut b, code);
        }
        assert_eq!(b.bookmarks, [mark(3), mark(2)]);
        assert_eq!(bookmarks::load().expect("loads"), b.bookmarks);
        // A folder where the file should be can't be read or replaced.
        std::fs::remove_file(&path).expect("remove");
        std::fs::create_dir(&path).expect("folder");
        press(&mut b, KeyCode::Delete);
        assert_eq!(b.bookmarks, [mark(3), mark(2)], "kept");
        assert!(b.status.as_ref().is_some_and(|s| s.error && s.text.starts_with("Couldn't save bookmarks")));
    }
}
