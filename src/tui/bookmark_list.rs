//! Bookmarks: adding and removing them while reading, and the bookmarks list.

use crate::bookmarks::{self, Bookmark};
use crate::layout::Anchor;
use crate::library::LibraryEntry;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;
use std::collections::HashMap;
use super::{Browser, Overlay, View};
use super::browse::{line_of, reader_lines};
use super::input::{closes, directions};
use super::mouse::Target;
use super::theme::Theme;
use super::tree::{TREE_ITEM_INDENT, TREE_SINGLE_INDENT, Tree, TreeKey, TreeRow};
use super::widgets::{follow, row_rect};

/// Each book's place in the library, by upper-case group name.
pub(super) fn library_order(entries: &[LibraryEntry]) -> HashMap<String, usize> {
    fn walk(entries: &[LibraryEntry], order: &mut HashMap<String, usize>) {
        for e in entries {
            if e.kind != '+' {
                let n = order.len();
                order.entry(e.group.to_ascii_uppercase()).or_insert(n);
            }
            walk(&e.children, order);
        }
    }
    let mut order = HashMap::new();
    walk(entries, &mut order);
    order
}

/// The bookmarks (indexes into `bookmarks`) in the order the list shows them: by book in library
/// order, then chapter, then place in the chapter.
pub(super) fn bookmark_order(library: &[LibraryEntry], bookmarks: &[Bookmark]) -> Vec<usize> {
    let books = library_order(library);
    let mut order: Vec<usize> = (0..bookmarks.len()).collect();
    order.sort_by_cached_key(|&i| {
        let b = &bookmarks[i];
        (books.get(&b.book.to_ascii_uppercase()).copied().unwrap_or(usize::MAX), b.book.clone(), b.topic, b.anchor)
    });
    order
}

/// The (book, chapter) keys of the bookmarks in `order`.
pub(super) fn bookmark_keys<'b>(bookmarks: &'b [Bookmark], order: &[usize]) -> Vec<(&'b str, i32)> {
    order.iter().map(|&i| (bookmarks[i].book.as_str(), bookmarks[i].topic)).collect()
}

/// Marks bookmarked places in the reader.
pub(super) const BOOKMARK_MARK: &str = "★";

/// Line anchors of chapters laid out for the bookmarks list, valid for one (width,
/// hide_page_markers, double_spacing) setting.
#[derive(Default)]
pub(super) struct AnchorCache {
    key: (usize, bool, bool),
    chapters: HashMap<i32, Vec<Option<Anchor>>>,
}

impl Browser<'_> {
    /// Bookmarks of the open chapter whose line is on screen: (index in the list, screen row).
    pub(super) fn visible_bookmarks(&self) -> Vec<(usize, usize)> {
        if self.view != View::Reader || self.book.chapters.is_empty() || self.reader.lines.is_empty() {
            return Vec::new();
        }
        let topic = self.book.chapters[self.reader.chapter];
        let mut out: Vec<(usize, usize)> = self
            .bookmarks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.topic == topic && b.book.eq_ignore_ascii_case(&self.book.group))
            .map(|(i, b)| (i, self.line_of(b.anchor)))
            .filter(|&(_, l)| l >= self.reader.scroll && l < self.reader.scroll + self.body_height)
            .map(|(i, l)| (i, l - self.reader.scroll))
            .collect();
        out.sort_by_key(|&(_, row)| row);
        out
    }

    /// The text of the first line on screen that has some, minus page markers, for the list.
    fn excerpt(&self) -> String {
        const MAX: usize = 80;
        let text = self.reader.lines.iter().skip(self.reader.scroll).find_map(|l| {
            let t: String = l.runs.iter().filter(|r| !r.page_marker).map(|r| r.text.as_str()).collect();
            let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
            (!t.is_empty()).then_some(t)
        });
        let text = text.unwrap_or_default();
        if text.chars().count() > MAX {
            format!("{}…", text.chars().take(MAX).collect::<String>().trim_end())
        } else {
            text
        }
    }

    /// The `b` key while reading: removes the bookmark whose star is showing (the one nearest
    /// the top if there are several), or bookmarks the top of the screen.
    pub(super) fn toggle_bookmark(&mut self) {
        if self.book.chapters.is_empty() {
            return;
        }
        if let Some(&(index, _)) = self.visible_bookmarks().first() {
            self.bookmarks.remove(index);
            self.status = Some(match bookmarks::save(&self.bookmarks) {
                Ok(()) => ("Bookmark removed".into(), false),
                Err(e) => (format!("Couldn't save bookmarks: {e}"), true),
            });
            return;
        }
        let mark = Bookmark {
            book: self.book.group.clone(),
            topic: self.book.chapters[self.reader.chapter],
            anchor: self.current_anchor(),
            excerpt: self.excerpt(),
        };
        self.bookmarks.insert(0, mark);
        self.status = Some(match bookmarks::save(&self.bookmarks) {
            Ok(()) => ("Bookmark added; b in the library lists them".into(), false),
            Err(e) => (format!("Couldn't save bookmarks: {e}"), true),
        });
    }

    fn remove_bookmark(&mut self, index: usize) {
        if index >= self.bookmarks.len() {
            return;
        }
        self.bookmarks.remove(index);
        if let Err(e) = bookmarks::save(&self.bookmarks) {
            self.status = Some((format!("Couldn't save bookmarks: {e}"), true));
        }
    }

    /// Opens the bookmarks list with its books closed (unless there is only one).
    pub(super) fn open_bookmarks(&mut self) {
        let order = bookmark_order(&self.library.entries, &self.bookmarks);
        self.bookmark_tree = Tree::default();
        self.bookmark_tree.open_single(&bookmark_keys(&self.bookmarks, &order));
        self.overlay = Some(Overlay::Bookmarks);
    }

    fn open_bookmark(&mut self, index: usize) {
        let Some(b) = self.bookmarks.get(index).cloned() else { return };
        self.overlay = None;
        if !self.go_to(&b.book, b.topic, b.anchor) {
            self.status = Some(("That bookmark's book or chapter isn't in this title".into(), true));
        }
    }

    /// Keys in the bookmarks list, after moving and paging.
    pub(super) fn on_bookmarks_key(&mut self, k: &KeyEvent) {
        let (_, _, left, right) = directions(k);
        let order = bookmark_order(&self.library.entries, &self.bookmarks);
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

    /// The 1-based line a bookmark is on when its chapter is shown `width` columns wide, matching
    /// the reader's footer. Chapter layouts are cached until a layout setting changes.
    fn bookmark_line_number(&mut self, b: &Bookmark, width: usize) -> usize {
        let key = (width, self.prefs.hide_page_markers, self.prefs.double_spacing);
        if self.anchor_cache.key != key {
            self.anchor_cache = AnchorCache { key, chapters: HashMap::new() };
        }
        let (title, hide, double) = (self.title, self.prefs.hide_page_markers, self.prefs.double_spacing);
        let anchors = self
            .anchor_cache
            .chapters
            .entry(b.topic)
            .or_insert_with(|| reader_lines(title, &title.text(b.topic), width, hide, double).into_iter().map(|l| l.anchor).collect());
        line_of(anchors.iter().copied(), b.anchor) + 1
    }

    pub(super) fn render_bookmarks(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let width = usize::from(area.width).saturating_sub(4).clamp(40, 80);
        let n = self.bookmarks.len();
        let title = if n == 0 { "Bookmarks".to_string() } else { format!("Bookmarks ({n})") };
        // Owned, as line numbers below need &mut self.
        let order = bookmark_order(&self.library.entries, &self.bookmarks);
        let owned: Vec<(String, i32)> = order.iter().map(|&i| (self.bookmarks[i].book.clone(), self.bookmarks[i].topic)).collect();
        let keys: Vec<(&str, i32)> = owned.iter().map(|(b, t)| (b.as_str(), *t)).collect();
        let rows = self.bookmark_tree.rows(&keys);
        let height = if n == 0 { 3 } else { rows.len() };
        let hint = if n == 0 { "Esc close" } else { "→ open · ← close · Enter go · Del/r remove · Esc close" };
        let inner = self.popup(f, area, &title, hint, width, height + 2);
        if n == 0 {
            let msg = "  No bookmarks yet. Press b while reading to add one.";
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
            let line = match self.title.topic(b.topic) {
                Some(_) => format!("line {}", self.bookmark_line_number(&b, reader_width)),
                None => String::new(),
            };
            // A chapter's only bookmark: the chapter's name and the line, as the excerpt mostly
            // repeats the chapter's title.
            if let TreeRow::Single(_) = row {
                let name: String = self.chapter_name(b.topic).chars().take(text_width.saturating_sub(line.len() + 2)).collect();
                let pad = text_width.saturating_sub(name.chars().count() + line.chars().count());
                let text = format!("{}{name}{}{line}  ", " ".repeat(TREE_SINGLE_INDENT), " ".repeat(pad + 2));
                f.render_widget(Paragraph::new(text).style(base), row_rect(inner, k - top));
                continue;
            }
            // Cut long excerpts at a word-ish boundary with an ellipsis.
            let room = text_width.saturating_sub(line.chars().count() + 4);
            let excerpt = if b.excerpt.chars().count() > room {
                let cut: String = b.excerpt.chars().take(room.saturating_sub(1)).collect();
                format!("{}…", cut.trim_end().trim_end_matches('…'))
            } else {
                b.excerpt.clone()
            };
            let excerpt = if excerpt.is_empty() { String::new() } else { format!("“{excerpt}”") };
            let pad = text_width.saturating_sub(excerpt.chars().count() + line.chars().count());
            let text = format!("{}{excerpt}{}{line}  ", " ".repeat(TREE_ITEM_INDENT), " ".repeat(pad));
            let muted = if k == sel { base } else { base.patch(theme.footer) };
            f.render_widget(Paragraph::new(text).style(muted), row_rect(inner, k - top));
        }
    }
}
