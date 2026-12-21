//! Margin notes beside the reader's text: which side they go on, whether there's room, where each
//! note goes, drawing them and turning their pages. The notes file is read by `marginalia`.

use crate::marginalia::{self, Note};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::io;
use super::{Browser, Overlay, View};
use super::mouse::Target;
use super::bookmark_list::library_order;
use super::note_editor::{page_lines, PAGE_LINES};
use super::options::TEXT_WIDTHS;
use super::theme::Theme;
use super::widgets::step_round;

/// Which margin the notes go in, saved as `ui.margin_notes`. Off hides them, and the keys for
/// them do nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Side {
    #[default]
    Off,
    Left,
    Right,
}

impl Side {
    /// In the order the options menu steps through them.
    pub(super) const ALL: [Side; 3] = [Side::Off, Side::Left, Side::Right];

    /// The value in the settings file.
    pub(super) fn key(self) -> &'static str {
        match self {
            Side::Off => "off",
            Side::Left => "left",
            Side::Right => "right",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Side::Off => "Off",
            Side::Left => "Left",
            Side::Right => "Right",
        }
    }
}

/// A note's width whatever the text width, so a page holds the same text at any size.
pub(super) const NOTE_WIDTH: u16 = 28;
/// Columns between the text and the notes.
const GAP: u16 = 4;
/// How far notes move the text sideways: the text and the notes are centred together.
const SHIFT: u16 = (NOTE_WIDTH + GAP) / 2;
/// The rows every note takes, whatever its text: a full page and the page number. Most notes are
/// more than a line or two, and it keeps the margin even.
pub(super) const BOX_ROWS: usize = PAGE_LINES + 1;
/// Blank rows kept between one note's box and the next.
const ROWS_BETWEEN: usize = 1;
/// The fewest rows from the top of one note to the top of the next.
pub(super) const NOTE_PITCH: usize = BOX_ROWS + ROWS_BETWEEN;

/// The window width notes need beside text `text_width` columns wide: the text, the gap, the notes,
/// and the 2 columns the reader keeps at each outer edge (see `Browser::reader_width`).
pub(super) fn window_needed(text_width: usize) -> usize {
    text_width + usize::from(GAP + NOTE_WIDTH) + 4
}

/// The rows a note's text takes: its longest page, and a row for the page number if it has more than
/// one. Notes are spaced by their full box (`BOX_ROWS`); this is what counts as on screen.
fn note_rows(note: &Note) -> usize {
    note.pages.iter().map(|p| page_lines(p).len()).max().unwrap_or(1) + usize::from(note.pages.len() > 1)
}

/// Where a note goes in the open chapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NoteBox {
    /// Index into `Browser::notes`.
    pub(super) note: usize,
    /// Its first row, as a line of the chapter.
    pub(super) top: usize,
    /// The rows its text takes, at most `BOX_ROWS`.
    pub(super) rows: usize,
}

impl NoteBox {
    /// Whether any of its text's rows are on a screen showing `height` lines from line `scroll`.
    fn on_screen(&self, scroll: usize, height: usize) -> bool {
        self.top < scroll + height && self.top + self.rows > scroll
    }
}

impl Browser<'_> {
    /// Writes all the notes to the notes file, in reading order.
    pub(super) fn save_notes(&self) -> io::Result<()> {
        let order = library_order(&self.library.entries);
        let book = |b: &str| (order.get(b).copied().unwrap_or(usize::MAX), self.label_for(b));
        marginalia::save(&self.notes, book, |topic| self.chapter_name(topic))
    }

    /// Reads the notes again if another window has changed the file, before a change to them is
    /// saved. The pages shown and the note being edited stay with their notes. A note being edited
    /// that was changed or deleted in the other window becomes a new one, so saving it keeps both.
    /// Other indexes into `notes` may be out of date.
    pub(super) fn refresh_notes(&mut self) -> io::Result<()> {
        let Some(notes) = marginalia::reload()? else { return Ok(()) };
        let old = std::mem::replace(&mut self.notes, notes);
        let now = |i: usize| self.notes.iter().position(|n| Some(n) == old.get(i));
        self.note_pages = self.note_pages.iter().filter_map(|(&i, &page)| Some((now(i)?, page))).collect();
        if let Some(Overlay::Note(e)) = &mut self.overlay {
            e.editing = e.editing.and_then(now);
        }
        Ok(())
    }

    /// The side notes are shown on, or None when they're off or there's no room for them.
    pub(super) fn notes_side(&self) -> Option<Side> {
        let text = TEXT_WIDTHS[self.prefs.text_width].1?;
        let side = self.prefs.margin_notes;
        (side != Side::Off && usize::from(self.screen_width) >= window_needed(text)).then_some(side)
    }

    /// How far the notes move the text column, and the library and chapter list with it, to the
    /// right (negative: to the left).
    pub(super) fn notes_shift(&self) -> i32 {
        match self.notes_side() {
            Some(Side::Left) => i32::from(SHIFT),
            Some(Side::Right) => -i32::from(SHIFT),
            _ => 0,
        }
    }

    /// Why notes that are on aren't shown, for the footer.
    pub(super) fn notes_hidden_reason(&self) -> Option<String> {
        if self.prefs.margin_notes == Side::Off {
            return None;
        }
        match TEXT_WIDTHS[self.prefs.text_width].1 {
            None => Some("Margin notes don't show at Full text width".into()),
            Some(text) if usize::from(self.screen_width) < window_needed(text) => {
                Some(format!("Margin notes need a window {} columns wide", window_needed(text)))
            }
            Some(_) => None,
        }
    }

    /// The open chapter's notes in reading order, each beside its line, or lower down to keep
    /// `ROWS_BETWEEN` blank rows below the box of the note before it. Worked out for the whole chapter, so
    /// notes keep their places while scrolling.
    pub(super) fn note_boxes(&self) -> Vec<NoteBox> {
        if self.view != View::Reader || self.reader.lines.is_empty() {
            return Vec::new();
        }
        let Some(&topic) = self.book.chapters.get(self.reader.chapter) else { return Vec::new() };
        let mut here: Vec<usize> =
            (0..self.notes.len()).filter(|&i| self.notes[i].place.topic == topic && self.notes[i].place.book == self.book.group).collect();
        here.sort_by_key(|&i| (self.notes[i].place.anchor, i));
        let mut free = 0;
        here.into_iter()
            .map(|i| {
                let top = self.line_of(self.notes[i].place.anchor).max(free);
                let rows = note_rows(&self.notes[i]);
                free = top + NOTE_PITCH;
                NoteBox { note: i, top, rows }
            })
            .collect()
    }

    /// The notes with any of their rows on screen.
    pub(super) fn notes_on_screen(&self) -> Vec<NoteBox> {
        let (scroll, height) = (self.reader.scroll, self.body_height);
        self.note_boxes().into_iter().filter(|b| b.on_screen(scroll, height)).collect()
    }

    /// The page of note `i` being shown.
    pub(super) fn note_page(&self, i: usize) -> usize {
        self.note_pages.get(&i).copied().unwrap_or(0).min(self.notes[i].pages.len().saturating_sub(1))
    }

    /// The column the notes start at beside the text `column`, if they're shown.
    pub(super) fn notes_x(&self, column: Rect) -> Option<u16> {
        Some(match self.notes_side()? {
            Side::Left => column.x.saturating_sub(GAP + NOTE_WIDTH),
            _ => column.right() + GAP,
        })
    }

    /// The rows of note box `b` on screen: the row (from the top of the text), the text, and
    /// whether it's the page number, which goes right under the page shown so it stays with its
    /// note when the page is short.
    pub(super) fn note_lines(&self, b: &NoteBox) -> Vec<(u16, String, bool)> {
        let (scroll, height) = (self.reader.scroll, self.body_height);
        let note = &self.notes[b.note];
        let page = self.note_page(b.note);
        let mut lines: Vec<(String, bool)> = page_lines(&note.pages[page]).into_iter().map(|l| (l, false)).collect();
        if note.pages.len() > 1 {
            lines.push((format!("{}/{}", page + 1, note.pages.len()), true));
        }
        lines
            .into_iter()
            .enumerate()
            .filter(|&(k, _)| b.top + k >= scroll && b.top + k < scroll + height)
            .map(|(k, (text, number))| (u16::try_from(b.top + k - scroll).unwrap_or(u16::MAX), text, number))
            .collect()
    }

    /// Draws the notes on screen in the margin beside the text `column`, if they're shown, each
    /// clickable on the rows its text takes.
    pub(super) fn draw_notes(&self, buf: &mut Buffer, column: Rect, theme: &Theme) {
        let Some(x) = self.notes_x(column) else { return };
        for b in self.notes_on_screen() {
            let lines = self.note_lines(&b);
            for (y, text, number) in &lines {
                buf.set_stringn(x, column.y + y, text, usize::from(NOTE_WIDTH), if *number { theme.page_marker } else { theme.footer });
            }
            if let (Some(first), Some(last)) = (lines.first(), lines.last()) {
                self.clicks
                    .add(Rect::new(x, column.y + first.0, NOTE_WIDTH, last.0 - first.0 + 1).intersection(buf.area), Target::Note(b.note));
            }
        }
    }

    /// Whether a note with more than one page is on screen, for the footer's hint.
    pub(super) fn note_pages_on_screen(&self) -> bool {
        self.notes_side().is_some() && self.notes_on_screen().iter().any(|b| self.notes[b.note].pages.len() > 1)
    }

    /// The +, = and - keys: turns the pages of the top note on screen that has more than one,
    /// going round at the ends.
    pub(super) fn turn_note_page(&mut self, delta: i64) {
        if self.notes_side().is_none() {
            return;
        }
        let Some(b) = self.notes_on_screen().into_iter().find(|b| self.notes[b.note].pages.len() > 1) else { return };
        let page = step_round(self.note_page(b.note), delta, self.notes[b.note].pages.len());
        self.note_pages.insert(b.note, page);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::Place;
    use crate::layout::{Anchor, TextLine};
    use crate::orc::Title;
    use crate::tui::Overlay;
    use crate::tui::options::{options_menu, Opt};
    use crate::tui::test_support::browser;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn note(paragraph: usize, pages: &[&str]) -> Note {
        Note {
            place: Place { book: "ANTHEM".into(), topic: 1, anchor: Anchor::new(paragraph, 0) },
            excerpt: String::new(),
            pages: pages.iter().map(|p| p.to_string()).collect(),
        }
    }

    /// A browser reading a made-up chapter of 60 lines, line `i` holding paragraph `i`, with
    /// notes on the right and the text width Medium (80).
    fn reading(title: &Title, notes: Vec<Note>) -> Browser<'_> {
        let mut b = browser(title, Vec::new());
        (b.book.group, b.book.label, b.book.chapters) = ("ANTHEM".into(), "Anthem".into(), vec![1]);
        b.view = View::Reader;
        b.reader.lines = (0..60).map(|i| TextLine { anchor: Some(Anchor::new(i, 0)), ..TextLine::default() }).collect();
        b.notes = notes;
        b.prefs.margin_notes = Side::Right;
        b.prefs.text_width = 1;
        b.status = None;
        b
    }

    fn draw(b: &mut Browser, width: u16) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(width, 24)).expect("test terminal");
        // The layout is redone when the key differs; keep the made-up lines.
        b.reader.layout = Some(b.prefs.layout_key(b.reader_width(width)));
        term.draw(|f| b.render(f)).expect("draw");
        term.backend().buffer().clone()
    }

    fn text_at(buf: &Buffer, x: u16, y: u16, n: u16) -> String {
        (x..x + n).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_string()
    }

    fn key(b: &mut Browser, c: char) {
        b.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }

    #[test]
    fn notes_need_the_text_width_plus_36_columns() {
        assert_eq!([60, 80, 100].map(window_needed), [96, 116, 136]);
        let title = Title::empty();
        let mut b = reading(&title, Vec::new());
        for (width, shown) in [(115, false), (116, true)] {
            b.screen_width = width;
            assert_eq!(b.notes_side().is_some(), shown, "{width}");
        }
        assert_eq!(b.notes_hidden_reason(), None);
        b.screen_width = 115;
        assert_eq!(b.notes_hidden_reason().as_deref(), Some("Margin notes need a window 116 columns wide"));
        // Full width never has room; Off has nothing to explain.
        b.prefs.text_width = 3;
        b.screen_width = 300;
        assert!(b.notes_side().is_none());
        assert_eq!(b.notes_hidden_reason().as_deref(), Some("Margin notes don't show at Full text width"));
        b.prefs.margin_notes = Side::Off;
        assert_eq!(b.notes_hidden_reason(), None);
    }

    /// The text moves 16 columns away from the notes, and the library and its title with it.
    #[test]
    fn notes_move_the_column_on_every_screen() {
        let title = Title::empty();
        let mut b = reading(&title, vec![note(0, &["A note"])]);
        // 120 wide: the text (80) and notes (28) with the gap (4) take 112, from x 4.
        let buf = draw(&mut b, 120);
        assert_eq!(text_at(&buf, 4 + 84, b.body_top, 28), "A note", "notes on the right, 4 columns after the text");
        b.prefs.margin_notes = Side::Left;
        let buf = draw(&mut b, 120);
        assert_eq!(text_at(&buf, 4, b.body_top, 28), "A note", "notes on the left");
        assert_eq!(b.notes_shift(), 16);
        // The library's rows start a column into the text column, which is centred at 20 without
        // notes, and moved 16 columns with them.
        b.view = View::Library;
        b.library.entries = vec![crate::tui::test_support::folder("F", Vec::new())];
        b.rebuild_rows();
        for (side, x) in [(Side::Off, 20), (Side::Left, 36), (Side::Right, 4)] {
            b.prefs.margin_notes = side;
            let buf = draw(&mut b, 120);
            assert_eq!(text_at(&buf, x + 1, b.body_top, 3), "▾ F", "{side:?}");
            let header = text_at(&buf, 0, 0, 120);
            let start = (header.chars().count() - header.trim_start().chars().count()) as i32;
            let expected = 60 - widgets_title_width() as i32 / 2 + i32::from(x) - 20;
            assert!(start.abs_diff(expected) <= 1, "{side:?}: the title starts at {start}, not {expected}");
        }
        // No room: everything is centred as with notes off.
        b.prefs.margin_notes = Side::Left;
        let buf = draw(&mut b, 111);
        assert_eq!(b.notes_shift(), 0);
        assert_eq!(text_at(&buf, 15 + 1, b.body_top, 3), "▾ F");
    }

    fn widgets_title_width() -> usize {
        crate::tui::widgets::LIBRARY_TITLE.chars().count()
    }

    /// A note goes beside its line, or below the one before it with a blank row between their
    /// boxes, each taking a full box whatever its text.
    #[test]
    fn notes_keep_a_row_apart() {
        let title = Title::empty();
        let long = "one two three four five six seven eight nine ten eleven twelve thirteen";
        let mut b = reading(&title, vec![note(5, &["short", "two\nlines"]), note(2, &["first"]), note(6, &[long]), note(20, &["far"])]);
        b.screen_width = 120;
        let boxes = b.note_boxes();
        let places: Vec<(usize, usize, usize)> = boxes.iter().map(|b| (b.note, b.top, b.rows)).collect();
        // "first" at 2, and each after it a box (9 rows) and a blank row below the one before:
        // the two-page note (2 lines and its page number) pushed from 5 to 12, the long one (3
        // lines wrapped) from 6 to 22, and "far" from 20 to 32.
        assert_eq!(places, [(1, 2, 1), (0, 12, 3), (2, 22, 3), (3, 32, 1)]);
        let buf = draw(&mut b, 120);
        let row = |line: u16| text_at(&buf, 88, b.body_top + line, 28);
        // The page number goes right under the page shown; the rest of the box is empty margin.
        assert_eq!([row(2), row(3), row(12), row(13), row(14)], ["first", "", "short", "1/2", ""]);
        b.reader.scroll = 10;
        let buf = draw(&mut b, 120);
        assert_eq!(text_at(&buf, 88, b.body_top + 12, 28), "one two three four five six");
    }

    #[test]
    fn plus_and_minus_turn_the_top_notes_pages() {
        let title = Title::empty();
        // One page on line 0, three pages from line 10 (and its page number on 11), two from 20.
        let mut b = reading(&title, vec![note(0, &["single"]), note(10, &["one", "two", "three"]), note(20, &["other", "page"])]);
        let page = |b: &mut Browser, line: u16| text_at(&draw(b, 120), 88, b.body_top + line, 28);
        assert_eq!(page(&mut b, 10), "one");
        // The top note has one page, so it's passed over.
        key(&mut b, '+');
        assert_eq!(page(&mut b, 10), "two");
        assert_eq!(page(&mut b, 11), "2/3");
        key(&mut b, '=');
        key(&mut b, '=');
        assert_eq!(page(&mut b, 10), "one", "going round after the last page");
        key(&mut b, '-');
        assert_eq!(page(&mut b, 10), "three");
        b.reader.scroll = 4;
        assert_eq!(page(&mut b, 16), "other", "only one note turns");
        // Scrolled past the note's line, it still turns while its text shows; the empty rest of
        // its box doesn't count.
        b.reader.scroll = 11;
        key(&mut b, '+');
        assert_eq!(page(&mut b, 0), "1/3");
        b.reader.scroll = 12;
        key(&mut b, '+');
        assert_eq!(page(&mut b, 8), "page", "then the next note does");
        // Hidden or off, the keys do nothing.
        draw(&mut b, 111);
        key(&mut b, '+');
        b.prefs.margin_notes = Side::Off;
        draw(&mut b, 120);
        key(&mut b, '+');
        b.prefs.margin_notes = Side::Right;
        assert_eq!(page(&mut b, 8), "page");
    }

    #[test]
    fn the_footer_mentions_pages_only_when_there_are_some() {
        let title = Title::empty();
        let mut b = reading(&title, vec![note(1, &["one"])]);
        let footer = |b: &mut Browser| text_at(&draw(b, 200), 0, 23, 200);
        assert!(!footer(&mut b).contains("+/- note page"));
        b.notes.push(note(3, &["two", "pages"]));
        assert!(footer(&mut b).contains("+/- note page"), "{}", footer(&mut b));
        b.reader.scroll = 30;
        assert!(!footer(&mut b).contains("+/- note page"), "not when it's scrolled off");
    }

    #[test]
    fn options_that_hide_notes_say_why() {
        let title = Title::empty();
        let mut b = reading(&title, Vec::new());
        b.prefs.margin_notes = Side::Off;
        b.view = View::Library;
        draw(&mut b, 100);
        b.overlay = Some(options_menu(Opt::MarginNotes));
        b.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(b.prefs.margin_notes, Side::Left, "chosen even so");
        assert_eq!(b.status.as_ref().map(|s| s.text.as_str()), Some("Margin notes need a window 116 columns wide"));
        assert!(matches!(b.overlay, Some(Overlay::Options { .. })));
        draw(&mut b, 120);
        b.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(b.prefs.margin_notes, Side::Right);
        assert!(b.status.is_none(), "nothing to say when they fit");
        b.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(b.prefs.margin_notes, Side::Off, "going round");
        assert_eq!(crate::settings::Settings::load().get("ui.margin_notes"), Some("off"), "saved");
        // A text width they don't fit beside says so too, with notes on.
        b.prefs.margin_notes = Side::Right;
        b.overlay = Some(options_menu(Opt::TextWidth));
        b.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(b.status.as_ref().map(|s| s.text.as_str()), Some("Margin notes need a window 136 columns wide"));
        b.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(b.status.as_ref().map(|s| s.text.as_str()), Some("Margin notes don't show at Full text width"));
    }
}
