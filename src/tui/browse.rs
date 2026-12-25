//! The library, chapter list and reader: drawing them and moving between books and chapters.

use crate::bookmarks::Place;
use crate::layout::{layout, words_by_line, Anchor, LineParts, Run, RunColor, RunStyle, TextLine, WordPos};
use crate::orc::{books, Chapter, LibraryEntry, Title, Topic};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Paragraph;
use std::collections::{HashSet, VecDeque};
use super::{Browser, Status, View};
use super::bookmark_list::BOOKMARK_MARK;
use super::links::{find_links, LinkSpot};
use super::theme::Theme;
use super::widgets::{cut_end, follow, row_rect};

/// The library screen: the folders and books listed in CNT.IDX, with folders that open and close.
#[derive(Default)]
pub(super) struct Library {
    pub(super) entries: Vec<LibraryEntry>,
    /// The rows on screen: `entries`, less the contents of closed folders.
    pub(super) rows: Vec<Row>,
    /// Ids of the closed folders.
    pub(super) collapsed: HashSet<String>,
    /// The highlighted row.
    pub(super) sel: usize,
    /// The row at the top of the screen.
    pub(super) top: usize,
}

/// The open book and its chapter list.
#[derive(Default)]
pub(super) struct Book {
    /// Its name in the library.
    pub(super) label: String,
    /// Group name in the title.
    pub(super) group: String,
    /// Topic numbers of its chapters.
    pub(super) chapters: Vec<i32>,
    /// The highlighted chapter.
    pub(super) sel: usize,
    /// The chapter at the top of the screen.
    pub(super) top: usize,
}

/// The open chapter: its text, laid out for the screen, and where it is scrolled to.
#[derive(Default)]
pub(super) struct Reader {
    /// Index into `Book::chapters`.
    pub(super) chapter: usize,
    pub(super) text: Chapter,
    pub(super) lines: Vec<TextLine>,
    /// What's on `lines`: pieces of `text`.
    pub(super) parts: LineParts,
    /// The settings `lines` were laid out for. When they change (or this is None, for a chapter
    /// just opened) the chapter is laid out again when next drawn.
    pub(super) layout: Option<LayoutKey>,
    /// The line at the top of the screen. Moved with `scroll_to`, which keeps `placed` right.
    pub(super) scroll: usize,
    /// Text position to scroll to once the chapter is laid out.
    pub(super) pending_anchor: Option<Anchor>,
    /// Lines to scroll back from the pending position, so a match isn't on the very top line.
    pub(super) pending_context: usize,
    /// The exact text position the view was last placed on, with the scroll it gave. While the
    /// scroll is unchanged this is the reading position, so resizing back and forth (which moves
    /// that word to mid-line in a narrow window) doesn't creep upwards.
    pub(super) placed: Option<(usize, Anchor)>,
    /// The links in `lines`, in reading order.
    pub(super) links: Vec<LinkSpot>,
    /// The link r/R last selected, as an index into `links`.
    pub(super) link: Option<usize>,
    /// The word a followed link led to, highlighted until the next key.
    pub(super) landed: Option<Anchor>,
}

impl Reader {
    /// Scrolls so `line` is at the top. Moving forgets the word the view was placed on, so
    /// coming back to this line later doesn't bring it back.
    pub(super) fn scroll_to(&mut self, line: usize) {
        if line != self.scroll {
            self.scroll = line;
            self.placed = None;
        }
    }
}

/// Maximum entries kept in each direction of the jump history.
const MAX_HISTORY: usize = 100;

/// In-session jump history, for Tab (back) and Shift+Tab (forward) while reading, like a web
/// browser's: every way of arriving at text (a chapter opened or turned, a link, a bookmark, a
/// search match, resume) records the place left, but scrolling doesn't. A new jump after stepping
/// back forgets the places ahead.
#[derive(Default)]
pub(super) struct JumpHistory {
    back: VecDeque<Place>,
    forward: VecDeque<Place>,
}

/// Adds `place` to the top of `stack` unless it's already there, dropping the oldest entry past
/// `MAX_HISTORY`.
fn push_capped(stack: &mut VecDeque<Place>, place: Place) {
    if stack.back() != Some(&place) {
        if stack.len() == MAX_HISTORY {
            stack.pop_front();
        }
        stack.push_back(place);
    }
}

impl JumpHistory {
    pub(super) fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// Records a place jumped away from; a new jump forgets the places ahead.
    pub(super) fn push(&mut self, place: Place) {
        push_capped(&mut self.back, place);
        self.forward.clear();
    }

    /// Takes the next place back (or forward), skipping any that are `current`.
    fn take(&mut self, back: bool, current: Option<&Place>) -> Option<Place> {
        let stack = if back { &mut self.back } else { &mut self.forward };
        std::iter::from_fn(|| stack.pop_back()).find(|p| Some(p) != current)
    }

    /// Records `place`, just stepped away from, so the opposite step returns to it.
    fn left(&mut self, back: bool, place: Place) {
        push_capped(if back { &mut self.forward } else { &mut self.back }, place);
    }
}

/// What a chapter's layout depends on. See `Prefs::layout_key`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct LayoutKey {
    /// The reading column's width.
    pub(super) width: usize,
    pub(super) hide_page_markers: bool,
    pub(super) double_spacing: bool,
}

/// Lays out a chapter for the reader: wrapped to the key's width, with a blank row after every
/// line of text when double spacing is on (so paragraphs, already a blank line apart, get two).
pub(super) fn reader_lines(title: &Title, text: &Chapter, key: LayoutKey) -> (Vec<TextLine>, LineParts) {
    let (lines, parts) = layout(title, text, key.width, key.hide_page_markers);
    if !key.double_spacing {
        return (lines, parts);
    }
    let mut out = Vec::with_capacity(lines.len() * 2);
    for line in lines {
        let blank = line.is_blank();
        out.push(line);
        if !blank {
            out.push(TextLine::default());
        }
    }
    while out.last().is_some_and(TextLine::is_blank) {
        out.pop();
    }
    (out, parts)
}

/// "Anthem:Chap.  1" -> "Chap. 1": drop the book prefix and collapse runs of spaces.
pub(super) fn chapter_label(t: &Topic) -> String {
    let s = match t.title.find(':') {
        Some(colon) if colon + 1 < t.title.len() => &t.title[colon + 1..],
        _ => t.title.as_str(),
    };
    let label = s.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if label.is_empty() {
        format!("Topic {}", t.number)
    } else {
        label
    }
}

fn run_style(r: &RunStyle, theme: &Theme) -> Style {
    let mut s = Style::default();
    if r.bold {
        s = s.add_modifier(Modifier::BOLD);
    }
    if r.italic {
        s = s.add_modifier(Modifier::ITALIC);
    }
    if r.underline {
        s = s.add_modifier(Modifier::UNDERLINED);
    }
    let colour = if r.page_marker {
        theme.page_marker
    } else if r.link.is_some() {
        theme.link
    } else {
        match r.color {
            RunColor::Red => theme.red,
            RunColor::Blue => theme.blue,
            RunColor::Default => Style::default(),
        }
    };
    s.patch(colour)
}

/// Draws a laid-out line, made of `runs` of `text`, at the left of `area`, cut to its width. Writes
/// the buffer directly: the line is already wrapped, and ASCII text (nearly all of it) needs no
/// grapheme or width lookup.
fn draw_line(buf: &mut Buffer, area: Rect, line: &TextLine, runs: &[Run], text: &Chapter, theme: &Theme) {
    let (mut x, right) = (area.x.saturating_add(line.indent), area.right().min(buf.area.right()));
    for r in runs {
        if x >= right {
            break;
        }
        let style = run_style(&r.style, theme);
        let text = r.text(text);
        if text.is_ascii() {
            for b in text.bytes().filter(|b| !b.is_ascii_control()) {
                if x >= right {
                    break;
                }
                buf[(x, area.y)].set_char(char::from(b)).set_style(style);
                x += 1;
            }
        } else {
            x = buf.set_stringn(x, area.y, text, usize::from(right - x), style).0;
        }
    }
}

/// Index of the line that contains `target`, given each line's anchor (the first word on it; None
/// for a blank line): the first line starting with that word, else the last line starting before
/// it. Anchors only increase down the text (a hard-split long word starts two lines), so this is a
/// binary search: a chapter can run to 11,000 lines, and bookmarks look up their lines every frame.
pub(super) fn line_of<T>(lines: &[T], anchor: impl Fn(&T) -> Option<Anchor>, target: Anchor) -> usize {
    // The first anchor at or after line i (runs of blank lines are short), with its line.
    let next = |i: usize| lines[i..].iter().enumerate().find_map(|(j, l)| anchor(l).map(|a| (i + j, a)));
    // The first line whose next anchor isn't before the target.
    let (mut lo, mut hi) = (0, lines.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        match next(mid) {
            Some((_, a)) if a < target => lo = mid + 1,
            _ => hi = mid,
        }
    }
    match next(lo) {
        Some((j, a)) if a == target => j,
        _ => lines[..lo].iter().rposition(|l| anchor(l).is_some()).unwrap_or(0),
    }
}

pub(super) struct Row {
    pub(super) id: String,
    folder: bool,
    /// The book's group name in the title; empty for a folder.
    book: String,
    label: String,
    depth: usize,
    has_children: bool,
}

impl Browser<'_> {
    pub(super) fn rebuild_rows(&mut self) {
        fn walk(entries: &[LibraryEntry], depth: usize, collapsed: &HashSet<String>, rows: &mut Vec<Row>) {
            for e in entries {
                rows.push(Row {
                    id: e.id.clone(),
                    folder: e.is_folder(),
                    book: e.group.clone(),
                    label: e.label.clone(),
                    depth,
                    has_children: !e.children.is_empty(),
                });
                if !collapsed.contains(&e.id) {
                    walk(&e.children, depth + 1, collapsed, rows);
                }
            }
        }
        self.library.rows.clear();
        walk(&self.library.entries, 0, &self.library.collapsed, &mut self.library.rows);
        self.library.sel = self.library.sel.min(self.library.rows.len().saturating_sub(1));
    }

    /// Style for list row `i`. Every other row gets the theme's stripe (a slightly lighter or
    /// darker background); parity comes from the absolute row index so the stripes don't shift
    /// when scrolling.
    fn row_style(theme: &Theme, i: usize, selected: bool, folder: bool) -> Style {
        let mut style = if folder { theme.folder } else { theme.item };
        if !i.is_multiple_of(2) {
            style = style.patch(if folder { theme.stripe_folder } else { theme.stripe });
        }
        if selected {
            style = style.patch(theme.selected);
        }
        style
    }

    /// The centred column the reader's text goes in, as wide as the Text width option allows, moved
    /// to one side when margin notes are shown. The library and chapter list use it too, so all
    /// three screens share one frame. Draws the ruler (faint lines one column outside each edge)
    /// when it's on.
    fn draw_column(&self, f: &mut Frame, body: Rect, width: usize, theme: &Theme) -> Rect {
        let width = u16::try_from(width).unwrap_or(u16::MAX).min(body.width);
        let centred = i32::from(body.x + (body.width - width) / 2);
        let x = u16::try_from(centred + self.notes_shift()).unwrap_or(body.x);
        let column = Rect::new(x, body.y, width, body.height);
        if self.prefs.ruler && column.x >= body.x + 2 {
            let right = column.x + width + 1;
            for y in body.y..body.y + body.height {
                f.buffer_mut().set_string(column.x - 2, y, "│", theme.rule);
                if right < body.x + body.width {
                    f.buffer_mut().set_string(right, y, "│", theme.rule);
                }
            }
        }
        column
    }

    /// A list row's text, cut with "…" to leave one free column at the right of `column`, to match
    /// the space the rows start with on the left.
    fn list_text(text: &str, column: Rect) -> String {
        cut_end(text, usize::from(column.width).saturating_sub(1))
    }

    pub(super) fn render_library(&mut self, f: &mut Frame, body: Rect, width: usize, theme: &Theme) {
        let column = self.draw_column(f, body, width, theme);
        follow(self.library.sel, self.body_height, &mut self.library.top);
        for (k, i) in (self.library.top..self.library.rows.len()).take(self.body_height).enumerate() {
            let r = &self.library.rows[i];
            let folder = r.folder;
            let mark = match (folder, self.library.collapsed.contains(&r.id)) {
                (false, _) => "  ",
                (true, true) => "▸ ",
                (true, false) => "▾ ",
            };
            let text = format!("{}{}{}", " ".repeat(r.depth * 2 + 1), mark, r.label);
            let style = Self::row_style(theme, i, i == self.library.sel, folder);
            f.render_widget(Paragraph::new(Self::list_text(&text, column)).style(style), row_rect(column, k));
        }
    }

    pub(super) fn render_chapters(&mut self, f: &mut Frame, body: Rect, width: usize, theme: &Theme) {
        let column = self.draw_column(f, body, width, theme);
        follow(self.book.sel, self.body_height, &mut self.book.top);
        for (k, i) in (self.book.top..self.book.chapters.len()).take(self.body_height).enumerate() {
            let label = self.title.topic(self.book.chapters[i]).map(chapter_label).unwrap_or_default();
            let style = Self::row_style(theme, i, i == self.book.sel, false);
            f.render_widget(Paragraph::new(Self::list_text(&format!("  {label}"), column)).style(style), row_rect(column, k));
        }
        if self.book.chapters.is_empty() {
            let text = Self::list_text("  (this book has no topics)", column);
            f.render_widget(Paragraph::new(text).style(theme.footer), row_rect(column, 0));
        }
    }

    /// Draws the reader's text. Returns the column it's in, and true if a bookmarked line is on screen.
    pub(super) fn render_reader(&mut self, f: &mut Frame, body: Rect, width: usize, theme: &Theme) -> (Rect, bool) {
        self.reader.scroll_to(self.reader.scroll.min(self.max_scroll()));
        // The column and ruler first, so a bookmark's star is drawn over the left ruler line.
        let column = self.draw_column(f, body, width, theme);
        for (k, line) in self.reader.lines.iter().skip(self.reader.scroll).take(self.body_height).enumerate() {
            draw_line(f.buffer_mut(), row_rect(column, k), line, self.reader.parts.runs(line), &self.reader.text, theme);
        }
        self.highlight_matches(f, column, theme);
        self.draw_links(f, column, theme);
        // Bookmarked lines get a star in the margin, two columns left of the text (on the ruler
        // when it's shown).
        let bookmarks = self.visible_bookmarks();
        if column.x >= body.x + 2 {
            for &(_, k) in &bookmarks {
                let gutter = Rect::new(column.x - 2, column.y + k as u16, 1, 1);
                f.render_widget(Paragraph::new(BOOKMARK_MARK).style(theme.bookmark), gutter);
            }
        }
        self.draw_notes(f.buffer_mut(), column, theme);
        if self.reader.lines.is_empty() {
            f.render_widget(Paragraph::new("(This topic has no text.)").style(theme.footer), row_rect(column, 0));
        }
        (column, !bookmarks.is_empty())
    }

    /// The words on screen, to highlight some of them: each row that has any, with where they are.
    pub(super) fn words_on_screen(&self) -> Vec<(usize, Vec<WordPos>)> {
        let Some(key) = self.reader.layout else { return Vec::new() };
        let (lines, top) = (&self.reader.lines, self.reader.scroll);
        let mut out = Vec::new();
        // The paragraph last laid out, and the words on those of its lines still to come.
        let (mut paragraph, mut words) = (None, Vec::new().into_iter());
        for (row, line) in lines.iter().skip(top).take(self.body_height).enumerate() {
            let Some(at) = line.anchor.map(|a| a.paragraph) else { continue };
            if paragraph != Some(at) {
                paragraph = Some(at);
                // The first on screen may have lines above it.
                let above = lines[..top + row].iter().rev().map(|l| l.anchor.map(|a| a.paragraph));
                let above = above.take_while(|p| p.is_none_or(|p| p == at)).flatten().count();
                words = words_by_line(self.title, &self.reader.text, at as usize, key.width, key.hide_page_markers).into_iter();
                words.by_ref().take(above).for_each(drop);
            }
            out.extend(words.next().map(|w| (row, w)));
        }
        out
    }

    pub(super) fn relayout(&mut self, key: LayoutKey) {
        // Keep the same text at the top when the terminal is resized or a layout option changes.
        let anchor = self.reader.pending_anchor.take().or_else(|| (!self.reader.lines.is_empty()).then(|| self.current_anchor()));
        (self.reader.lines, self.reader.parts) = reader_lines(self.title, &self.reader.text, key);
        self.reader.layout = Some(key);
        self.reader.links = find_links(&self.reader.lines, &self.reader.parts, &self.reader.text);
        self.reader.scroll = anchor.map_or(0, |a| self.line_of(a));
        self.reader.placed = anchor.map(|a| (self.reader.scroll, a));
        if self.reader.pending_context > 0 {
            self.reader.scroll = self.reader.scroll.saturating_sub(self.reader.pending_context);
            self.reader.pending_context = 0;
            self.reader.placed = None;
        }
    }

    /// What Enter does in the library: opens or closes a folder, or opens a book.
    pub(super) fn activate_row(&mut self) {
        let Some(row) = self.library.rows.get(self.library.sel) else { return };
        if row.folder {
            let id = row.id.clone();
            if !self.library.collapsed.remove(&id) {
                self.library.collapsed.insert(id);
            }
            self.rebuild_rows();
            return;
        }
        let (book, label) = (row.book.clone(), row.label.clone());
        self.open_book(&book, &label);
    }

    /// Shows a book's chapter list. Returns false if the title has no such book.
    fn open_book(&mut self, book: &str, label: &str) -> bool {
        let Some(g) = self.title.group(book) else { return false };
        let chapters = (g.first..=g.last).filter(|&n| self.title.topic(n).is_some()).collect();
        self.book = Book { label: label.to_string(), group: g.name.clone(), chapters, ..Book::default() };
        self.view = View::Chapters;
        true
    }

    /// The library label of `book` (a group name), or the group name if it isn't listed.
    pub(super) fn label_for(&self, book: &str) -> String {
        books(&self.library.entries).find(|e| e.group == book).map_or_else(|| book.to_string(), |e| e.label.clone())
    }

    /// The text position at the top of line `line`: the first word on it, or on the next line
    /// that has words (blank lines have none).
    fn anchor_at(&self, line: usize) -> Anchor {
        let after = self.reader.lines.iter().skip(line).find_map(|l| l.anchor);
        let before = || self.reader.lines.iter().take(line).rev().find_map(|l| l.anchor);
        after.or_else(before).unwrap_or_default()
    }

    /// The furthest the reader scrolls: until the last line is the top one, so a place near the
    /// end of a chapter (a bookmark, a match, the saved place) can be shown at the top too.
    pub(super) fn max_scroll(&self) -> usize {
        self.reader.lines.len().saturating_sub(1)
    }

    /// The line of the open chapter containing `anchor`.
    pub(super) fn line_of(&self, anchor: Anchor) -> usize {
        line_of(&self.reader.lines, |l| l.anchor, anchor)
    }

    /// The reading position: the pending one if the chapter hasn't been laid out yet, the word
    /// the view was placed on if it hasn't been scrolled since, else the first word on screen.
    pub(super) fn current_anchor(&self) -> Anchor {
        if let Some(a) = self.reader.pending_anchor {
            return a;
        }
        match self.reader.placed {
            Some((scroll, a)) if scroll == self.reader.scroll => a,
            _ => self.anchor_at(self.reader.scroll),
        }
    }

    /// Where a jump starts from: the place being read, or, from the library or a chapter list, the
    /// place last read (saved on leaving the reader).
    pub(super) fn jump_origin(&self) -> Option<Place> {
        self.reading_place().or_else(|| self.saved_place())
    }

    /// Records `from` in jump history if it differs from the current reading place.
    pub(super) fn record_jump(&mut self, from: Option<Place>) {
        if let Some(from) = from.filter(|p| self.reading_place().as_ref() != Some(p)) {
            self.history.push(from);
        }
    }

    /// Steps back (`Tab`) or forward (`Shift+Tab`) in the jump history, passing over places that
    /// can no longer be opened.
    pub(super) fn step_history(&mut self, back: bool) {
        let current = self.reading_place();
        while let Some(place) = self.history.take(back, current.as_ref()) {
            if self.go_to(&place.book, place.topic, place.anchor) {
                if let Some(cur) = current {
                    self.history.left(back, cur);
                }
                return;
            }
            // Couldn't be read, rather than gone from this title: the data-lost window follows.
            if self.read_error.is_some() {
                return;
            }
        }
        self.status = Some(Status::info(if back { "No earlier place" } else { "No later place" }));
    }

    /// Returns to the saved place (the `l` key).
    pub(super) fn resume(&mut self) {
        let Some(place) = self.saved_place() else {
            self.status = Some(Status::info("No saved place yet; it's recorded as you read."));
            return;
        };
        let from = self.jump_origin();
        if self.go_to(&place.book, place.topic, place.anchor) {
            self.record_jump(from);
        }
    }

    /// Opens a book at a chapter, scrolled to a text position. Returns false if the book or
    /// chapter isn't in this title, or the chapter couldn't be read.
    pub(super) fn go_to(&mut self, book: &str, topic: i32, anchor: Anchor) -> bool {
        let label = self.label_for(book);
        let Some(g) = self.title.group(book) else { return false };
        if topic < g.first || topic > g.last || self.title.topic(topic).is_none() {
            return false;
        }
        // Read first: if it fails, the book, chapter and reading place stay as they were.
        let text = match self.title.text(topic) {
            Ok(text) => text,
            Err(e) => {
                self.read_failed(e);
                return false;
            }
        };
        self.open_book(book, &label);
        let Some(index) = self.book.chapters.iter().position(|&t| t == topic) else { return false };
        self.show_chapter(index, text);
        self.book.sel = index;
        self.reader.pending_anchor = Some(anchor);
        // Highlight the book in the library so Esc lands on it.
        if let Some(i) = self.book_row(book) {
            self.library.sel = i;
        }
        true
    }

    /// The library row of a book, first opening any collapsed folders it is in.
    pub(super) fn book_row(&mut self, book: &str) -> Option<usize> {
        /// Pushes onto `path` the folders holding the book, outermost first; false if not found.
        fn folders(entries: &[LibraryEntry], book: &str, path: &mut Vec<String>) -> bool {
            entries.iter().any(|e| {
                if !e.is_folder() {
                    return e.group == book;
                }
                path.push(e.id.clone());
                if folders(&e.children, book, path) {
                    return true;
                }
                path.pop();
                false
            })
        }
        let mut path = Vec::new();
        if folders(&self.library.entries, book, &mut path) {
            let mut opened = false;
            for id in &path {
                opened |= self.library.collapsed.remove(id);
            }
            if opened {
                self.rebuild_rows();
            }
        }
        self.library.rows.iter().position(|r| !r.folder && r.book == book)
    }

    /// Opens a closed folder (an open one is left alone) or opens a book.
    pub(super) fn expand_row(&mut self) {
        let Some(row) = self.library.rows.get(self.library.sel) else { return };
        if !row.folder {
            self.activate_row();
        } else if self.library.collapsed.remove(&row.id) {
            self.rebuild_rows();
        }
    }

    /// On a book, jumps to its folder; on an open folder, collapses it.
    pub(super) fn collapse_row(&mut self) {
        let Some(row) = self.library.rows.get(self.library.sel) else { return };
        if row.folder && row.has_children && !self.library.collapsed.contains(&row.id) {
            self.library.collapsed.insert(row.id.clone());
            self.rebuild_rows();
            return;
        }
        let depth = row.depth;
        if let Some(parent) = (0..self.library.sel).rev().find(|&i| self.library.rows[i].depth < depth) {
            self.library.sel = parent;
        }
    }

    /// Opens chapter `index` of the open book; returns false if there is no such chapter, or it
    /// couldn't be read (see `read_failed`).
    pub(super) fn open_chapter(&mut self, index: usize) -> bool {
        let Some(&topic) = self.book.chapters.get(index) else { return false };
        let text = match self.title.text(topic) {
            Ok(text) => text,
            Err(e) => {
                self.read_failed(e);
                return false;
            }
        };
        self.show_chapter(index, text);
        true
    }

    /// Shows chapter `index` of the open book, already read, in the reader.
    fn show_chapter(&mut self, index: usize, text: Chapter) {
        self.reader = Reader { chapter: index, text, ..Reader::default() };
        self.view = View::Reader;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{CharPos, Hit};
    use crate::tui::find::{FindScope, SearchResults};
    use crate::tui::test_support::browser;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    /// Text, links and matches are at the same columns, on an indented line too.
    #[test]
    fn links_and_matches_are_highlighted_where_they_are_drawn() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        (b.book.group, b.book.chapters) = ("A".into(), vec![1]);
        let mut text = Chapter::default();
        text.add(crate::orc::Paragraph::default(), &[("Nothing in this one", None)]);
        let indented = crate::orc::Paragraph { left_indent: 720, ..Default::default() };
        text.add(indented, &[("See ", None), ("page 10", Some(1)), (" and more", None)]);
        b.show_chapter(0, text);
        let mut term = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
        // How far the second paragraph is indented, its text, and what's highlighted in either.
        let mut draw = |b: &mut Browser| {
            term.draw(|f| b.render(f)).expect("draw");
            let buf = term.backend().buffer();
            let selected = b.prefs.themes[b.prefs.theme].selected;
            let is_lit = |c: &ratatui::buffer::Cell| c.bg == selected.bg.unwrap_or_default() && c.modifier.contains(selected.add_modifier);
            let row = |y| (0..80).map(|x| buf[(x, y)].symbol()).collect::<String>();
            let start = |word| (0..24).find_map(|y| row(y).find(word).map(|x| (x, y))).expect(word);
            let ((left, above), (x, y)) = (start("Nothing"), start("See"));
            let cells = [above, y].into_iter().flat_map(|y| (0..80).map(move |x| &buf[(x, y)]));
            let lit = cells.filter(|c| is_lit(c)).map(|c| c.symbol()).collect::<String>();
            (x - left, row(y).trim().to_string(), lit)
        };
        assert_eq!(draw(&mut b), (4, "See page 10 and more".into(), String::new()));
        b.reader.link = Some(0);
        assert_eq!(draw(&mut b).2, "page 10");
        b.reader.link = None;
        b.reader.landed = Some(Anchor::new(1, 3));
        assert_eq!(draw(&mut b).2, "and");
        b.reader.landed = None;
        let at = |word, offset| CharPos { anchor: Anchor::new(1, word), offset };
        let hit = Hit { book: "A".into(), topic: 1, start: at(2, 1), last: at(3, 1), snippet: String::new(), snippet_match: (0, 0) };
        let tree = Default::default();
        b.search =
            Some(SearchResults { scope: FindScope::Chapter, query: String::new(), hits: vec![hit], truncated: false, current: 0, tree });
        assert_eq!(draw(&mut b).2, "0 an");
    }

    /// A browser reading a chapter of these paragraphs, chapter 1 of book "A".
    fn reading<'a>(title: &'a Title, paragraphs: &[String]) -> Browser<'a> {
        let mut b = browser(title, Vec::new());
        (b.book.group, b.book.chapters) = ("A".into(), vec![1]);
        let mut text = Chapter::default();
        for p in paragraphs {
            text.add(crate::orc::Paragraph::default(), &[(p, None)]);
        }
        b.show_chapter(0, text);
        b
    }

    /// Draws a window `width` columns wide.
    fn draw(b: &mut Browser, width: u16) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(width, 24)).expect("test terminal");
        term.draw(|f| b.render(f)).expect("draw");
        term.backend().buffer().clone()
    }

    fn results(hits: Vec<Hit>, current: usize) -> SearchResults {
        SearchResults { scope: FindScope::Chapter, query: String::new(), hits, truncated: false, current, tree: Default::default() }
    }

    fn hit(topic: i32, start: Anchor, last: Anchor, last_offset: usize) -> Hit {
        let (start, last) = (CharPos { anchor: start, offset: 0 }, CharPos { anchor: last, offset: last_offset });
        Hit { book: "A".into(), topic, start, last, snippet: String::new(), snippet_match: (0, 0) }
    }

    /// Every match on screen is highlighted, and nothing else, wherever the paragraph is scrolled to and
    /// however it's laid out.
    #[test]
    fn matches_are_highlighted_on_every_line() {
        let title = Title::empty();
        // "beta gamma" at varying distances, so it falls in every part of a line and over its end.
        let long: String = (0..150).map(|i| format!("{}<an_{i}> beta gamma ", "word ".repeat(i % 7))).collect();
        let mut b = reading(&title, &["Something else".into(), long.clone(), "The end".into()]);
        let words: Vec<&str> = long.split_whitespace().collect();
        let betas = words.iter().enumerate().filter(|(_, &w)| w == "beta").map(|(i, _)| i);
        let hits: Vec<Hit> = betas.map(|i| hit(1, Anchor::new(1, i), Anchor::new(1, i + 1), 4)).collect();
        assert_eq!(hits.len(), 150);
        b.search = Some(results(hits, usize::MAX));
        for (hide_page_markers, double_spacing) in [(false, false), (true, false), (false, true), (true, true)] {
            (b.prefs.hide_page_markers, b.prefs.double_spacing) = (hide_page_markers, double_spacing);
            draw(&mut b, 80);
            let mut seen = 0;
            for scroll in 0..=b.max_scroll() {
                b.reader.scroll_to(scroll);
                let buf = draw(&mut b, 80);
                for y in b.body_top..b.body_top + b.body_height as u16 {
                    let row: String = (0..80).map(|x| buf[(x, y)].symbol()).collect();
                    let lit = |x| buf[(x, y)].modifier.contains(Modifier::UNDERLINED);
                    let shown: String = (0..80).map(|x| if lit(x) { '^' } else { ' ' }).collect();
                    let want = row.replace("beta gamma", "^^^^^^^^^^").replace("beta", "^^^^").replace("gamma", "^^^^^");
                    let want: String = want.chars().map(|c| if c == '^' { '^' } else { ' ' }).collect();
                    assert_eq!(shown, want, "line {scroll}: {row}");
                    seen += want.matches('^').count();
                }
            }
            assert!(seen > 1500, "{seen}");
        }
    }

    /// A word too long for a line is split, and a match in it is highlighted where its part of it is.
    #[test]
    fn a_match_in_a_split_word_is_highlighted() {
        let title = Title::empty();
        let mut b = reading(&title, &[format!("{}needle{}", "a".repeat(100), "b".repeat(60))]);
        let mut found = hit(1, Anchor::new(0, 0), Anchor::new(0, 0), 105);
        found.start.offset = 100;
        b.search = Some(results(vec![found], usize::MAX));
        let buf = draw(&mut b, 80);
        let lit: String = buf.content().iter().filter(|c| c.modifier.contains(Modifier::UNDERLINED)).map(|c| c.symbol()).collect();
        assert_eq!(lit, "needle");
    }

    /// The next match scrolls the reader only if it's off screen, leaving two lines above it.
    #[test]
    fn stepping_through_matches_scrolls_to_them() {
        let title = Title::empty();
        let mut b = reading(&title, &(0..80).map(|i| format!("Paragraph {i}")).collect::<Vec<_>>());
        draw(&mut b, 80);
        let at = |topic, p| hit(topic, Anchor::new(p, 0), Anchor::new(p, 0), 8);
        let hits = vec![at(1, 40), at(1, 41), at(1, 3), at(2, 60)];
        assert_eq!(crate::tui::find::hit_keys(&hits), [("A", 1), ("A", 1), ("A", 1), ("A", 2)]);
        b.search = Some(results(hits, 3));
        // A blank line after each paragraph: paragraph n is on line 2n.
        for (scroll, shown) in [(78, 1), (78, 2), (4, 3)] {
            b.next_match(1);
            assert_eq!(b.reader.scroll, scroll);
            assert!(b.status.as_ref().is_some_and(|s| s.text.starts_with(&format!("Match {shown} of 4"))));
        }
        // The last is in a chapter this title doesn't have.
        b.next_match(1);
        assert_eq!(b.reader.scroll, 4);
    }

    /// The word at the top of the screen stays there when the window's width changes.
    #[test]
    fn a_resize_keeps_the_place() {
        let title = Title::empty();
        let paragraphs: Vec<String> = (0..30).map(|i| format!("Paragraph {i} {}", "and some more words ".repeat(20))).collect();
        let mut b = reading(&title, &paragraphs);
        draw(&mut b, 120);
        b.reader.scroll_to(50);
        let place = b.current_anchor();
        assert!(place > Anchor::new(5, 0));
        for width in [80, 100, 120] {
            draw(&mut b, width);
            assert_eq!((b.current_anchor(), b.reader.scroll), (place, b.line_of(place)), "{width}");
        }
        assert_eq!(b.reader.scroll, 50);
    }

    #[test]
    fn double_spacing_adds_a_blank_line_after_each() {
        let title = Title::empty();
        let b = reading(&title, &["one two three four".into(), "five".into()]);
        let shown = |double_spacing| -> Vec<bool> {
            let key = LayoutKey { width: 10, hide_page_markers: false, double_spacing };
            reader_lines(&title, &b.reader.text, key).0.iter().map(|l| !l.is_blank()).collect()
        };
        assert_eq!(shown(false), [true, true, false, true]);
        assert_eq!(shown(true), [true, false, true, false, false, true]);
    }

    /// A bookmark's excerpt is the first line with words on it, without its page markers.
    #[test]
    fn excerpts_leave_out_page_markers() {
        let title = Title::empty();
        let mut b = reading(&title, &["<an_1>".into(), "Some <an_2> words  here".into(), "More".into()]);
        draw(&mut b, 80);
        let excerpts: Vec<String> = [0, 1, 2, 3, 9].map(|line| b.excerpt_at(line)).into();
        assert_eq!(excerpts, ["Some words here", "Some words here", "Some words here", "More", ""]);
    }

    #[test]
    fn finds_the_line_holding_a_word() {
        // Paragraph 0 wraps over lines 0-1 (words 0-3 and 4-6), a blank line, then paragraph 1
        // whose long first word is hard-split over lines 3-4.
        let a = Anchor::new;
        let anchors = [Some(a(0, 0)), Some(a(0, 4)), None, Some(a(1, 0)), Some(a(1, 0)), Some(a(1, 1))];
        let at = |p, w| line_of(&anchors, |&a| a, a(p, w));
        assert_eq!(at(0, 0), 0);
        assert_eq!(at(0, 3), 0);
        assert_eq!(at(0, 5), 1);
        assert_eq!(at(1, 0), 3); // a split word: the line it starts on
        assert_eq!(at(1, 7), 5);
        assert_eq!(at(9, 0), 5); // past the end: the last line
    }

    #[test]
    fn jump_history_steps_back_and_forward() {
        let p = |topic: i32, para: usize| Place { book: "B".into(), topic, anchor: Anchor::new(para, 0) };
        let mut h = JumpHistory::default();
        assert!(!h.can_go_back());
        // Jumping from p(1,0) -> p(2,0) -> p(3,0).
        h.push(p(1, 0));
        h.push(p(1, 0)); // consecutive duplicate ignored
        h.push(p(2, 0));
        assert!(h.can_go_back());
        // Step back from p(3,0) -> p(2,0) -> p(1,0).
        assert_eq!(h.take(true, Some(&p(3, 0))), Some(p(2, 0)));
        h.left(true, p(3, 0));
        assert_eq!(h.take(true, Some(&p(2, 0))), Some(p(1, 0)));
        h.left(true, p(2, 0));
        assert_eq!(h.take(true, Some(&p(1, 0))), None);
        // Step forward -> p(2,0).
        assert_eq!(h.take(false, Some(&p(1, 0))), Some(p(2, 0)));
        h.left(false, p(1, 0));
        // A new jump forgets the places ahead.
        h.push(p(2, 0));
        assert_eq!(h.take(false, Some(&p(4, 0))), None);
        assert_eq!(h.take(true, Some(&p(4, 0))), Some(p(2, 0)));
        // The current place is skipped, and only the newest MAX_HISTORY are kept.
        h.push(p(5, 0));
        assert_eq!(h.take(true, Some(&p(5, 0))), Some(p(1, 0)));
        for i in 0..150 {
            h.push(p(i, 0));
        }
        assert_eq!(h.back.len(), MAX_HISTORY);
        assert_eq!(h.back.front(), Some(&p(50, 0)));
    }
}
