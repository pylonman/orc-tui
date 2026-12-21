//! The text of a margin note being written: its pages, each wrapped to the note's width and up to
//! `PAGE_LINES` lines long, and the cursor. Drawing it and the keys that save or close it are in
//! `note_entry`.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthChar;
use super::notes::NOTE_WIDTH;
use super::widgets::types_char;

/// The most lines a page of a note holds. Typing past it moves what doesn't fit to the next page.
pub(super) const PAGE_LINES: usize = 8;

fn columns(c: char) -> usize {
    c.width().unwrap_or(0)
}

/// The lines `text` is drawn on, `width` columns wide, as ranges of its characters. A line break
/// ends a line and is in none of them. Lines break after a space where they can, and the spaces
/// stay at the end of the line, so every character is in a line and the cursor can be anywhere.
/// A word too long for a line is split.
pub(super) fn wrap_ranges(text: &[char], width: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    loop {
        let end = text[start..].iter().position(|&c| c == '\n').map_or(text.len(), |p| start + p);
        let mut s = start;
        loop {
            // As many characters from `s` as fit.
            let (mut fit, mut used) = (s, 0);
            while fit < end && used + columns(text[fit]) <= width {
                used += columns(text[fit]);
                fit += 1;
            }
            if fit == end {
                out.push((s, end));
                break;
            }
            // After the last space in reach; a space just past the edge can end the line too.
            let next = (s + 1..=fit).rev().find(|&i| text[i] == ' ').map_or(fit.max(s + 1), |i| i + 1);
            out.push((s, next));
            s = next;
        }
        if end == text.len() {
            return out;
        }
        start = end + 1;
    }
}

/// A page's lines as drawn, with the spaces at their ends left off.
pub(super) fn page_lines(page: &str) -> Vec<String> {
    let chars: Vec<char> = page.trim_end().chars().collect();
    wrap_ranges(&chars, usize::from(NOTE_WIDTH))
        .into_iter()
        .map(|(s, e)| chars[s..e].iter().collect::<String>().trim_end().to_string())
        .collect()
}

/// The pages as saved: without spaces and line breaks at their ends, and without empty pages.
fn cleaned(pages: impl IntoIterator<Item = String>) -> Vec<String> {
    pages.into_iter().map(|p| p.trim_end().to_string()).filter(|p| !p.trim().is_empty()).collect()
}

pub(super) struct NoteEditor {
    pages: Vec<Vec<char>>,
    /// The page shown.
    page: usize,
    /// Where the cursor is on the page shown, in characters.
    cursor: usize,
    /// The pages when the box opened, as saved, to tell whether anything has changed.
    original: Vec<String>,
}

impl NoteEditor {
    /// A box holding `pages` (none for a new note), at the end of the first page.
    pub(super) fn new(pages: &[String]) -> NoteEditor {
        let mut chars: Vec<Vec<char>> = pages.iter().map(|p| p.chars().collect()).collect();
        if chars.is_empty() {
            chars.push(Vec::new());
        }
        let cursor = chars[0].len();
        NoteEditor { pages: chars, page: 0, cursor, original: cleaned(pages.iter().cloned()) }
    }

    /// Shows page `page` (the last if there are fewer), with the cursor at its end.
    pub(super) fn at_page(mut self, page: usize) -> NoteEditor {
        self.page = page.min(self.pages.len() - 1);
        self.cursor = self.text().len();
        self
    }

    /// Whether the page shown has no text.
    pub(super) fn page_is_empty(&self) -> bool {
        self.text().iter().all(|c| c.is_whitespace())
    }

    /// Deletes the page shown and shows the one after it, or the one before if it was the last.
    /// A note's only page is emptied instead.
    pub(super) fn delete_page(&mut self) {
        if self.pages.len() > 1 {
            self.pages.remove(self.page);
            self.page = self.page.min(self.pages.len() - 1);
        } else {
            self.pages[0].clear();
        }
        self.cursor = self.text().len();
    }

    /// The page shown and how many there are.
    pub(super) fn page(&self) -> (usize, usize) {
        (self.page, self.pages.len())
    }

    /// The note as it would be saved.
    pub(super) fn pages(&self) -> Vec<String> {
        cleaned(self.pages.iter().map(|p| p.iter().collect()))
    }

    pub(super) fn changed(&self) -> bool {
        self.pages() != self.original
    }

    fn text(&self) -> &[char] {
        &self.pages[self.page]
    }

    fn ranges(&self) -> Vec<(usize, usize)> {
        wrap_ranges(self.text(), usize::from(NOTE_WIDTH))
    }

    /// The lines of the page shown.
    pub(super) fn lines(&self) -> Vec<String> {
        self.ranges().into_iter().map(|(s, e)| self.text()[s..e].iter().collect()).collect()
    }

    /// The line the cursor is on: the last that starts at or before it, so at a line that ends
    /// without a line break it's at the start of the next one.
    fn row(&self, ranges: &[(usize, usize)]) -> usize {
        ranges.iter().rposition(|&(s, _)| s <= self.cursor).unwrap_or(0)
    }

    /// Where the cursor is drawn: its line, and its column in the line.
    pub(super) fn cursor_at(&self) -> (usize, usize) {
        let ranges = self.ranges();
        let row = self.row(&ranges);
        (row, self.text()[ranges[row].0..self.cursor].iter().map(|&c| columns(c)).sum())
    }

    /// The last place on line `row` the cursor can be while staying on it.
    fn line_end(ranges: &[(usize, usize)], row: usize) -> usize {
        let (s, e) = ranges[row];
        match ranges.get(row + 1) {
            Some(&(next, _)) if next == e => e.saturating_sub(1).max(s),
            _ => e,
        }
    }

    /// Puts the cursor on line `row`, at column `col` or the nearest place to it.
    fn go_to(&mut self, row: usize, col: usize) {
        let ranges = self.ranges();
        let Some(&(s, _)) = ranges.get(row) else { return };
        let end = Self::line_end(&ranges, row);
        let (mut i, mut used) = (s, 0);
        while i < end && used + columns(self.text()[i]) <= col {
            used += columns(self.text()[i]);
            i += 1;
        }
        self.cursor = i;
    }

    /// A click at column `col` of line `row` of the box.
    pub(super) fn click(&mut self, col: usize, row: usize) {
        let last = self.ranges().len() - 1;
        self.go_to(row.min(last), col);
    }

    fn insert(&mut self, c: char) {
        let at = self.cursor;
        self.pages[self.page].insert(at, c);
        self.cursor += 1;
        self.reflow();
    }

    /// Deletes characters `from` to `to` of the page shown and puts the cursor there.
    fn remove(&mut self, from: usize, to: usize) {
        let to = to.min(self.text().len());
        self.pages[self.page].drain(from..to);
        self.cursor = from;
        // Joining two words can make one too long for its line, and so the page a line longer.
        self.reflow();
    }

    /// Moves the lines past `PAGE_LINES` on each page, from the one shown on, to the top of the
    /// next page, on a line of their own, adding a page after the last if need be. The cursor goes
    /// with its text. Nothing moves back to the page before when text is deleted.
    fn reflow(&mut self) {
        let mut i = self.page;
        while i < self.pages.len() {
            let ranges = wrap_ranges(&self.pages[i], usize::from(NOTE_WIDTH));
            let Some(&(cut, _)) = ranges.get(PAGE_LINES) else { break };
            let mut moved = self.pages[i].split_off(cut);
            if self.pages[i].last() == Some(&'\n') {
                self.pages[i].pop();
            }
            if i == self.page && self.cursor >= cut {
                self.page = i + 1;
                self.cursor -= cut;
            } else if i == self.page {
                self.cursor = self.cursor.min(self.pages[i].len());
            }
            match self.pages.get_mut(i + 1) {
                Some(next) if !next.is_empty() => {
                    moved.push('\n');
                    moved.append(next);
                    *next = moved;
                }
                Some(next) => *next = moved,
                None => self.pages.push(moved),
            }
            i += 1;
        }
    }

    /// Shows the page before, with the cursor at its end.
    fn previous_page(&mut self) {
        if self.page > 0 {
            self.page -= 1;
            self.cursor = self.text().len();
        }
    }

    /// Shows the page after, or adds an empty one after the last unless it's empty itself.
    fn next_page(&mut self) {
        if self.page + 1 == self.pages.len() {
            if self.page_is_empty() {
                return;
            }
            self.pages.push(Vec::new());
        }
        self.page += 1;
        self.cursor = self.text().len();
    }

    /// Where the word before the cursor starts.
    fn word_start(&self) -> usize {
        let t = self.text();
        let mut i = self.cursor;
        while i > 0 && !t[i - 1].is_alphanumeric() {
            i -= 1;
        }
        while i > 0 && t[i - 1].is_alphanumeric() {
            i -= 1;
        }
        i
    }

    /// Where the word after the cursor ends.
    fn word_end(&self) -> usize {
        let t = self.text();
        let mut i = self.cursor;
        while i < t.len() && !t[i].is_alphanumeric() {
            i += 1;
        }
        while i < t.len() && t[i].is_alphanumeric() {
            i += 1;
        }
        i
    }

    /// Applies an editing key, returning false for other keys. Enter starts a new line; ↑/↓ move a
    /// line; PgUp/PgDn (and Alt+↑/↓) turn pages, PgDn on the last page adding one. The keys of the
    /// one-line text boxes work too, on the line the cursor is on: Ctrl+A/E and Home/End go to its
    /// start and end, Ctrl+U/K delete to them, and so on (see `TextInput::edit`).
    pub(super) fn edit(&mut self, k: &KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let ranges = self.ranges();
        let row = self.row(&ranges);
        let (start, end) = (ranges[row].0, Self::line_end(&ranges, row));
        let (cursor, len) = (self.cursor, self.text().len());
        match k.code {
            KeyCode::PageUp => self.previous_page(),
            KeyCode::PageDown => self.next_page(),
            KeyCode::Up if alt => self.previous_page(),
            KeyCode::Down if alt => self.next_page(),
            KeyCode::Up => {
                if row > 0 {
                    self.go_to(row - 1, self.cursor_at().1);
                }
            }
            KeyCode::Down => {
                if row + 1 < ranges.len() {
                    self.go_to(row + 1, self.cursor_at().1);
                }
            }
            KeyCode::Left if ctrl || alt => self.cursor = self.word_start(),
            KeyCode::Right if ctrl || alt => self.cursor = self.word_end(),
            KeyCode::Backspace if ctrl || alt => self.remove(self.word_start(), cursor),
            KeyCode::Char(c) if !types_char(k) && (ctrl != alt) => match (ctrl, c.to_ascii_lowercase()) {
                (true, 'a') => self.cursor = start,
                (true, 'e') => self.cursor = end,
                (true, 'b') => self.cursor = cursor.saturating_sub(1),
                (true, 'f') => self.cursor = (cursor + 1).min(len),
                (true, 'd') => self.remove(cursor, cursor + 1),
                (true, 'h') => self.remove(cursor.saturating_sub(1), cursor),
                (true, 'w') => self.remove(self.word_start(), cursor),
                (true, 'u') => self.remove(start, cursor),
                (true, 'k') => self.remove(cursor, end),
                (false, 'b') => self.cursor = self.word_start(),
                (false, 'f') => self.cursor = self.word_end(),
                (false, 'd') => self.remove(cursor, self.word_end()),
                _ => return false,
            },
            KeyCode::Left => self.cursor = cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (cursor + 1).min(len),
            KeyCode::Home => self.cursor = start,
            KeyCode::End => self.cursor = end,
            KeyCode::Backspace => self.remove(cursor.saturating_sub(1), cursor),
            KeyCode::Delete => self.remove(cursor, cursor + 1),
            KeyCode::Enter => self.insert('\n'),
            KeyCode::Char(c) if types_char(k) => self.insert(c),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(text: &str, width: usize) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        wrap_ranges(&chars, width).into_iter().map(|(s, e)| chars[s..e].iter().collect()).collect()
    }

    fn typed(e: &mut NoteEditor, text: &str) {
        for c in text.chars() {
            let code = if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) };
            assert!(e.edit(&KeyEvent::new(code, KeyModifiers::NONE)));
        }
    }

    fn press(e: &mut NoteEditor, code: KeyCode, modifiers: KeyModifiers) {
        e.edit(&KeyEvent::new(code, modifiers));
    }

    #[test]
    fn lines_break_after_spaces_and_at_line_breaks() {
        assert_eq!(wrap("one two three", 8), ["one two ", "three"]);
        assert_eq!(wrap("one two  three", 8), ["one two  ", "three"], "the spaces stay on the line");
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"], "a long word is split");
        assert_eq!(wrap("a\n\nb\n", 4), ["a", "", "b", ""]);
        assert_eq!(wrap("", 4), [""]);
        // Wide characters take two columns.
        assert_eq!(wrap("日本語の", 5), ["日本", "語の"]);
        assert_eq!(page_lines("one two three four five six seven eight  \n"), ["one two three four five six", "seven eight"]);
    }

    #[test]
    fn typing_past_the_last_line_goes_to_a_new_page() {
        let mut e = NoteEditor::new(&[]);
        typed(&mut e, &"line\n".repeat(7));
        typed(&mut e, "the eighth line goes on and ");
        assert_eq!(e.page(), (0, 1));
        // The word that no longer fits goes to a new page, and the cursor with it.
        typed(&mut e, "on");
        assert_eq!(e.page(), (1, 2));
        assert_eq!(e.lines(), ["on"]);
        assert_eq!(e.cursor_at(), (0, 2));
        assert!(e.pages()[0].ends_with("line\nthe eighth line goes on and"), "{:?}", e.pages());
        // An Enter on a full page starts the next page's text.
        let mut e = NoteEditor::new(&[]);
        typed(&mut e, &"line\n".repeat(7));
        typed(&mut e, "last\n");
        assert_eq!((e.page(), e.cursor_at()), ((1, 2), (0, 0)));
        assert_eq!(e.pages(), ["line\n".repeat(7) + "last"]);
    }

    /// Text pushed off a full page goes on a line of its own at the top of the next one, which
    /// can push more on; deleting doesn't bring it back.
    #[test]
    fn overflow_goes_to_the_top_of_the_next_page() {
        let full = (1..=8).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let mut e = NoteEditor::new(&[full.clone(), full.clone()]);
        // At the start of the first page's last line, a new line pushes "line 8" over.
        e.go_to(7, 0);
        typed(&mut e, "new\n");
        assert_eq!((e.page(), e.cursor_at()), ((1, 3), (0, 0)));
        let pages = e.pages();
        assert!(pages[0].ends_with("line 7\nnew"), "{pages:?}");
        assert!(pages[1].starts_with("line 8\nline 1\n") && pages[1].ends_with("line 7"), "{pages:?}");
        assert_eq!(pages[2], "line 8");
        press(&mut e, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(e.pages()[1], pages[1], "nothing comes back");
    }

    #[test]
    fn moving_between_lines_and_pages() {
        let mut e = NoteEditor::new(&["first line\nsecond".into(), "page two".into()]);
        assert_eq!((e.page(), e.cursor_at()), ((0, 2), (1, 6)));
        press(&mut e, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(e.cursor_at(), (0, 6));
        press(&mut e, KeyCode::End, KeyModifiers::NONE);
        press(&mut e, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(e.cursor_at(), (1, 6), "as near the column as the line allows");
        press(&mut e, KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!((e.page(), e.lines()), ((1, 2), vec!["page two".to_string()]));
        press(&mut e, KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!(e.page(), (2, 3), "PgDn on the last page adds one");
        press(&mut e, KeyCode::Down, KeyModifiers::ALT);
        assert_eq!(e.page(), (2, 3), "but not another after an empty one");
        press(&mut e, KeyCode::Up, KeyModifiers::ALT);
        assert_eq!(e.page(), (1, 3));
        // The empty page isn't saved, and the note hasn't changed.
        assert_eq!(e.pages(), ["first line\nsecond", "page two"]);
        assert!(!e.changed());
        typed(&mut e, "!");
        assert!(e.changed());
    }

    /// At a line that ends without a line break, the cursor is at the start of the next line, and
    /// End stops before the space that ends the line.
    #[test]
    fn the_cursor_on_wrapped_lines() {
        let words = "aaaa bbbb cccc dddd eeee ffff gggg";
        let mut e = NoteEditor::new(&[words.into()]);
        assert_eq!(e.lines(), ["aaaa bbbb cccc dddd eeee ", "ffff gggg"]);
        e.click(3, 0);
        assert_eq!(e.cursor_at(), (0, 3));
        press(&mut e, KeyCode::End, KeyModifiers::NONE);
        assert_eq!(e.cursor_at(), (0, 24));
        press(&mut e, KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(e.cursor_at(), (1, 0));
        // A click past the end of the text goes to its end.
        e.click(20, 5);
        assert_eq!(e.cursor_at(), (1, 9));
        press(&mut e, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!(e.pages(), ["aaaa bbbb cccc dddd eeee"]);
        press(&mut e, KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(e.pages(), ["aaaa bbbb cccc dddd"]);
    }

    /// Deleting the space between two words can make the page a line longer; the line past the
    /// eighth goes to the next page.
    #[test]
    fn deleting_can_push_a_line_to_the_next_page() {
        let words = [("a", 17), ("b", 10), ("c", 10), ("d", 17)].map(|(c, n)| c.repeat(n)).join(" ");
        let mut e = NoteEditor::new(&[format!("{words}\n1\n2\n3\n4\n5\n6")]);
        assert_eq!(e.lines().len(), PAGE_LINES);
        e.cursor = 28;
        press(&mut e, KeyCode::Delete, KeyModifiers::NONE);
        assert_eq!(e.lines().len(), PAGE_LINES);
        assert_eq!((e.page().1, e.cursor), (2, 28));
        assert_eq!(e.pages()[1], "6");
    }
}
