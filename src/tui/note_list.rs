//! The margin notes list (`m`): every book's notes from the library, or one book's from its
//! chapter list or while reading, grouped by book and chapter. Enter goes to a note; Del or r
//! deletes it, after asking in the window's bottom border.

use crate::marginalia::Note;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;
use super::{Browser, Overlay, Status, View};
use super::bookmark_list::place_order;
use super::input::{closes, directions, Directions};
use super::mouse::Target;
use super::notes::Side;
use super::theme::Theme;
use super::tree::{TREE_ITEM_INDENT, TREE_SINGLE_INDENT, Tree, TreeKey, TreeRow};
use super::widgets::{cut_end, follow, row_rect};

/// The (book, chapter) keys of the notes in `order`.
pub(super) fn note_keys<'n>(notes: &'n [Note], order: &[usize]) -> Vec<(&'n str, i32)> {
    order.iter().map(|&i| (notes[i].place.book.as_str(), notes[i].place.topic)).collect()
}

/// A note's first line as written (up to its first line break, past any blank ones), with runs
/// of spaces made one: what the list shows for it, cut to the row's width. Not its first line in
/// the margin, which wraps at the note's width and would leave most of a row empty.
fn first_line(note: &Note) -> String {
    let page = note.pages.first().map_or("", String::as_str);
    page.lines().find(|l| !l.trim().is_empty()).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Browser<'_> {
    /// The notes the list shows (indexes into `notes`), in reading order: every book's, or only
    /// the book whose chapter list or text it was opened from.
    pub(super) fn listed_notes(&self) -> Vec<usize> {
        let mut order = place_order(&self.library.entries, &self.notes.iter().map(|n| &n.place).collect::<Vec<_>>());
        if let Some(book) = &self.note_book {
            order.retain(|&i| self.notes[i].place.book == *book);
        }
        order
    }

    /// The rows the list has, for moving its highlight.
    pub(super) fn note_list_rows(&self) -> usize {
        let order = self.listed_notes();
        self.note_tree.rows(&note_keys(&self.notes, &order)).len()
    }

    /// The `m` key: opens the notes list, like `b` for bookmarks. Does nothing with notes off.
    /// Opened while reading, the top note on screen starts highlighted.
    pub(super) fn open_notes(&mut self) {
        if self.prefs.margin_notes == Side::Off {
            return;
        }
        self.note_book = (self.view != View::Library).then(|| self.book.group.clone());
        let order = self.listed_notes();
        self.note_tree = Tree::default();
        let keys = note_keys(&self.notes, &order);
        self.note_tree.open_single(&keys);
        let on_screen = if self.notes_side().is_some() { self.notes_on_screen() } else { Vec::new() };
        if let Some(i) = on_screen.first().and_then(|b| order.iter().position(|&o| o == b.note)) {
            self.note_tree.reveal(&keys, i);
        }
        self.overlay = Some(Overlay::Notes { deleting: None });
    }

    /// Goes to note `i`, recording the jump so Tab comes back.
    fn open_listed_note(&mut self, i: usize) {
        let Some(p) = self.notes.get(i).map(|n| n.place.clone()) else { return };
        self.overlay = None;
        let from = self.jump_origin();
        if self.go_to(&p.book, p.topic, p.anchor) {
            self.record_jump(from);
        } else if self.read_error.is_none() {
            self.status = Some(Status::error("That note's book or chapter isn't in this title"));
        }
    }

    /// Keys in the notes list, after moving and paging. While it asks before deleting a note
    /// (`deleting`), only y and n answer.
    pub(super) fn on_notes_key(&mut self, k: &KeyEvent, deleting: Option<usize>) {
        if let Some(i) = deleting {
            match k.code {
                KeyCode::Char('y' | 'Y') => {
                    self.delete_note(i);
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => {}
                _ => return,
            }
            self.overlay = Some(Overlay::Notes { deleting: None });
            return;
        }
        let Directions { left, right, .. } = directions(k);
        let order = self.listed_notes();
        let keys = note_keys(&self.notes, &order);
        let enter = k.code == KeyCode::Enter;
        match k.code {
            // Not x, which pages down.
            KeyCode::Delete | KeyCode::Char('r' | 'R') => {
                if let Some(i) = self.note_tree.selected_item(&keys) {
                    self.overlay = Some(Overlay::Notes { deleting: Some(order[i]) });
                }
            }
            KeyCode::Char('m' | 'M') => self.overlay = None,
            _ if left || right || enter => match self.note_tree.on_key(&keys, left, right, enter) {
                TreeKey::Go(i) => self.open_listed_note(order[i]),
                TreeKey::Leave => self.overlay = None,
                TreeKey::Stay => {}
            },
            _ if closes(k) => self.overlay = None,
            _ => {}
        }
    }

    pub(super) fn render_notes(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let Some(Overlay::Notes { deleting }) = self.overlay else { return };
        let width = usize::from(area.width).saturating_sub(4).clamp(40, 80);
        // Owned, as line numbers below need &mut self.
        let order = self.listed_notes();
        let n = order.len();
        let name = match &self.note_book {
            Some(_) => format!("Margin notes in {}", self.book.label),
            None => "Margin notes".to_string(),
        };
        let title = if n == 0 { name } else { format!("{name} ({n})") };
        let owned: Vec<(String, i32)> = order.iter().map(|&i| (self.notes[i].place.book.clone(), self.notes[i].place.topic)).collect();
        let keys: Vec<(&str, i32)> = owned.iter().map(|(b, t)| (b.as_str(), *t)).collect();
        let rows = self.note_tree.rows(&keys);
        let height = if n == 0 { 3 } else { rows.len() };
        let hint = match deleting {
            Some(_) => "Delete this note? · y delete · n keep",
            None if n == 0 => "Esc close",
            None => "→ open · ← close · Enter go · Del/r delete · Esc close",
        };
        let inner = self.popup(f, area, &title, hint, width, height + 2);
        if n == 0 {
            let msg = match self.note_book {
                Some(_) => "  No margin notes in this book yet. Press M while reading to write one.",
                None => "  No margin notes yet. Press M while reading to write one.",
            };
            f.render_widget(Paragraph::new(msg).style(theme.popup.patch(theme.footer)), row_rect(inner, 1));
            return;
        }
        let visible = usize::from(inner.height).max(1);
        let text_width = usize::from(inner.width).saturating_sub(TREE_ITEM_INDENT + 2);
        // Line numbers as the reader would show them at this terminal width.
        let reader_width = self.reader_width(area.width);
        let sel = self.note_tree.sel.min(rows.len().saturating_sub(1));
        let mut top = self.note_tree.top;
        follow(sel, visible, &mut top);
        self.note_tree.sel = sel;
        self.note_tree.top = top;
        for (k, &row) in rows.iter().enumerate().skip(top).take(visible) {
            // While it asks, only y and n answer: the rows can't be clicked.
            if deleting.is_none() {
                self.clicks.add(row_rect(inner, k - top), Target::Row(k));
            }
            let base = if k == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            let Some(i) = row.entry() else {
                let text = self.tree_group_text(&keys, &self.note_tree, row, usize::from(inner.width));
                f.render_widget(Paragraph::new(text).style(base), row_rect(inner, k - top));
                continue;
            };
            let note = &self.notes[order[i]];
            let (place, first) = (note.place.clone(), first_line(note));
            let line = match self.title.topic(place.topic) {
                Some(_) => self.place_line_number(&place, reader_width).map(|n| format!("line {n}")).unwrap_or_default(),
                None => String::new(),
            };
            let room = text_width.saturating_sub(line.width() + 2);
            // A chapter's only note: the chapter's name, then the note's first line.
            let (indent, text) = match row {
                TreeRow::Single(_) => (TREE_SINGLE_INDENT, cut_end(&format!("{} — {first}", self.chapter_name(place.topic)), room)),
                _ => (TREE_ITEM_INDENT, cut_end(&first, room)),
            };
            let pad = (text_width + TREE_ITEM_INDENT - indent).saturating_sub(text.width() + line.width());
            let text = format!("{}{text}{}{line}  ", " ".repeat(indent), " ".repeat(pad));
            f.render_widget(Paragraph::new(text).style(base), row_rect(inner, k - top));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::Place;
    use crate::layout::{Anchor, TextLine};
    use crate::marginalia;
    use crate::orc::{LibraryEntry, Title};
    use crate::tui::test_support::browser;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::crossterm::event::KeyModifiers;

    fn note(book: &str, topic: i32, paragraph: usize, page: &str) -> Note {
        Note {
            place: Place { book: book.into(), topic, anchor: Anchor::new(paragraph, 0) },
            excerpt: String::new(),
            pages: vec![page.into()],
        }
    }

    /// Two books, Anthem's notes in two chapters and Atlas's in one, given out of order, with notes
    /// on the right.
    fn browser_with_notes(title: &Title) -> Browser<'_> {
        let book = |group: &str, label: &str| LibraryEntry {
            id: group.into(),
            kind: 'G',
            group: group.into(),
            label: label.into(),
            children: vec![],
        };
        let mut b = browser(title, vec![book("ANTHEM", "Anthem"), book("ATLAS", "Atlas")]);
        b.notes = vec![
            note("ATLAS", 7, 0, "Delta"),
            note("ANTHEM", 2, 0, "Gamma, a note long enough to wrap onto a second line"),
            note("ANTHEM", 1, 5, "Beta"),
            note("ANTHEM", 1, 0, "Alpha"),
        ];
        b.prefs.margin_notes = Side::Right;
        b.prefs.text_width = 1;
        b.status = None;
        b
    }

    /// Reading Anthem's chapter (topic) 1: 60 lines, line `i` holding paragraph `i`.
    fn reading(b: &mut Browser) {
        (b.book.group, b.book.label, b.book.chapters) = ("ANTHEM".into(), "Anthem".into(), vec![1, 2]);
        b.view = View::Reader;
        b.reader.lines = (0..60).map(|i| TextLine { anchor: Some(Anchor::new(i, 0)), ..TextLine::default() }).collect();
    }

    fn draw(b: &mut Browser) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(120, 24)).expect("test terminal");
        if b.view == View::Reader {
            b.reader.layout = Some(b.prefs.layout_key(b.reader_width(120)));
        }
        term.draw(|f| b.render(f)).expect("draw");
        term.backend().buffer().clone()
    }

    fn screen(buf: &Buffer) -> String {
        (0..buf.area.height).map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    fn press(b: &mut Browser, code: KeyCode) {
        b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// The note highlighted in the list, by its first page.
    fn highlighted(b: &Browser) -> Option<String> {
        let order = b.listed_notes();
        b.note_tree.selected_item(&note_keys(&b.notes, &order)).map(|i| b.notes[order[i]].pages[0].clone())
    }

    #[test]
    fn m_lists_every_books_notes_from_the_library() {
        let title = Title::empty();
        let mut b = browser_with_notes(&title);
        b.prefs.margin_notes = Side::Off;
        press(&mut b, KeyCode::Char('m'));
        assert!(b.overlay.is_none(), "nothing with notes off");
        assert!(!screen(&draw(&mut b)).contains("m notes"));
        b.prefs.margin_notes = Side::Left;
        assert!(screen(&draw(&mut b)).contains("m notes"), "the footer offers it");
        press(&mut b, KeyCode::Char('m'));
        assert!(matches!(b.overlay, Some(Overlay::Notes { deleting: None })));
        // In reading order: by book in library order, then chapter, then place.
        let pages: Vec<&str> = b.listed_notes().iter().map(|&i| b.notes[i].pages[0].as_str()).collect();
        assert_eq!(pages, ["Alpha", "Beta", "Gamma, a note long enough to wrap onto a second line", "Delta"]);
        let shown = screen(&draw(&mut b));
        assert!(shown.contains("Margin notes (4)") && shown.contains("Anthem") && shown.contains("Atlas"), "{shown}");
        // Opening Anthem shows its chapters; a chapter's only note is on its chapter's row, by its
        // first line, as wide as the row allows rather than as the margin wraps it.
        press(&mut b, KeyCode::Right);
        let shown = screen(&draw(&mut b));
        assert!(shown.contains("Topic 2 — Gamma, a note long enough to wrap onto a second line  "), "{shown}");
        press(&mut b, KeyCode::Char('m'));
        assert!(b.overlay.is_none(), "m closes it");
    }

    #[test]
    fn a_row_shows_the_notes_first_line_as_written_cut_to_the_row() {
        let title = Title::empty();
        let mut b = browser_with_notes(&title);
        let gamma = b.listed_notes()[2];
        // Up to the first line break, past blank lines, with runs of spaces made one.
        b.notes[gamma].pages[0] = "\n  Gamma,   first line\nsecond line".into();
        press(&mut b, KeyCode::Char('m'));
        press(&mut b, KeyCode::Right);
        let shown = screen(&draw(&mut b));
        assert!(shown.contains("Topic 2 — Gamma, first line  ") && !shown.contains("second"), "{shown}");
        // Too long for the row: cut, ending in "…".
        b.notes[gamma].pages[0] = format!("Gamma {}", "word ".repeat(30));
        let shown = screen(&draw(&mut b));
        assert!(shown.contains("Topic 2 — Gamma word word") && shown.contains("word…"), "{shown}");
    }

    #[test]
    fn while_reading_it_lists_the_books_notes_from_the_one_on_screen() {
        let title = Title::empty();
        let mut b = browser_with_notes(&title);
        reading(&mut b);
        b.reader.scroll = 3;
        draw(&mut b);
        press(&mut b, KeyCode::Char('m'));
        assert_eq!(b.listed_notes().len(), 3, "only Anthem's");
        assert_eq!(highlighted(&b).as_deref(), Some("Beta"), "the top note on screen");
        assert!(screen(&draw(&mut b)).contains("Margin notes in Anthem (3)"));
        // Del asks in the border; until it's answered the highlight stays put.
        press(&mut b, KeyCode::Delete);
        assert!(screen(&draw(&mut b)).contains("Delete this note? · y delete · n keep"));
        press(&mut b, KeyCode::Down);
        assert_eq!(highlighted(&b).as_deref(), Some("Beta"));
        press(&mut b, KeyCode::Char('n'));
        assert_eq!(b.notes.len(), 4);
        press(&mut b, KeyCode::Char('r'));
        press(&mut b, KeyCode::Char('y'));
        assert_eq!(b.notes.len(), 3);
        assert!(b.notes.iter().all(|n| n.pages[0] != "Beta"));
        // Saved, in reading order.
        let saved: Vec<String> = marginalia::load().unwrap().into_iter().map(|n| n.pages[0].clone()).collect();
        assert_eq!(saved, ["Alpha", "Gamma, a note long enough to wrap onto a second line", "Delta"]);
        assert!(matches!(b.overlay, Some(Overlay::Notes { deleting: None })), "the list stays open");
        assert_eq!(b.status.as_ref().map(|s| s.text.as_str()), Some("Note deleted"));
        assert!(screen(&draw(&mut b)).contains("Margin notes in Anthem (2)"));
    }
}
