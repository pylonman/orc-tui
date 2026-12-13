//! Links while reading: the page numbers in the books' indexes and contents pages, each leading to
//! that page's marker in the text. `r` and `R` select one, and Enter or a click follows it.

use crate::layout::{columns, word_at, Anchor, TextLine};
use crate::orc::books;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use super::{Browser, Status};
use super::find::JUMP_CONTEXT;
use super::mouse::Target;
use super::theme::Theme;

/// A link in the laid-out chapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LinkSpot {
    /// Its target, for `Title::link_target`.
    pub(super) target: u32,
    /// One part per line it's on.
    pub(super) parts: Vec<LinkPart>,
}

/// The part of a link on one line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LinkPart {
    pub(super) line: usize,
    pub(super) col: u16,
    pub(super) width: u16,
}

/// The links in a chapter's lines, in reading order. A link's runs carry on across spaces and a
/// line break until other text comes.
pub(super) fn find_links(lines: &[TextLine]) -> Vec<LinkSpot> {
    let mut out: Vec<LinkSpot> = Vec::new();
    let mut open = None;
    for (n, line) in lines.iter().enumerate() {
        let mut col = 0;
        for run in &line.runs {
            let width = columns(&run.text) as u16;
            match run.link {
                Some(t) if open == Some(t) => {
                    let spot = out.last_mut().expect("the open link");
                    match spot.parts.last_mut() {
                        Some(part) if part.line == n => part.width = col + width - part.col,
                        _ => spot.parts.push(LinkPart { line: n, col, width }),
                    }
                }
                Some(t) => {
                    out.push(LinkSpot { target: t, parts: vec![LinkPart { line: n, col, width }] });
                    open = Some(t);
                }
                None if !run.text.trim().is_empty() => open = None,
                None => {}
            }
            col += width;
        }
    }
    out
}

impl Browser<'_> {
    /// `r` and `R` select the next or previous link; Enter follows the selected link while it's on
    /// screen. Returns false for other keys, and for Enter with no link on screen selected.
    pub(super) fn on_link_key(&mut self, k: &KeyEvent) -> bool {
        let plain = !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match k.code {
            KeyCode::Char('r') if plain => self.step_link(true),
            KeyCode::Char('R') if plain => self.step_link(false),
            KeyCode::Enter => match self.selected_link() {
                Some(i) => self.follow_link(i),
                None => return false,
            },
            _ => return false,
        }
        true
    }

    /// The selected link, if any part of it is on screen.
    pub(super) fn selected_link(&self) -> Option<usize> {
        self.reader.link.filter(|&i| self.link_on_screen(i))
    }

    fn link_on_screen(&self, i: usize) -> bool {
        let top = self.reader.scroll;
        self.reader.links.get(i).is_some_and(|s| s.parts.iter().any(|p| p.line >= top && p.line < top + self.body_height))
    }

    /// Selects the next or previous link, scrolling just enough to show it. With none selected
    /// on screen, starts from the screen: the first link from its top, or the last to its bottom.
    fn step_link(&mut self, forward: bool) {
        let links = &self.reader.links;
        let (top, bottom) = (self.reader.scroll, self.reader.scroll + self.body_height);
        let next = match self.selected_link() {
            Some(i) if forward => Some(i + 1).filter(|&n| n < links.len()),
            Some(i) => i.checked_sub(1),
            None if forward => links.iter().position(|s| s.parts.last().is_some_and(|p| p.line >= top)),
            None => links.iter().rposition(|s| s.parts[0].line < bottom),
        };
        let Some(i) = next else { return };
        let (first, last) = (links[i].parts[0].line, links[i].parts.last().map_or(0, |p| p.line));
        self.reader.link = Some(i);
        let scroll = if first < top {
            first
        } else if last >= bottom {
            (last + 1).saturating_sub(self.body_height).min(first)
        } else {
            return;
        };
        self.reader.scroll_to(scroll.min(self.max_scroll()));
    }

    /// Goes to where link `i` leads, a little below the top of the screen, and marks the word
    /// it lands on until the next key.
    pub(super) fn follow_link(&mut self, i: usize) {
        let Some(spot) = self.reader.links.get(i) else { return };
        let to = match self.title.link_target(spot.target) {
            Ok(to) => to,
            Err(e) => return self.read_failed(e),
        };
        let Some((to, book)) = to.and_then(|to| Some((to, self.book_of(to.topic)?))) else {
            self.status = Some(Status::error("That link doesn't lead anywhere in this title"));
            return;
        };
        let from = self.jump_origin();
        if !self.go_to(&book, to.topic, Anchor::default()) {
            return;
        }
        // A page marker can end its paragraph: the word after it then starts the next one.
        let paragraphs = &self.reader.paragraphs;
        let word = paragraphs.get(to.paragraph).map_or(0, |p| word_at(p, to.offset));
        let past_end = paragraphs.get(to.paragraph).is_some_and(|p| word == word_at(p, usize::MAX));
        let anchor = if past_end && to.paragraph + 1 < paragraphs.len() {
            Anchor::new(to.paragraph + 1, 0)
        } else {
            Anchor::new(to.paragraph, word)
        };
        self.reader.pending_anchor = Some(anchor);
        self.reader.pending_context = JUMP_CONTEXT;
        self.reader.landed = Some(anchor);
        self.record_jump(from);
    }

    /// The book holding `topic`: the open one if it does, else the first in the library that does.
    fn book_of(&self, topic: i32) -> Option<String> {
        let holds = |book: &str| self.title.group(book).is_some_and(|g| (g.first..=g.last).contains(&topic));
        if holds(&self.book.group) {
            return Some(self.book.group.clone());
        }
        books(&self.library.entries).find(|e| holds(&e.group)).map(|e| e.group.clone())
    }

    /// Makes the links on screen clickable, and highlights the selected link and the word a
    /// followed link landed on.
    pub(super) fn draw_links(&self, f: &mut Frame, column: Rect, theme: &Theme) {
        let top = self.reader.scroll;
        let row = |line: usize| (line >= top && line < top + self.body_height).then(|| column.y + (line - top) as u16);
        let paint = |line: usize, col: u16, width: u16| {
            let width = width.min(column.width.saturating_sub(col));
            row(line).map(|y| Rect::new(column.x + col, y, width, 1)).filter(|r| !r.is_empty())
        };
        // Links are in reading order, and an index chapter has 1,700: skip to the first that ends
        // on screen, and stop at the first that starts below it.
        let links = &self.reader.links;
        let first = links.partition_point(|s| s.parts.last().is_some_and(|p| p.line < top));
        for (i, spot) in links.iter().enumerate().skip(first) {
            if spot.parts.first().is_some_and(|p| p.line >= top + self.body_height) {
                break;
            }
            for &LinkPart { line, col, width } in &spot.parts {
                let Some(area) = paint(line, col, width) else { continue };
                self.clicks.add(area, Target::Link(i));
                if self.reader.link == Some(i) {
                    f.buffer_mut().set_style(area, theme.selected);
                }
            }
        }
        let Some(anchor) = self.reader.landed else { return };
        for (n, line) in self.reader.lines.iter().enumerate().skip(top).take(self.body_height) {
            for w in line.words.iter().filter(|w| w.anchor == anchor) {
                if let Some(area) = paint(n, w.col, w.len) {
                    f.buffer_mut().set_style(area, theme.selected);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::layout;
    use crate::orc::{Paragraph, Span, Title};

    fn span(text: &str, link: Option<u32>) -> Span {
        Span { text: text.into(), font: 0, link }
    }

    #[test]
    fn finds_links_and_where_they_are() {
        // An index line: two page numbers, the second followed by a range.
        let index = Paragraph {
            spans: vec![span("Alienation, ", None), span("244", Some(1)), span(", ", None), span("270", Some(2)), span("-96", None)],
            ..Paragraph::default()
        };
        // A link wrapped over two lines, then the same target again after other text.
        let note = Paragraph {
            spans: vec![span("See ", None), span("The Virtue of Selfishness", Some(3)), span(" and ", None), span("again", Some(3))],
            ..Paragraph::default()
        };
        let lines = layout(&Title::empty(), &[index, note], 20, false);
        let spot = |target, parts: &[(usize, u16, u16)]| LinkSpot {
            target,
            parts: parts.iter().map(|&(line, col, width)| LinkPart { line, col, width }).collect(),
        };
        // Lines: 0 "Alienation, 244," 1 "270-96" 2 (blank) 3 "See The Virtue of" 4 "Selfishness and"
        // 5 "again".
        assert_eq!(
            find_links(&lines),
            [spot(1, &[(0, 12, 3)]), spot(2, &[(1, 0, 3)]), spot(3, &[(3, 4, 13), (4, 0, 11)]), spot(3, &[(5, 0, 5)])]
        );
    }

    #[test]
    fn r_and_shift_r_step_through_links() {
        use crate::tui::test_support::browser;
        use crate::tui::View;
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.view = View::Reader;
        b.body_height = 10;
        let index = Paragraph {
            spans: vec![span("See ", None), span("10", Some(1)), span(", ", None), span("20", Some(2))],
            ..Paragraph::default()
        };
        b.reader.lines = layout(&title, &[index], 40, false);
        b.reader.links = find_links(&b.reader.lines);
        assert_eq!(b.reader.links.len(), 2);

        b.on_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert_eq!(b.reader.link, Some(0));
        b.on_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert_eq!(b.reader.link, Some(1));
        b.on_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
        assert_eq!(b.reader.link, Some(0));
        // Tab is jump history now, not links.
        b.on_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(b.reader.link, Some(0));
        assert_eq!(b.status, Some(Status::info("No earlier place")));
    }
}
