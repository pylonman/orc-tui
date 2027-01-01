//! Find: the prompt, running a search, the list of matches and their highlights in the reader.

use crate::orc::books;
use crate::search::{self, Hit};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;
use super::{Browser, Overlay, Status, View};
use super::browse::chapter_label;
use super::input::{closes, directions, paging, Directions};
use super::mouse::Target;
use super::theme::Theme;
use super::tree::{TREE_ITEM_INDENT, TREE_SINGLE_INDENT, Tree, TreeKey, TreeRow};
use super::widgets::{cut_end, follow, row_rect, step, step_round, types_char, TextInput};

/// What a find searches, set by the screen it is started from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FindScope {
    /// The chapter being read.
    #[default]
    Chapter,
    /// Ticked chapters of the open book.
    Book,
    /// Ticked books of the library.
    Library,
}

/// The part of the find prompt that has the keyboard; Tab moves on to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Focus {
    #[default]
    Query,
    Options,
    Checklist,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FindOption {
    MatchCase,
    WholeWord,
}

/// The find options, in the order they're listed: (option, label, Alt key).
const OPTIONS: [(FindOption, &str, &str); 2] =
    [(FindOption::MatchCase, "Match case", "Alt+C"), (FindOption::WholeWord, "Whole word only", "Alt+W")];

/// The click target of "Alt+A all/none" in the checklist's heading.
const ALL_NONE: &str = "Alt+A all/none";

/// A book or chapter in the find prompt's checklist.
pub(super) struct FindItem {
    label: String,
    /// The book's group name in the title.
    book: String,
    topics: Vec<i32>,
    checked: bool,
}

/// The find prompt. The query and options are kept between searches. The checklist is kept while
/// searching again from the same screen, so its ticks can be refined, but it starts again with
/// everything ticked for another book, or for the library after a search in a book or chapter.
#[derive(Default)]
pub(super) struct FindPrompt {
    pub(super) query: TextInput,
    opts: search::Options,
    scope: FindScope,
    /// The book whose chapters are listed, for FindScope::Book: its group name and its label.
    book: String,
    book_label: String,
    pub(super) items: Vec<FindItem>,
    pub(super) sel: usize,
    top: usize,
    focus: Focus,
    /// The highlighted option, an index into OPTIONS.
    option: usize,
    /// "No matches" and the like, shown under the query.
    message: Option<String>,
}

impl FindPrompt {
    /// The next part to have the focus, going forward or back. A chapter find has no checklist.
    fn next_focus(&self, forward: bool) -> Focus {
        let order: &[Focus] =
            if self.items.is_empty() { &[Focus::Query, Focus::Options] } else { &[Focus::Query, Focus::Options, Focus::Checklist] };
        let n = order.len();
        let i = order.iter().position(|&f| f == self.focus).unwrap_or(0);
        order[if forward { (i + 1) % n } else { (i + n - 1) % n }]
    }

    fn option_on(&self, o: FindOption) -> bool {
        match o {
            FindOption::MatchCase => self.opts.match_case,
            FindOption::WholeWord => self.opts.whole_word,
        }
    }

    fn toggle_option(&mut self, o: FindOption) {
        match o {
            FindOption::MatchCase => self.opts.match_case = !self.opts.match_case,
            FindOption::WholeWord => self.opts.whole_word = !self.opts.whole_word,
        }
    }

    /// A click at screen column `x` of the query's row: the query gets the focus, and a click on
    /// the text moves the cursor there.
    pub(super) fn click_query(&mut self, x: u16) {
        self.focus = Focus::Query;
        self.query.click(x);
    }

    /// A click on option `i`: it gets the focus and is ticked or unticked.
    pub(super) fn click_option(&mut self, i: usize) {
        let Some(&(option, ..)) = OPTIONS.get(i) else { return };
        self.focus = Focus::Options;
        self.option = i;
        self.toggle_option(option);
        self.message = None;
    }

    /// A click on checklist entry `i`: it gets the focus and is ticked or unticked.
    pub(super) fn click_item(&mut self, i: usize) {
        self.focus = Focus::Checklist;
        self.sel = i;
        if let Some(item) = self.items.get_mut(i) {
            item.checked = !item.checked;
        }
        self.message = None;
    }

    /// Keys in the options: ↑↓ (W S) move, round from one end to the other, and Space, ←→ (A D)
    /// tick.
    fn on_options_key(&mut self, k: &KeyEvent) {
        if matches!(k.code, KeyCode::Char(_)) && !types_char(k) {
            return;
        }
        let Directions { up, down, left, right } = directions(k);
        if up || down {
            self.option = step_round(self.option, if up { -1 } else { 1 }, OPTIONS.len());
        } else if left || right || k.code == KeyCode::Char(' ') {
            self.toggle_option(OPTIONS[self.option].0);
        }
    }

    /// Keys in the checklist. ↑↓ (W S) come round from one end to the other; the paging keys
    /// stop at the ends.
    fn on_list_key(&mut self, k: &KeyEvent) {
        if matches!(k.code, KeyCode::Char(_)) && !types_char(k) {
            return;
        }
        let Directions { up, down, left, right } = directions(k);
        if left || right || k.code == KeyCode::Char(' ') {
            if let Some(item) = self.items.get_mut(self.sel) {
                item.checked = !item.checked;
            }
        } else if up || down {
            self.sel = step_round(self.sel, if up { -1 } else { 1 }, self.items.len());
        } else if let Some(delta) = paging(k, 10) {
            self.sel = step(self.sel, delta, self.items.len());
        }
    }
}

/// The last search's matches. While set, they are highlighted in the reader and n/N move
/// between them.
pub(super) struct SearchResults {
    /// Where the search was started; a library or chapter-list search has a results list that
    /// `f` returns to from the reader.
    pub(super) scope: FindScope,
    pub(super) query: String,
    pub(super) hits: Vec<Hit>,
    pub(super) truncated: bool,
    /// The match last jumped to.
    pub(super) current: usize,
    /// The results list, grouped by book and chapter.
    pub(super) tree: Tree,
}

/// A match's snippet in `room` columns, with the match highlighted and kept in view when the
/// snippet is wider.
fn snippet_spans(h: &Hit, room: usize, muted: Style, base: Style) -> Vec<Span<'static>> {
    let (m0, m1) = h.snippet_match;
    let chars: Vec<char> = h.snippet.chars().collect();
    let cut = if m1 + 10 > room { (m1 + 10 - room).min(m0) } else { 0 };
    let lead = if cut > 0 { "…" } else { "" };
    let part = |a: usize, b: usize| chars[a.min(chars.len())..b.min(chars.len())].iter().collect::<String>();
    vec![
        Span::styled(format!("{lead}{}", part(cut, m0)), muted),
        Span::styled(part(m0, m1), base.add_modifier(Modifier::REVERSED | Modifier::BOLD)),
        Span::styled(part(m1, chars.len()), muted),
    ]
}

/// The (book, chapter) keys of search matches, which come in book order.
pub(super) fn hit_keys(hits: &[Hit]) -> Vec<(&str, i32)> {
    hits.iter().map(|h| (&*h.book, h.topic)).collect()
}

/// Lines of text kept above a match, or the page a link leads to, when jumping to it.
pub(super) const JUMP_CONTEXT: usize = 2;

impl Browser<'_> {
    /// Opens the find prompt for the current screen: the library searches ticked books, the
    /// chapter list ticked chapters of its book, and the reader the chapter being read.
    pub(super) fn open_find(&mut self) {
        match self.view {
            View::Library => {
                if self.find.scope != FindScope::Library || self.find.items.is_empty() {
                    let title = self.title;
                    self.find.items = books(&self.library.entries)
                        .filter_map(|e| {
                            let g = title.group(&e.group)?;
                            let topics = (g.first..=g.last).filter(|&n| title.topic(n).is_some()).collect();
                            Some(FindItem { label: e.label.clone(), book: g.name.clone(), topics, checked: true })
                        })
                        .collect();
                    self.find.sel = 0;
                    self.find.top = 0;
                }
                self.find.scope = FindScope::Library;
            }
            View::Chapters => {
                if self.find.scope != FindScope::Book || self.find.book != self.book.group {
                    self.find.items = self
                        .book
                        .chapters
                        .iter()
                        .map(|&t| FindItem {
                            label: self.title.topic(t).map(chapter_label).unwrap_or_default(),
                            book: self.book.group.clone(),
                            topics: vec![t],
                            checked: true,
                        })
                        .collect();
                    self.find.sel = self.book.sel;
                    self.find.top = 0;
                    self.find.book = self.book.group.clone();
                    self.find.book_label = self.book.label.clone();
                }
                self.find.scope = FindScope::Book;
            }
            View::Reader => {
                self.find.scope = FindScope::Chapter;
                self.find.items.clear();
            }
        }
        self.find.message = None;
        self.find.focus = Focus::Query;
        self.find.query.cursor = self.find.query.len();
        self.overlay = Some(Overlay::Find);
    }

    /// Keys in the find prompt. Enter finds from any part, Tab (Shift+Tab) moves the focus between
    /// the query, the options and the checklist, and Alt+letters set options. In the query, keys
    /// edit the text; in the options and the checklist, ↑↓ (W S) move and Space, ←→ (A D) tick.
    pub(super) fn on_find_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Esc => {
                self.overlay = None;
                return;
            }
            KeyCode::Enter => return self.run_search(),
            _ => {}
        }
        let p = &mut self.find;
        let alt = k.modifiers.contains(KeyModifiers::ALT) && !types_char(&k);
        match k.code {
            KeyCode::Tab | KeyCode::BackTab => p.focus = p.next_focus(k.code == KeyCode::Tab),
            KeyCode::Char(c) if alt && matches!(c.to_ascii_lowercase(), 'c' | 'w' | 'a') => match c.to_ascii_lowercase() {
                'c' => p.toggle_option(FindOption::MatchCase),
                'w' => p.toggle_option(FindOption::WholeWord),
                _ => {
                    let all = p.items.iter().all(|i| i.checked);
                    p.items.iter_mut().for_each(|i| i.checked = !all);
                }
            },
            _ => match p.focus {
                Focus::Query => {
                    p.query.edit(&k);
                }
                Focus::Options => p.on_options_key(&k),
                Focus::Checklist => p.on_list_key(&k),
            },
        }
        p.message = None;
    }

    /// Runs the prompt's search. A chapter search jumps to the first match at or after the top of
    /// the screen; others show the list of matches.
    fn run_search(&mut self) {
        let p = &self.find;
        if p.query.text.trim().is_empty() {
            self.find.message = Some("Type something to find".into());
            return;
        }
        let targets: Vec<(String, i32)> = match p.scope {
            FindScope::Chapter if !self.book.chapters.is_empty() => {
                vec![(self.book.group.clone(), self.book.chapters[self.reader.chapter])]
            }
            FindScope::Chapter => Vec::new(),
            _ => p.items.iter().filter(|i| i.checked).flat_map(|i| i.topics.iter().map(|&t| (i.book.clone(), t))).collect(),
        };
        if targets.is_empty() {
            self.find.message = Some("Nothing is ticked to search in".into());
            return;
        }
        let (hits, truncated) = match search::search(self.title, &targets, &p.query.text, p.opts) {
            Ok(found) => found,
            Err(e) => return self.read_failed(e),
        };
        if hits.is_empty() {
            self.find.message = Some("No matches".into());
            return;
        }
        let scope = p.scope;
        let first = if scope == FindScope::Chapter {
            hits.iter().position(|h| self.line_of(h.start.anchor) >= self.reader.scroll).unwrap_or(0)
        } else {
            0
        };
        let mut tree = Tree::default();
        tree.open_single(&hit_keys(&hits));
        self.search = Some(SearchResults { scope, query: p.query.text.trim().to_string(), hits, truncated, current: 0, tree });
        if scope == FindScope::Chapter {
            self.overlay = None;
            self.go_to_hit(first);
        } else {
            self.overlay = Some(Overlay::Results);
        }
    }

    /// Shows match `i`: scrolls to it if it's in the open chapter and off screen, otherwise opens
    /// its chapter, keeping a couple of lines above it.
    fn go_to_hit(&mut self, i: usize) {
        let Some(s) = &mut self.search else { return };
        let Some(h) = s.hits.get(i).cloned() else { return };
        s.current = i;
        let progress = format!("Match {} of {}{}", i + 1, s.hits.len(), if s.truncated { "+" } else { "" });
        let then = if s.scope == FindScope::Chapter { "Esc ends search" } else { "f results" };
        let anchor = h.start.anchor;
        let in_open_chapter = self.view == View::Reader
            && !self.reader.text.lines().is_empty()
            && self.book.chapters.get(self.reader.chapter) == Some(&h.topic)
            && *self.book.group == *h.book;
        let from = self.jump_origin();
        if in_open_chapter {
            let line = self.line_of(anchor);
            if line < self.reader.scroll || line >= self.reader.scroll + self.body_height {
                self.reader.scroll_to(line.saturating_sub(JUMP_CONTEXT));
                self.record_jump(from);
            }
        } else if self.go_to(&h.book, h.topic, anchor) {
            self.reader.pending_context = JUMP_CONTEXT;
            self.record_jump(from);
        }
        self.status = Some(Status::info(format!("{progress} · n/N next/prev · {then}")));
    }

    /// Keys in the list of matches, after moving and paging.
    pub(super) fn on_results_key(&mut self, k: &KeyEvent) {
        let Directions { left, right, .. } = directions(k);
        let enter = k.code == KeyCode::Enter;
        if left || right || enter {
            let Some(s) = &mut self.search else { return };
            match s.tree.on_key(&hit_keys(&s.hits), left, right, enter) {
                TreeKey::Go(i) => {
                    self.overlay = None;
                    self.go_to_hit(i);
                }
                // Back to the prompt to refine the search, as with Esc.
                TreeKey::Leave => self.overlay = Some(Overlay::Find),
                TreeKey::Stay => {}
            }
        } else if closes(k) {
            self.overlay = Some(Overlay::Find);
        }
    }

    /// The next (1) or previous (-1) match, wrapping around.
    pub(super) fn next_match(&mut self, delta: i64) {
        let Some(s) = &self.search else { return };
        self.go_to_hit(step_round(s.current, delta, s.hits.len()));
    }

    /// Highlights the last search's matches on screen; the current match stands out.
    pub(super) fn highlight_matches(&self, f: &mut Frame, column: Rect, theme: &Theme) {
        let Some(s) = &self.search else { return };
        let Some(&topic) = self.book.chapters.get(self.reader.chapter) else { return };
        // A chapter's matches are together, in reading order.
        let here = |h: &Hit| h.topic == topic && *h.book == *self.book.group;
        let Some(start) = s.hits.iter().position(here) else { return };
        let count = s.hits[start..].iter().take_while(|&h| here(h)).count();
        let hits: &[Hit] = &s.hits[start..start + count];
        // Matches and lines are both in reading order, so only the matches between the first and
        // last word on screen need checking.
        let lines = self.words_on_screen();
        let mut places = lines.iter().flat_map(|(_, words)| words).map(|w| w.place);
        let Some(first) = places.next() else { return };
        let last = places.next_back().unwrap_or(first);
        let from = hits.partition_point(|h| h.last.anchor < first);
        let to = hits.partition_point(|h| h.start.anchor <= last);
        let (hits, first_index) = (&hits[from..to], start + from);
        if hits.is_empty() {
            return;
        }
        let other = Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED).patch(theme.link);
        let buf = f.buffer_mut();
        let mut paint = |line: usize, from: u16, to: u16, style: Style| {
            let (y, to) = (column.y + (line - self.reader.scroll) as u16, to.min(column.width));
            if from < to {
                buf.set_style(Rect::new(column.x + from, y, to - from, 1), style);
            }
        };
        for &(line, ref words) in &lines {
            for (wi, wp) in words.iter().enumerate() {
                let anchor = wp.place;
                // A match lies within one paragraph, so this is its words.
                for (index, h) in (first_index..).zip(hits) {
                    if anchor < h.start.anchor || anchor > h.last.anchor {
                        continue;
                    }
                    let style = if index == s.current { theme.selected } else { other };
                    // Characters of the match within this word, then within the part on this line.
                    let lo = if anchor == h.start.anchor { h.start.offset } else { 0 };
                    let hi = if anchor == h.last.anchor { h.last.offset + 1 } else { usize::MAX };
                    let (part_lo, part_hi) = (usize::from(wp.offset), usize::from(wp.offset + wp.len));
                    let (a, b) = (lo.max(part_lo), hi.min(part_hi));
                    if a < b {
                        paint(line, wp.col + (a - part_lo) as u16, wp.col + (b - part_lo) as u16, style);
                    }
                    // A phrase continuing to the next word on this line covers the gap too.
                    if hi == usize::MAX && b == part_hi {
                        if let Some(next) = words.get(wi + 1) {
                            if next.place <= h.last.anchor {
                                paint(line, wp.col + wp.len, next.col, style);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn render_find(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let popup_width = usize::from(area.width).saturating_sub(4).clamp(56, 72);
        let list = !self.find.items.is_empty();
        let rows = 6 + if list { 1 + self.find.items.len() } else { 0 };
        let title = match self.find.scope {
            FindScope::Library => "Find in the library".to_string(),
            // The checklist's book, which isn't the open one when the prompt is reopened from the
            // matches of a search started in another book.
            FindScope::Book => format!("Find in {}", self.find.book_label),
            FindScope::Chapter => "Find in this chapter".to_string(),
        };
        let hint = match (self.find.focus, list) {
            (Focus::Query, _) => "Enter find · Tab options · Esc cancel",
            (Focus::Options, true) => "Enter find · Space tick · Tab checklist · Esc cancel",
            _ => "Enter find · Space tick · Tab text box · Esc cancel",
        };
        let inner = self.popup(f, area, &title, hint, popup_width, rows + 2);
        let muted = theme.popup.patch(theme.footer);
        let p = &mut self.find;

        // The label is highlighted like the checklist's row while the query has the focus.
        let selected = theme.popup.patch(theme.selected);
        let query_focus = p.focus == Focus::Query;
        let query_row = row_rect(inner, 1);
        // The whole row can be clicked: on the label, it gives the query the focus.
        self.clicks.add(query_row, Target::Text);
        let label = if query_focus { selected } else { theme.popup.patch(theme.header) };
        f.render_widget(Paragraph::new(" Find:").style(label), Rect { x: query_row.x + 1, width: query_row.width.min(6), ..query_row });
        let query_box = Rect { x: query_row.x + 7, width: query_row.width.saturating_sub(7), ..query_row };
        p.query.render(f, query_box, " ", theme.popup, theme.popup, query_focus);
        if let Some(msg) = &p.message {
            f.render_widget(Paragraph::new(format!("        {msg}")).style(theme.popup.patch(theme.error)), row_rect(inner, 2));
        }

        let check = |on: bool| if on { "[x]" } else { "[ ]" };
        for (i, &(option, label, key)) in OPTIONS.iter().enumerate() {
            let on = p.option_on(option);
            let highlighted = p.focus == Focus::Options && i == p.option;
            let (style, key_style) = if highlighted { (selected, selected) } else { (theme.popup, muted) };
            let line = Line::from(vec![Span::raw(format!("  {} {label:<17}", check(on))), Span::styled(key, key_style)]);
            f.render_widget(Paragraph::new(line).style(style), row_rect(inner, 3 + i));
            self.clicks.add(row_rect(inner, 3 + i), Target::FindOption(i));
        }
        if !list {
            return;
        }

        let ticked = p.items.iter().filter(|i| i.checked).count();
        let heading = format!("  Search in: {ticked} of {} ticked   ({ALL_NONE})", p.items.len());
        f.render_widget(Paragraph::new(heading.as_str()).style(muted), row_rect(inner, 6));
        // "Alt+A all/none" can be clicked: it ends the heading, before the ")".
        let (all_none, heading_row) = (ALL_NONE.chars().count(), row_rect(inner, 6));
        let key = heading.chars().count() - all_none - 1;
        let all_none_width = (all_none as u16).min(heading_row.width.saturating_sub(key as u16));
        let alt_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT);
        self.clicks.add(Rect { x: heading_row.x + key as u16, width: all_none_width, ..heading_row }, Target::Key(alt_a));
        let visible = usize::from(inner.height).saturating_sub(7).max(1);
        follow(p.sel, visible, &mut p.top);
        for (k, i) in (p.top..p.items.len()).take(visible).enumerate() {
            let item = &p.items[i];
            let style = if i == p.sel && p.focus == Focus::Checklist { selected } else { theme.popup };
            let text = format!("  {} {}", check(item.checked), item.label);
            f.render_widget(Paragraph::new(text).style(style), row_rect(inner, 7 + k));
            self.clicks.add(row_rect(inner, 7 + k), Target::FindItem(i));
        }
    }

    pub(super) fn render_results(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let Some(s) = &self.search else { return };
        let n = s.hits.len();
        let count = if n == 1 { "1 match".to_string() } else { format!("{n}{} matches", if s.truncated { "+" } else { "" }) };
        let title = format!("{count} for \"{}\"", s.query);
        let keys = hit_keys(&s.hits);
        let rows = s.tree.rows(&keys);
        let width = usize::from(area.width).saturating_sub(4).clamp(50, 90);
        let hint = "→ open · ← close · Enter go · Esc back to search";
        let inner = self.popup(f, area, &title, hint, width, rows.len() + 2);
        let text_width = usize::from(inner.width).saturating_sub(TREE_ITEM_INDENT + 1);
        let visible = usize::from(inner.height).max(1);
        let sel = s.tree.sel.min(rows.len().saturating_sub(1));
        let mut top = s.tree.top;
        follow(sel, visible, &mut top);
        for (k, &row) in rows.iter().enumerate().skip(top).take(visible) {
            let base = if k == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            let muted = if k == sel { base } else { base.patch(theme.footer) };
            let indent = " ".repeat(TREE_ITEM_INDENT);
            let line = match row {
                TreeRow::Item(i) => {
                    let mut spans = vec![Span::raw(indent)];
                    spans.extend(snippet_spans(&s.hits[i], text_width, muted, base));
                    Line::from(spans)
                }
                // The chapter's name, then as much of the match's snippet as fits.
                TreeRow::Single(i) => {
                    let name = cut_end(&self.chapter_name(s.hits[i].topic), text_width / 2);
                    let room = text_width.saturating_sub(name.width() + 3);
                    let mut spans = vec![Span::raw(format!("{}{name} — ", " ".repeat(TREE_SINGLE_INDENT)))];
                    spans.extend(snippet_spans(&s.hits[i], room, muted, base));
                    Line::from(spans)
                }
                _ => Line::from(self.tree_group_text(&keys, &s.tree, row, usize::from(inner.width))),
            };
            f.render_widget(Paragraph::new(line).style(base), row_rect(inner, k - top));
            self.clicks.add(row_rect(inner, k - top), Target::Row(k));
        }
        if let Some(s) = &mut self.search {
            s.tree.sel = sel;
            s.tree.top = top;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orc::Title;
    use crate::tui::test_support::{browser, screen_row};

    #[test]
    fn ending_a_search_shows_the_usual_key_hints() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        let search = || SearchResults {
            scope: FindScope::Chapter,
            query: "x".into(),
            hits: Vec::new(),
            truncated: false,
            current: 0,
            tree: Tree::default(),
        };
        // Esc and Backspace alike: the first press ends the search, the next goes up to the chapters.
        for key in [KeyCode::Esc, KeyCode::Backspace] {
            b.view = View::Reader;
            b.search = Some(search());
            b.status = Some(Status::info("Match 1 of 1"));
            b.on_key(KeyEvent::new(key, KeyModifiers::NONE));
            assert!(b.search.is_none(), "{key:?}");
            assert!(b.status.is_none(), "no \"Search ended\" message");
            assert!(b.view == View::Reader, "the first {key:?} only ends the search");
            b.on_key(KeyEvent::new(key, KeyModifiers::NONE));
            assert!(b.view == View::Chapters, "then {key:?} goes up to the chapter list");
        }
    }

    #[test]
    fn the_find_prompt_names_the_book_it_searches() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.view = View::Chapters;
        (b.book.group, b.book.label, b.book.chapters) = ("ANTHEM".into(), "Anthem".into(), vec![1, 2]);
        b.open_find();
        // Reading another book, then back to the prompt from the first book's matches.
        (b.book.group, b.book.label, b.view) = ("TF".into(), "The Fountainhead".into(), View::Reader);
        b.overlay = Some(Overlay::Find);
        assert!((0..24).any(|y| screen_row(&mut b, y).contains("Find in Anthem")));
    }

    #[test]
    fn tab_moves_the_find_prompt_between_the_text_the_options_and_the_checklist() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.view = View::Chapters;
        (b.book.group, b.book.label, b.book.chapters) = ("ANTHEM".into(), "Anthem".into(), vec![1, 2]);
        b.open_find();
        let mut press = |code: KeyCode, modifiers: KeyModifiers| {
            b.on_key(KeyEvent::new(code, modifiers));
            (0..24).map(|y| screen_row(&mut b, y)).collect::<Vec<_>>().join("\n")
        };
        let plain = KeyModifiers::NONE;
        // WASD types while the text box has the focus.
        for c in "wad".chars() {
            press(KeyCode::Char(c), plain);
        }
        // In the options, S moves down to "Whole word only" and Space ticks it.
        press(KeyCode::Tab, plain);
        press(KeyCode::Char('s'), plain);
        let screen = press(KeyCode::Char(' '), plain);
        assert!(screen.contains("[ ] Match case") && screen.contains("[x] Whole word only"), "{screen}");
        // In the checklist, S moves down, Space and A D tick, and nothing is typed.
        press(KeyCode::Tab, plain);
        for c in "s ad".chars() {
            press(KeyCode::Char(c), plain);
        }
        let screen = press(KeyCode::Char('w'), plain);
        assert!(screen.contains("1 of 2 ticked") && screen.contains("Find: wad "), "{screen}");
        assert!(screen.contains("[ ] Match case") && screen.contains("[x] Whole word only"), "{screen}");
        // Up from the top of the checklist goes round to the bottom, and down from the bottom of the
        // options round to the top.
        press(KeyCode::Up, plain);
        let screen = press(KeyCode::Char(' '), plain);
        assert!(screen.contains("2 of 2 ticked"), "{screen}");
        press(KeyCode::Char(' '), plain);
        press(KeyCode::BackTab, plain);
        press(KeyCode::Down, plain);
        let screen = press(KeyCode::Char(' '), plain);
        assert!(screen.contains("[x] Match case") && screen.contains("[x] Whole word only"), "{screen}");
        press(KeyCode::Char(' '), plain);
        press(KeyCode::Down, plain);
        press(KeyCode::Tab, plain);
        // Tab goes round to the text box, and Shift+Tab back the other way.
        press(KeyCode::Tab, plain);
        press(KeyCode::Char('a'), KeyModifiers::CONTROL);
        press(KeyCode::Char('x'), plain);
        press(KeyCode::BackTab, plain);
        press(KeyCode::BackTab, plain);
        let screen = press(KeyCode::Char('d'), plain);
        assert!(screen.contains("Find: xwad ") && screen.contains("1 of 2 ticked"), "{screen}");
        assert!(screen.contains("[ ] Whole word only"), "D unticked the highlighted option: {screen}");
    }
}
