//! The note picker: `M` while reading with notes on screen. It highlights a note to change, or
//! **New note** to write another, and `Del` deletes the highlighted note.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Alignment, Rect};
use ratatui::widgets::Clear;
use super::{Browser, Overlay};
use super::input::{closes, directions};
use super::mouse::{hint_keys, Target};
use super::notes::NOTE_WIDTH;
use super::theme::Theme;
use super::widgets::{fit_hints, put_line, step_round};

/// The picker's last entry, drawn on the bottom row of the margin.
const NEW_NOTE: &str = "New note";

/// The footer's question before deleting the highlighted note.
const DELETE: &str = " Delete this note?  y delete  n keep";

impl Browser<'_> {
    /// The `M` key while reading: with notes on screen, opens the picker on the top one; otherwise
    /// writes a new note.
    pub(super) fn note_key(&mut self) {
        if self.notes_side().is_some() && !self.notes_on_screen().is_empty() {
            self.overlay = Some(Overlay::NotePicker { sel: 0, deleting: None });
        } else {
            self.new_note();
        }
    }

    /// The entries in the picker: the notes on screen, and New note.
    pub(super) fn picker_len(&self) -> usize {
        self.notes_on_screen().len() + 1
    }

    /// Entry `sel` of the picker: a note (in `Browser::notes`), or None for New note.
    fn picked_note(&self, sel: usize) -> Option<usize> {
        self.notes_on_screen().get(sel).map(|b| b.note)
    }

    /// Keys in the picker, besides moving the highlight (`move_by`).
    pub(super) fn on_note_picker_key(&mut self, k: &KeyEvent, sel: usize, deleting: Option<usize>) {
        if let Some(i) = deleting {
            match k.code {
                // Closes the picker, unless the note couldn't be deleted.
                KeyCode::Char('y' | 'Y') => {
                    if self.delete_note(i) {
                        self.overlay = None;
                    }
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => {}
                _ => return,
            }
            if let Some(Overlay::NotePicker { deleting, .. }) = &mut self.overlay {
                *deleting = None;
            }
            return;
        }
        let note = self.picked_note(sel);
        let plain = !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if k.code == KeyCode::Enter || directions(k).right {
            match note {
                Some(i) => self.edit_note(i),
                None => {
                    self.overlay = None;
                    self.new_note();
                }
            }
        } else if plain && matches!(k.code, KeyCode::Char('+' | '=' | '-')) {
            if let Some(i) = note {
                let delta = if k.code == KeyCode::Char('-') { -1 } else { 1 };
                let page = step_round(self.note_page(i), delta, self.notes[i].pages.len());
                self.note_pages.insert(i, page);
            }
        } else if k.code == KeyCode::Delete {
            if let (Some(i), Some(Overlay::NotePicker { deleting, .. })) = (note, &mut self.overlay) {
                *deleting = Some(i);
            }
        } else if closes(k) || (plain && k.code == KeyCode::Char('M')) {
            self.overlay = None;
        }
    }

    /// Draws the picker over the dimmed screen: the highlighted note and its line in the text
    /// `column`, New note on the bottom row of the margin, and the footer's keys or question.
    pub(super) fn render_note_picker(&mut self, f: &mut Frame, column: Rect, footer: Rect, theme: &Theme) {
        let Some(Overlay::NotePicker { sel, deleting }) = self.overlay else { return };
        let Some(x) = self.notes_x(column) else { return };
        let boxes = self.notes_on_screen();
        let sel = sel.min(boxes.len());
        let buf = f.buffer_mut();
        // While the footer asks, only y and n answer: nothing can be clicked but them.
        let asking = deleting.is_some();
        for (k, b) in boxes.iter().enumerate() {
            let lines = self.note_lines(b);
            if let (Some(first), Some(last), false) = (lines.first(), lines.last(), asking) {
                self.clicks
                    .add(Rect::new(x, column.y + first.0, NOTE_WIDTH, last.0 - first.0 + 1).intersection(buf.area), Target::Note(b.note));
            }
            if k != sel {
                continue;
            }
            for (y, text, _) in &lines {
                let row = Rect::new(x, column.y + y, NOTE_WIDTH, 1).intersection(buf.area);
                buf.set_style(row, theme.selected);
                buf.set_stringn(row.x, row.y, text, usize::from(row.width), theme.selected);
            }
            let line = self.line_of(self.notes[b.note].place.anchor);
            if let Some(row) = line.checked_sub(self.reader.scroll).filter(|&r| r < usize::from(column.height)) {
                buf.set_style(Rect::new(column.x, column.y + row as u16, column.width, 1), theme.selected);
            }
        }
        let new_note = Rect::new(x, column.bottom().saturating_sub(1), NOTE_WIDTH, 1).intersection(buf.area);
        f.render_widget(Clear, new_note);
        let style = if sel == boxes.len() { theme.selected } else { theme.footer };
        let buf = f.buffer_mut();
        buf.set_style(new_note, style);
        buf.set_stringn(new_note.x, new_note.y, NEW_NOTE, usize::from(new_note.width), style);
        if !asking {
            self.clicks.add(new_note, Target::NewNote);
        }
        // The footer, over the dimmed one: what went wrong, the question, or the keys.
        let (text, style) = match &self.status {
            Some(status) => (format!(" {}", status.text), if status.error { theme.error } else { theme.footer }),
            None if asking => (DELETE.to_string(), theme.footer),
            None => {
                let keys: Vec<&str> = match boxes.get(sel) {
                    // +/- only for a note with pages to turn.
                    Some(b) if self.notes[b.note].pages.len() > 1 => vec!["↑↓ choose", "Enter edit", "+/- page", "Del delete", "Esc close"],
                    Some(_) => vec!["↑↓ choose", "Enter edit", "Del delete", "Esc close"],
                    None => vec!["↑↓ choose", "Enter new note", "Esc close"],
                };
                (fit_hints(&keys, usize::from(footer.width)), theme.footer)
            }
        };
        f.render_widget(Clear, footer);
        put_line(f.buffer_mut(), footer, &text, style, Alignment::Left);
        if self.status.is_none() {
            self.clicks.add_keys(&hint_keys(&text, "  "), footer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::Place;
    use crate::layout::{Anchor, TextLine};
    use crate::marginalia::{self, Note};
    use crate::orc::Title;
    use crate::tui::View;
    use crate::tui::notes::Side;
    use crate::tui::test_support::browser;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    fn note(line: usize, pages: &[&str]) -> Note {
        Note {
            place: Place { book: "ANTHEM".into(), topic: 1, anchor: Anchor::new(line, 0) },
            excerpt: String::new(),
            pages: pages.iter().map(|p| p.to_string()).collect(),
        }
    }

    /// A browser reading a made-up chapter of 60 lines, line `i` holding paragraph `i`, with notes
    /// on the right beside lines 2 and 12 (two pages), drawn 120 wide: 20 rows of text, the notes
    /// from column 88.
    fn reading(title: &Title) -> Browser<'_> {
        let mut b = browser(title, Vec::new());
        (b.book.group, b.book.label, b.book.chapters) = ("ANTHEM".into(), "Anthem".into(), vec![1]);
        b.view = View::Reader;
        b.reader.lines = (0..60).map(|i| TextLine { anchor: Some(Anchor::new(i, 0)), ..TextLine::default() }).collect();
        b.notes = vec![note(2, &["first"]), note(12, &["second", "its page two"])];
        b.prefs.margin_notes = Side::Right;
        b.prefs.text_width = 1;
        b.status = None;
        draw(&mut b, 120);
        b
    }

    fn draw(b: &mut Browser, width: u16) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(width, 24)).expect("test terminal");
        b.reader.layout = Some(b.prefs.layout_key(b.reader_width(width)));
        term.draw(|f| b.render(f)).expect("draw");
        term.backend().buffer().clone()
    }

    fn text(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>().trim().to_string()
    }

    fn press(b: &mut Browser, code: KeyCode) {
        b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn ctrl(b: &mut Browser, c: char) {
        b.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    }

    fn picked(b: &Browser) -> Option<(usize, bool)> {
        match b.overlay {
            Some(Overlay::NotePicker { sel, deleting }) => Some((sel, deleting.is_some())),
            _ => None,
        }
    }

    fn status<'a>(b: &'a Browser) -> Option<&'a str> {
        b.status.as_ref().map(|s| s.text.as_str())
    }

    #[test]
    fn m_picks_a_note_on_screen_or_new_note() {
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        assert_eq!(picked(&b), Some((0, false)), "the top note");
        let buf = draw(&mut b, 120);
        assert_eq!(text(&buf, 23), "↑↓ choose  Enter edit  Del delete  Esc close", "no pages to turn");
        assert_eq!(text(&buf, b.body_top + 19), "New note");
        press(&mut b, KeyCode::Down);
        assert_eq!(text(&draw(&mut b, 120), 23), "↑↓ choose  Enter edit  +/- page  Del delete  Esc close");
        press(&mut b, KeyCode::Up);
        // Down to New note and no further, back up, and w and s move it too.
        for (code, sel) in [(KeyCode::Down, 1), (KeyCode::Char('s'), 2), (KeyCode::Down, 2), (KeyCode::Up, 1), (KeyCode::Char('w'), 0)] {
            press(&mut b, code);
            assert_eq!(picked(&b), Some((sel, false)), "{code:?}");
        }
        // + turns the highlighted note's pages, not the top one with more than one.
        press(&mut b, KeyCode::Down);
        press(&mut b, KeyCode::Char('+'));
        assert_eq!(b.note_page(1), 1);
        press(&mut b, KeyCode::Esc);
        assert!(b.overlay.is_none());
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::Char('M'));
        assert!(b.overlay.is_none(), "M closes it too");
        // New note writes one, where it fits: past the second note's box.
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::End);
        assert_eq!(text(&draw(&mut b, 120), 23), "↑↓ choose  Enter new note  Esc close");
        press(&mut b, KeyCode::Enter);
        assert!(matches!(&b.overlay, Some(Overlay::Note(_))));
        press(&mut b, KeyCode::Esc);
        // With no notes on screen, M writes a new note straight away.
        b.reader.scroll = 30;
        press(&mut b, KeyCode::Char('M'));
        assert!(matches!(&b.overlay, Some(Overlay::Note(_))));
    }

    #[test]
    fn changing_a_note_and_deleting_a_page() {
        let title = Title::empty();
        let mut b = reading(&title);
        // It opens on the page shown beside the text.
        press(&mut b, KeyCode::Char('+'));
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::Down);
        press(&mut b, KeyCode::Enter);
        let buf = draw(&mut b, 120);
        // Over the note, moved up a row so it doesn't run off the bottom.
        assert_eq!(text(&buf, b.body_top + 11), "its page two");
        assert!(text(&buf, 23).ends_with("PgUp previous page  Ctrl+X delete page"), "{}", text(&buf, 23));
        for c in " too".chars() {
            press(&mut b, KeyCode::Char(c));
        }
        ctrl(&mut b, 's');
        assert_eq!(status(&b), Some("Note saved"));
        assert_eq!(b.notes[1].pages, ["second", "its page two too"]);
        assert_eq!(marginalia::load().unwrap(), b.notes);
        // Ctrl+X asks before deleting a page with text, then the next page shows.
        b.note_pages.clear();
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::Down);
        press(&mut b, KeyCode::Enter);
        ctrl(&mut b, 'x');
        assert_eq!(text(&draw(&mut b, 120), 23), "Delete this page?  y delete  n keep");
        press(&mut b, KeyCode::Char('n'));
        assert!(b.notes[1].pages.len() == 2 && text(&draw(&mut b, 120), 23).starts_with("Ctrl+S save"));
        ctrl(&mut b, 'x');
        press(&mut b, KeyCode::Char('y'));
        assert_eq!(text(&draw(&mut b, 120), b.body_top + 11), "its page two too");
        // Not deleted until it's saved: Esc asks about the change.
        press(&mut b, KeyCode::Esc);
        assert_eq!(text(&draw(&mut b, 120), 23), "Discard changes?  y discard  n keep editing");
        press(&mut b, KeyCode::Char('n'));
        ctrl(&mut b, 's');
        assert_eq!(b.notes[1].pages, ["its page two too"]);
        assert_eq!(marginalia::load().unwrap(), b.notes);
    }

    #[test]
    fn emptying_a_note_asks_to_delete_it() {
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::Enter);
        // A note's only page is emptied.
        ctrl(&mut b, 'x');
        press(&mut b, KeyCode::Char('y'));
        ctrl(&mut b, 's');
        assert_eq!(text(&draw(&mut b, 120), 23), "Delete this note?  y delete  n keep editing");
        press(&mut b, KeyCode::Char('n'));
        assert!(matches!(&b.overlay, Some(Overlay::Note(_))), "back to it");
        ctrl(&mut b, 's');
        press(&mut b, KeyCode::Char('y'));
        assert!(b.overlay.is_none());
        assert_eq!(status(&b), Some("Note deleted"));
        assert_eq!(b.notes, [note(12, &["second", "its page two"])]);
        assert_eq!(marginalia::load().unwrap(), b.notes);
    }

    #[test]
    fn del_in_the_picker_deletes_the_note() {
        let title = Title::empty();
        let mut b = reading(&title);
        // The page shown stays with its note when the one before it goes.
        b.note_pages.insert(1, 1);
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::Delete);
        assert_eq!(picked(&b), Some((0, true)));
        assert_eq!(text(&draw(&mut b, 120), 23), "Delete this note?  y delete  n keep");
        press(&mut b, KeyCode::Down);
        assert_eq!(picked(&b), Some((0, true)), "only y and n answer");
        press(&mut b, KeyCode::Char('n'));
        assert_eq!((picked(&b), b.notes.len()), (Some((0, false)), 2));
        press(&mut b, KeyCode::Delete);
        press(&mut b, KeyCode::Char('y'));
        assert!(b.overlay.is_none());
        assert_eq!(status(&b), Some("Note deleted"));
        assert_eq!(b.notes, [note(12, &["second", "its page two"])]);
        assert_eq!(b.note_page(0), 1);
        assert_eq!(marginalia::load().unwrap(), b.notes);
        // On New note, Del does nothing.
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::End);
        press(&mut b, KeyCode::Delete);
        assert_eq!(picked(&b), Some((1, false)));
    }

    #[test]
    fn clicking_notes() {
        let title = Title::empty();
        let mut b = reading(&title);
        // While reading: a click on a note's text opens it, not on the empty rest of its box.
        b.click(90, b.body_top + 6);
        assert!(b.overlay.is_none());
        b.click(90, b.body_top + 13);
        assert!(matches!(&b.overlay, Some(Overlay::Note(_))));
        press(&mut b, KeyCode::Esc);
        // In the picker: a note, or New note.
        press(&mut b, KeyCode::Char('M'));
        draw(&mut b, 120);
        b.click(90, b.body_top + 2);
        assert!(matches!(&b.overlay, Some(Overlay::Note(_))));
        press(&mut b, KeyCode::Esc);
        press(&mut b, KeyCode::Char('M'));
        draw(&mut b, 120);
        b.click(90, b.body_top + 19);
        assert!(matches!(&b.overlay, Some(Overlay::Note(_))));
    }

    #[test]
    fn the_picker_closes_when_notes_are_hidden_or_off_screen() {
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        draw(&mut b, 115);
        assert!(b.overlay.is_none());
        // Text moved by a resize: asking about a note no longer on screen stops, and with none
        // left on screen the picker closes.
        draw(&mut b, 120);
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::Delete);
        b.reader.scroll = 3;
        draw(&mut b, 120);
        assert_eq!(picked(&b), Some((0, false)));
        b.reader.scroll = 14;
        draw(&mut b, 120);
        assert!(b.overlay.is_none());
        assert_eq!(b.notes.len(), 2);
    }

    #[test]
    fn while_asking_clicks_do_nothing_and_the_wheel_moves_one() {
        use ratatui::crossterm::event::{MouseEvent, MouseEventKind};
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        draw(&mut b, 120);
        let wheel = |b: &mut Browser, kind| b.on_mouse(MouseEvent { kind, column: 90, row: 5, modifiers: KeyModifiers::NONE });
        wheel(&mut b, MouseEventKind::ScrollDown);
        assert_eq!(picked(&b), Some((1, false)), "the second note, not New note");
        wheel(&mut b, MouseEventKind::ScrollUp);
        assert_eq!(picked(&b), Some((0, false)));
        press(&mut b, KeyCode::Delete);
        draw(&mut b, 120);
        for (x, y) in [(90, b.body_top + 2), (90, b.body_top + 12), (90, b.body_top + 19)] {
            b.click(x, y);
            assert_eq!(picked(&b), Some((0, true)), "{x}, {y}");
        }
        wheel(&mut b, MouseEventKind::ScrollDown);
        assert_eq!(picked(&b), Some((0, true)));
    }

    #[test]
    fn the_page_shown_is_one_the_note_still_has() {
        let title = Title::empty();
        let mut b = reading(&title);
        b.note_pages.insert(1, 1);
        b.edit_note(1);
        ctrl(&mut b, 'x');
        press(&mut b, KeyCode::Char('y'));
        ctrl(&mut b, 's');
        assert_eq!(b.notes[1].pages, ["second"]);
        assert_eq!(b.note_pages.get(&1), Some(&0));
    }
}
