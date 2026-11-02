//! Find: the prompt, running a search, the list of matches and their highlights in the reader.

use crate::library::LibraryEntry;
use crate::search::{self, Hit};
use crate::title::Title;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use super::{Browser, Overlay, View};
use super::browse::chapter_label;
use super::input::{closes, directions, paging};
use super::mouse::Target;
use super::theme::Theme;
use super::tree::{TREE_ITEM_INDENT, TREE_SINGLE_INDENT, Tree, TreeKey, TreeRow};
use super::widgets::{follow, row_rect, step, step_round, types_char, TextInput};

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

/// The find options, in the order they're listed: (label, Alt key).
const OPTIONS: [(&str, &str); 2] = [("Match case", "Alt+C"), ("Whole word only", "Alt+W")];

/// A book or chapter in the find prompt's checklist.
pub(super) struct FindItem {
    label: String,
    group: String,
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

    fn toggle_option(&mut self, i: usize) {
        let o = &mut self.opts;
        if i == 0 {
            o.match_case = !o.match_case;
        } else {
            o.whole_word = !o.whole_word;
        }
    }

    /// A click on the query, `at` columns into the text (None on the label): the query gets the
    /// focus.
    pub(super) fn click_query(&mut self, at: Option<usize>) {
        self.focus = Focus::Query;
        self.query.click(at);
    }

    /// A click on option `i`: it gets the focus and is ticked or unticked.
    pub(super) fn click_option(&mut self, i: usize) {
        self.focus = Focus::Options;
        self.option = i;
        self.toggle_option(i);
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
        let (up, down, left, right) = directions(k);
        if up || down {
            self.option = step_round(self.option, if up { -1 } else { 1 }, OPTIONS.len());
        } else if left || right || k.code == KeyCode::Char(' ') {
            self.toggle_option(self.option);
        }
    }

    /// Keys in the checklist. ↑↓ (W S) come round from one end to the other; the paging keys
    /// stop at the ends.
    fn on_list_key(&mut self, k: &KeyEvent) {
        if matches!(k.code, KeyCode::Char(_)) && !types_char(k) {
            return;
        }
        let (up, down, left, right) = directions(k);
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
    hits.iter().map(|h| (h.group.as_str(), h.topic)).collect()
}

/// Lines of text kept above a match when jumping to it.
const MATCH_CONTEXT: usize = 2;

impl Browser<'_> {
    /// Opens the find prompt for the current screen: the library searches ticked books, the
    /// chapter list ticked chapters of its book, and the reader the chapter being read.
    pub(super) fn open_find(&mut self) {
        match self.view {
            View::Library => {
                if self.find.scope != FindScope::Library || self.find.items.is_empty() {
                    fn books(entries: &[LibraryEntry], title: &Title, out: &mut Vec<FindItem>) {
                        for e in entries {
                            if e.kind != '+' {
                                if let Some(g) = title.group(&e.group) {
                                    let topics = (g.first..=g.last).filter(|&n| title.topic(n).is_some()).collect();
                                    out.push(FindItem { label: e.label.clone(), group: g.name.clone(), topics, checked: true });
                                }
                            }
                            books(&e.children, title, out);
                        }
                    }
                    let mut items = Vec::new();
                    books(&self.library.entries, self.title, &mut items);
                    self.find.items = items;
                    self.find.sel = 0;
                    self.find.top = 0;
                }
                self.find.scope = FindScope::Library;
            }
            View::Chapters => {
                if self.find.scope != FindScope::Book || !self.find.book.eq_ignore_ascii_case(&self.book.group) {
                    self.find.items = self
                        .book
                        .chapters
                        .iter()
                        .map(|&t| FindItem {
                            label: self.title.topic(t).map(chapter_label).unwrap_or_default(),
                            group: self.book.group.clone(),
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
                'c' => p.toggle_option(0),
                'w' => p.toggle_option(1),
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
            _ => p.items.iter().filter(|i| i.checked).flat_map(|i| i.topics.iter().map(|&t| (i.group.clone(), t))).collect(),
        };
        if targets.is_empty() {
            self.find.message = Some("Nothing is ticked to search in".into());
            return;
        }
        let (hits, truncated) = search::search(self.title, &targets, &p.query.text, p.opts);
        if hits.is_empty() {
            self.find.message = Some("No matches".into());
            return;
        }
        let scope = p.scope;
        let first = if scope == FindScope::Chapter {
            hits.iter().position(|h| self.line_of((h.start.0, h.start.1)) >= self.reader.scroll).unwrap_or(0)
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
        let anchor = (h.start.0, h.start.1);
        let in_open_chapter = self.view == View::Reader
            && !self.reader.lines.is_empty()
            && self.book.chapters.get(self.reader.chapter) == Some(&h.topic)
            && self.book.group.eq_ignore_ascii_case(&h.group);
        if in_open_chapter {
            let line = self.line_of(anchor);
            if line < self.reader.scroll || line >= self.reader.scroll + self.body_height {
                self.reader.scroll = line.saturating_sub(MATCH_CONTEXT);
                self.reader.placed = None;
            }
        } else if self.go_to(&h.group, h.topic, anchor) {
            self.reader.pending_context = MATCH_CONTEXT;
        }
        self.status = Some((format!("{progress} · n/N next/prev · {then}"), false));
    }

    /// Keys in the list of matches, after moving and paging.
    pub(super) fn on_results_key(&mut self, k: &KeyEvent) {
        let (_, _, left, right) = directions(k);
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
    pub(super) fn next_match(&mut self, delta: isize) {
        let Some(s) = &self.search else { return };
        let n = s.hits.len() as isize;
        let i = (s.current as isize + delta).rem_euclid(n.max(1)) as usize;
        self.go_to_hit(i);
    }

    /// Highlights the last search's matches on screen; the current match stands out.
    pub(super) fn highlight_matches(&self, f: &mut Frame, column: Rect, theme: &Theme) {
        let Some(s) = &self.search else { return };
        let Some(&topic) = self.book.chapters.get(self.reader.chapter) else { return };
        let hits: Vec<(usize, &Hit)> =
            s.hits.iter().enumerate().filter(|(_, h)| h.topic == topic && h.group.eq_ignore_ascii_case(&self.book.group)).collect();
        if hits.is_empty() {
            return;
        }
        let other = Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED).patch(theme.link);
        let buf = f.buffer_mut();
        let mut paint = |row: usize, from: u16, to: u16, style: Style| {
            let to = to.min(column.width);
            if from < to {
                buf.set_style(Rect::new(column.x + from, column.y + row as u16, to - from, 1), style);
            }
        };
        for (row, line) in self.reader.lines.iter().skip(self.reader.scroll).take(self.body_height).enumerate() {
            for (wi, wp) in line.words.iter().enumerate() {
                let (para, word) = wp.anchor;
                for &(index, h) in &hits {
                    if para != h.start.0 || word < h.start.1 || word > h.last.1 {
                        continue;
                    }
                    let style = if index == s.current { theme.selected } else { other };
                    // Characters of the match within this word, then within the part on this line.
                    let lo = if word == h.start.1 { h.start.2 } else { 0 };
                    let hi = if word == h.last.1 { h.last.2 + 1 } else { usize::MAX };
                    let (part_lo, part_hi) = (usize::from(wp.offset), usize::from(wp.offset + wp.len));
                    let (a, b) = (lo.max(part_lo), hi.min(part_hi));
                    if a < b {
                        paint(row, wp.col + (a - part_lo) as u16, wp.col + (b - part_lo) as u16, style);
                    }
                    // A phrase continuing to the next word on this line covers the gap too.
                    if hi == usize::MAX && b == part_hi {
                        if let Some(next) = line.words.get(wi + 1) {
                            if next.anchor.0 == para && next.anchor.1 <= h.last.1 {
                                paint(row, wp.col + wp.len, next.col, style);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn render_find(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let width = usize::from(area.width).saturating_sub(4).clamp(56, 72);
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
        let inner = self.popup(f, area, &title, hint, width, rows + 2);
        let muted = theme.popup.patch(theme.footer);
        let p = &mut self.find;

        // The label is highlighted like the checklist's row while the query has the focus.
        let selected = theme.popup.patch(theme.selected);
        let query_focus = p.focus == Focus::Query;
        let row = row_rect(inner, 1);
        self.clicks.add(row, Target::Text(row.x + 8));
        let label = if query_focus { selected } else { theme.popup.patch(theme.header) };
        f.render_widget(Paragraph::new(" Find:").style(label), Rect { x: row.x + 1, width: row.width.min(6), ..row });
        let row = Rect { x: row.x + 7, width: row.width.saturating_sub(7), ..row };
        let cursor = p.query.draw(f, row, " ", theme.popup, theme.popup);
        if query_focus {
            f.set_cursor_position(cursor);
        }
        if let Some(msg) = &p.message {
            f.render_widget(Paragraph::new(format!("        {msg}")).style(theme.popup.patch(theme.error)), row_rect(inner, 2));
        }

        let check = |on: bool| if on { "[x]" } else { "[ ]" };
        for (i, &(label, key)) in OPTIONS.iter().enumerate() {
            let on = if i == 0 { p.opts.match_case } else { p.opts.whole_word };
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
        let heading = format!("  Search in: {ticked} of {} ticked   (Alt+A all/none)", p.items.len());
        f.render_widget(Paragraph::new(heading.as_str()).style(muted), row_rect(inner, 6));
        // "Alt+A all/none" can be clicked.
        let (key, row) = (heading.chars().count() - 15, row_rect(inner, 6));
        let width = 14.min(row.width.saturating_sub(key as u16));
        let alt_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT);
        self.clicks.add(Rect { x: row.x + key as u16, width, ..row }, Target::Key(alt_a));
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
                    let name: String = self.chapter_name(s.hits[i].topic).chars().take(text_width / 2).collect();
                    let room = text_width.saturating_sub(name.chars().count() + 3);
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
