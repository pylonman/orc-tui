//! The library, chapter list and reader: drawing them and moving between books and chapters.

use crate::layout::{layout, Anchor, Line as TextLine, Run, RunColor};
use crate::library::LibraryEntry;
use crate::title::{Paragraph as TextParagraph, Title, Topic};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::HashSet;
use super::{Browser, View};
use super::bookmark_list::BOOKMARK_MARK;
use super::theme::Theme;
use super::widgets::{follow, row_rect};

/// The open chapter: its text, laid out for the screen, and where it is scrolled to.
#[derive(Default)]
pub(super) struct Reader {
    /// Index into `Browser::chapters`.
    pub(super) chapter: usize,
    pub(super) paragraphs: Vec<TextParagraph>,
    pub(super) lines: Vec<TextLine>,
    /// The width `lines` were laid out for; None lays them out again when next drawn.
    pub(super) layout_width: Option<usize>,
    /// The line at the top of the screen.
    pub(super) scroll: usize,
    /// Text position to scroll to once the chapter is laid out.
    pub(super) pending_anchor: Option<Anchor>,
    /// Lines to scroll back from the pending position, so a match isn't on the very top line.
    pub(super) pending_context: usize,
    /// The exact text position the view was last placed on, with the scroll it gave. While the
    /// scroll is unchanged this is the reading position, so resizing back and forth (which moves
    /// that word to mid-line in a narrow window) doesn't creep upwards.
    pub(super) placed: Option<(usize, Anchor)>,
}

/// Lays out a chapter for the reader: wrapped to `width`, with a blank row after every line of
/// text when `double_spacing` is on (so paragraphs, already a blank line apart, get two).
pub(super) fn reader_lines(
    title: &Title,
    paragraphs: &[TextParagraph],
    width: usize,
    hide_markers: bool,
    double_spacing: bool,
) -> Vec<TextLine> {
    let lines = layout(title, paragraphs, width, hide_markers);
    if !double_spacing {
        return lines;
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
    out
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

fn run_style(r: &Run, theme: &Theme) -> Style {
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
    } else if r.link {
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

fn render_line<'a>(line: &'a TextLine, theme: &Theme) -> Line<'a> {
    Line::from(line.runs.iter().map(|r| Span::styled(r.text.as_str(), run_style(r, theme))).collect::<Vec<_>>())
}

/// Index of the line that contains `target`, given each line's anchor (the first word on it):
/// the first line starting with that word, else the last line starting before it. Anchors only
/// increase down the text (a hard-split long word starts two lines).
pub(super) fn line_of(anchors: impl Iterator<Item = Option<Anchor>>, target: Anchor) -> usize {
    let mut found = 0;
    for (i, a) in anchors.enumerate() {
        match a {
            Some(a) if a == target => return i,
            Some(a) if a > target => break,
            Some(_) => found = i,
            None => {}
        }
    }
    found
}

pub(super) struct Row {
    pub(super) id: String,
    kind: char,
    group: String,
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
                    kind: e.kind,
                    group: e.group.clone(),
                    label: e.label.clone(),
                    depth,
                    has_children: !e.children.is_empty(),
                });
                if !collapsed.contains(&e.id) {
                    walk(&e.children, depth + 1, collapsed, rows);
                }
            }
        }
        self.rows.clear();
        walk(&self.library, 0, &self.collapsed, &mut self.rows);
        self.row_sel = self.row_sel.min(self.rows.len().saturating_sub(1));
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

    pub(super) fn render_library(&mut self, f: &mut Frame, body: Rect, theme: &Theme) {
        follow(self.row_sel, self.body_height, &mut self.row_top);
        for (k, i) in (self.row_top..self.rows.len()).take(self.body_height).enumerate() {
            let r = &self.rows[i];
            let folder = r.kind == '+';
            let mark = match (folder, self.collapsed.contains(&r.id)) {
                (false, _) => "  ",
                (true, true) => "▸ ",
                (true, false) => "▾ ",
            };
            let text = format!("{}{}{}", " ".repeat(r.depth * 2 + 1), mark, r.label);
            let style = Self::row_style(theme, i, i == self.row_sel, folder);
            f.render_widget(Paragraph::new(text).style(style), row_rect(body, k));
        }
    }

    pub(super) fn render_chapters(&mut self, f: &mut Frame, body: Rect, theme: &Theme) {
        follow(self.chapter_sel, self.body_height, &mut self.chapter_top);
        for (k, i) in (self.chapter_top..self.chapters.len()).take(self.body_height).enumerate() {
            let label = self.title.topic(self.chapters[i]).map(chapter_label).unwrap_or_default();
            let style = Self::row_style(theme, i, i == self.chapter_sel, false);
            f.render_widget(Paragraph::new(format!("  {label}")).style(style), row_rect(body, k));
        }
        if self.chapters.is_empty() {
            f.render_widget(Paragraph::new("  (this book has no topics)").style(theme.footer), row_rect(body, 0));
        }
    }

    pub(super) fn render_reader(&mut self, f: &mut Frame, body: Rect, width: usize, theme: &Theme) {
        self.reader.scroll = self.reader.scroll.min(self.max_scroll());
        let width = (width as u16).min(body.width);
        let column = Rect::new(body.x + (body.width - width) / 2, body.y, width, body.height);
        for (k, line) in self.reader.lines.iter().skip(self.reader.scroll).take(self.body_height).enumerate() {
            f.render_widget(Paragraph::new(render_line(line, theme)), row_rect(column, k));
        }
        self.highlight_matches(f, column, theme);
        // The ruler: faint lines one column outside each edge of the text.
        if self.prefs.ruler && column.x >= body.x + 2 {
            let right = column.x + width + 1;
            for y in body.y..body.y + body.height {
                f.buffer_mut().set_string(column.x - 2, y, "│", theme.rule);
                if right < body.x + body.width {
                    f.buffer_mut().set_string(right, y, "│", theme.rule);
                }
            }
        }
        // Bookmarked lines get a star in the margin, two columns left of the text (on the ruler
        // when it's shown).
        if column.x >= body.x + 2 {
            for (_, k) in self.visible_bookmarks() {
                let gutter = Rect::new(column.x - 2, column.y + k as u16, 1, 1);
                f.render_widget(Paragraph::new(BOOKMARK_MARK).style(theme.header), gutter);
            }
        }
        if self.reader.lines.is_empty() {
            f.render_widget(Paragraph::new("(This topic has no text.)").style(theme.footer), row_rect(column, 0));
        }
    }

    pub(super) fn relayout(&mut self, width: usize) {
        // Keep the same text at the top when the terminal is resized or page markers toggled.
        let anchor = self.reader.pending_anchor.take().or_else(|| (!self.reader.lines.is_empty()).then(|| self.current_anchor()));
        self.reader.lines =
            reader_lines(self.title, &self.reader.paragraphs, width, self.prefs.hide_page_markers, self.prefs.double_spacing);
        self.reader.layout_width = Some(width);
        self.reader.scroll = anchor.map_or(0, |a| self.line_of(a));
        self.reader.placed = anchor.map(|a| (self.reader.scroll, a));
        if self.reader.pending_context > 0 {
            self.reader.scroll = self.reader.scroll.saturating_sub(self.reader.pending_context);
            self.reader.pending_context = 0;
            self.reader.placed = None;
        }
    }

    pub(super) fn open_row(&mut self) {
        let Some(row) = self.rows.get(self.row_sel) else { return };
        if row.kind == '+' {
            let id = row.id.clone();
            if !self.collapsed.remove(&id) {
                self.collapsed.insert(id);
            }
            self.rebuild_rows();
            return;
        }
        let (group, label) = (row.group.clone(), row.label.clone());
        self.open_book(&group, &label);
    }

    /// Shows a book's chapter list. Returns false if the title has no such group.
    fn open_book(&mut self, group: &str, label: &str) -> bool {
        let Some(g) = self.title.group(group) else { return false };
        self.book_group = g.name.clone();
        self.book_label = label.to_string();
        self.chapters = (g.first..=g.last).filter(|&n| self.title.topic(n).is_some()).collect();
        self.chapter_sel = 0;
        self.chapter_top = 0;
        self.view = View::Chapters;
        true
    }

    /// The library label of the book backed by `group`, or the group name if it isn't listed.
    pub(super) fn label_for(&self, group: &str) -> String {
        fn find(entries: &[LibraryEntry], group: &str) -> Option<String> {
            entries.iter().find_map(|e| {
                if e.kind != '+' && e.group.eq_ignore_ascii_case(group) {
                    Some(e.label.clone())
                } else {
                    find(&e.children, group)
                }
            })
        }
        find(&self.library, group).unwrap_or_else(|| group.to_string())
    }

    /// The text position at the top of line `line`: the first word on it, or on the next line
    /// that has words (blank lines have none).
    fn anchor_at(&self, line: usize) -> Anchor {
        let after = self.reader.lines.iter().skip(line).find_map(|l| l.anchor);
        let before = || self.reader.lines.iter().take(line).rev().find_map(|l| l.anchor);
        after.or_else(before).unwrap_or((0, 0))
    }

    /// The furthest the reader scrolls: until the last line is the top one, so a place near the
    /// end of a chapter (a bookmark, a match, the saved place) can be shown at the top too.
    pub(super) fn max_scroll(&self) -> usize {
        self.reader.lines.len().saturating_sub(1)
    }

    /// The line of the open chapter containing `anchor`.
    pub(super) fn line_of(&self, anchor: Anchor) -> usize {
        line_of(self.reader.lines.iter().map(|l| l.anchor), anchor)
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

    /// Returns to the saved place (the `m` key).
    pub(super) fn resume(&mut self) {
        let Some((group, topic, anchor)) = self.saved_place() else {
            self.status = Some(("No saved place yet; it's recorded as you read.".into(), false));
            return;
        };
        self.go_to(&group, topic, anchor);
    }

    /// Opens a book at a chapter, scrolled to a text position. Returns false if the book or
    /// chapter isn't in this title.
    pub(super) fn go_to(&mut self, group: &str, topic: i32, anchor: Anchor) -> bool {
        let label = self.label_for(group);
        let Some(g) = self.title.group(group) else { return false };
        if topic < g.first || topic > g.last || self.title.topic(topic).is_none() {
            return false;
        }
        self.open_book(group, &label);
        let Some(index) = self.chapters.iter().position(|&t| t == topic) else { return false };
        self.open_chapter(index as i64);
        self.chapter_sel = index;
        self.reader.pending_anchor = Some(anchor);
        // Highlight the book in the library so Esc lands on it.
        if let Some(i) = self.book_row(group) {
            self.row_sel = i;
        }
        true
    }

    /// The library row of a book, first opening any collapsed folders it is in.
    pub(super) fn book_row(&mut self, group: &str) -> Option<usize> {
        /// Pushes onto `path` the folders holding the book, outermost first; false if not found.
        fn folders(entries: &[LibraryEntry], group: &str, path: &mut Vec<String>) -> bool {
            entries.iter().any(|e| {
                if e.kind != '+' {
                    return e.group.eq_ignore_ascii_case(group);
                }
                path.push(e.id.clone());
                if folders(&e.children, group, path) {
                    return true;
                }
                path.pop();
                false
            })
        }
        let mut path = Vec::new();
        if folders(&self.library, group, &mut path) {
            let mut opened = false;
            for id in &path {
                opened |= self.collapsed.remove(id);
            }
            if opened {
                self.rebuild_rows();
            }
        }
        self.rows.iter().position(|r| r.kind != '+' && r.group.eq_ignore_ascii_case(group))
    }

    /// Opens a closed folder (an open one is left alone) or opens a book.
    pub(super) fn expand_row(&mut self) {
        let Some(row) = self.rows.get(self.row_sel) else { return };
        if row.kind != '+' {
            self.open_row();
        } else if self.collapsed.remove(&row.id) {
            self.rebuild_rows();
        }
    }

    /// On a book, jumps to its folder; on an open folder, collapses it.
    pub(super) fn collapse_row(&mut self) {
        let Some(row) = self.rows.get(self.row_sel) else { return };
        if row.kind == '+' && row.has_children && !self.collapsed.contains(&row.id) {
            self.collapsed.insert(row.id.clone());
            self.rebuild_rows();
            return;
        }
        let depth = row.depth;
        if let Some(parent) = (0..self.row_sel).rev().find(|&i| self.rows[i].depth < depth) {
            self.row_sel = parent;
        }
    }

    /// Opens chapter `index` of the open book; returns false if there is no such chapter.
    pub(super) fn open_chapter(&mut self, index: i64) -> bool {
        let Ok(index) = usize::try_from(index) else { return false };
        let Some(&topic) = self.chapters.get(index) else { return false };
        self.reader = Reader { chapter: index, paragraphs: self.title.text(topic), ..Reader::default() };
        self.view = View::Reader;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_line_holding_a_word() {
        // Paragraph 0 wraps over lines 0-1 (words 0-3 and 4-6), a blank line, then paragraph 1
        // whose long first word is hard-split over lines 3-4.
        let anchors = [Some((0, 0)), Some((0, 4)), None, Some((1, 0)), Some((1, 0)), Some((1, 1))];
        let at = |a| line_of(anchors.iter().copied(), a);
        assert_eq!(at((0, 0)), 0);
        assert_eq!(at((0, 3)), 0);
        assert_eq!(at((0, 5)), 1);
        assert_eq!(at((1, 0)), 3); // a split word: the line it starts on
        assert_eq!(at((1, 7)), 5);
        assert_eq!(at((9, 0)), 5); // past the end: the last line
    }
}
