//! Writing a margin note (`M` while reading) or changing one: choosing the line a new note belongs
//! to, the box it's written in, deleting a page or the whole note, and saving or discarding it.
//! Only Ctrl+S or Alt+M saves; closing the app any other way loses what was typed.

use crate::bookmarks::Place;
use crate::layout::Anchor;
use crate::marginalia::Note;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Alignment, Position, Rect};
use ratatui::widgets::Clear;
use super::{Browser, Overlay, Status};
use super::input::modified_char;
use super::mouse::{hint_keys, Target};
use super::note_editor::NoteEditor;
use super::notes::{NoteBox, Side, BOX_ROWS, NOTE_PITCH, NOTE_WIDTH};
use super::theme::Theme;
use super::widgets::{ctrl, fit_hints, put_line, types_char};

/// The rows the box takes: a full page and the page number, whatever is in it, so it doesn't
/// grow as you type.
const BOX_HEIGHT: u16 = BOX_ROWS as u16;

/// What the footer asks while a note is open; y does it, n or Esc goes back to the note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Question {
    /// Whether to lose the changes, then close the box (Esc) or quit the app (Ctrl+C).
    Discard { quit: bool },
    /// Whether to delete the page shown (Ctrl+X); it's gone once the note is saved.
    DeletePage,
    /// Whether to delete the note, when one is saved with every page empty.
    DeleteNote,
}

impl Question {
    fn text(self) -> &'static str {
        match self {
            Question::Discard { .. } => " Discard changes?  y discard  n keep editing",
            Question::DeletePage => " Delete this page?  y delete  n keep",
            Question::DeleteNote => " Delete this note?  y delete  n keep editing",
        }
    }
}

/// A note being written or changed.
pub(super) struct NoteEntry {
    /// Where the note goes: the first word of its line.
    anchor: Anchor,
    /// The note being changed (in `Browser::notes`), or None for a new one.
    pub(super) editing: Option<usize>,
    /// Whether the line is chosen. Until then ↑/↓ move it; typing or Enter chooses it. A note
    /// being changed keeps its line.
    chosen: bool,
    editor: NoteEditor,
    asking: Option<Question>,
    /// Where the box was last drawn, for clicks.
    area: Rect,
}

impl Browser<'_> {
    /// Whether line `i` of the chapter has words, so a note can belong to it.
    fn has_words(&self, i: usize) -> bool {
        self.reader.text.lines().get(i).is_some_and(|l| l.anchor.is_some())
    }

    /// Whether a new note fits on line `i`: a line with words, where its box, with a blank row above
    /// and below, doesn't overlap the box of a note already in `boxes`. Then the notes already there
    /// stay where they are.
    fn note_fits(&self, i: usize, boxes: &[NoteBox]) -> bool {
        self.has_words(i) && boxes.iter().all(|b| i + NOTE_PITCH <= b.top || i >= b.top + NOTE_PITCH)
    }

    /// The `M` key while reading: opens the box for a new note, its line the first on screen where
    /// one fits, or else the nearest off screen, counted from the screen's edges. Does nothing with
    /// notes off or no text, and says why if notes are hidden or there's no room in the chapter.
    pub(super) fn new_note(&mut self) {
        if self.prefs.margin_notes == Side::Off || self.reader.text.lines().is_empty() {
            return;
        }
        if let Some(why) = self.notes_hidden_reason() {
            self.status = Some(Status::info(why));
            return;
        }
        let boxes = self.note_boxes();
        let fits = |i: usize| self.note_fits(i, &boxes);
        let (scroll, len) = (self.reader.scroll, self.reader.text.lines().len());
        let bottom = (scroll + self.body_height).min(len);
        let line = (scroll..bottom).find(|&i| fits(i)).or_else(|| {
            let above = (0..scroll).rev().find(|&i| fits(i));
            let below = (bottom..len).find(|&i| fits(i));
            match (above, below) {
                (Some(a), Some(b)) => Some(if scroll - a < b + 1 - bottom { a } else { b }),
                (a, b) => b.or(a),
            }
        });
        let Some(line) = line else {
            self.status = Some(Status::info("No room for another note in this chapter"));
            return;
        };
        let anchor = self.reader.text.lines()[line].anchor.unwrap_or_default();
        let entry = NoteEntry { anchor, editing: None, chosen: false, editor: NoteEditor::new(&[]), asking: None, area: Rect::default() };
        self.overlay = Some(Overlay::Note(Box::new(entry)));
        self.keep_line_on_screen(line);
    }

    /// Opens note `i` to change, on the page shown beside the text.
    pub(super) fn edit_note(&mut self, i: usize) {
        let Some(note) = self.notes.get(i) else { return };
        let editor = NoteEditor::new(&note.pages).at_page(self.note_page(i));
        let entry = NoteEntry { anchor: note.place.anchor, editing: Some(i), chosen: true, editor, asking: None, area: Rect::default() };
        self.overlay = Some(Overlay::Note(Box::new(entry)));
    }

    /// Deletes note `i` and saves the notes file. If the file can't be written the note is kept,
    /// the footer says why, and it returns false. A note changed in another window is kept too, as
    /// its new text hasn't been seen here; the footer says so.
    pub(super) fn delete_note(&mut self, i: usize) -> bool {
        let Some(note) = self.notes.get(i).cloned() else { return true };
        if let Err(err) = self.refresh_notes() {
            self.status = Some(Status::error(format!("Couldn't delete the note: {err}")));
            return false;
        }
        let Some(i) = self.notes.iter().position(|n| *n == note) else {
            self.status = Some(if self.notes.iter().any(|n| n.place == note.place) {
                Status::info("Not deleted: the note was changed in another window")
            } else {
                Status::info("Note deleted")
            });
            return true;
        };
        self.notes.remove(i);
        match self.save_notes() {
            Ok(()) => {
                self.status = Some(Status::info("Note deleted"));
                // The pages shown stay with their notes, which have moved up one.
                self.note_pages =
                    self.note_pages.drain().filter(|&(k, _)| k != i).map(|(k, v)| (if k > i { k - 1 } else { k }, v)).collect();
                true
            }
            Err(err) => {
                self.notes.insert(i, note);
                self.status = Some(Status::error(format!("Couldn't delete the note: {err}")));
                false
            }
        }
    }

    /// Scrolls just enough for line `line` to be on screen.
    fn keep_line_on_screen(&mut self, line: usize) {
        let (scroll, height) = (self.reader.scroll, self.body_height);
        if line < scroll {
            self.reader.scroll_to(line);
        } else if line >= scroll + height {
            self.reader.scroll_to(line + 1 - height);
        }
    }

    /// Scrolls the note's line back on screen if a resize moved it off.
    pub(super) fn keep_note_on_screen(&mut self) {
        if let Some(Overlay::Note(e)) = &self.overlay {
            self.keep_line_on_screen(self.line_of(e.anchor));
        }
    }

    /// Moves the note's line to the next or previous line where a new note fits.
    fn move_note_line(&mut self, down: bool) {
        let Some(Overlay::Note(e)) = &self.overlay else { return };
        let line = self.line_of(e.anchor);
        let boxes = self.note_boxes();
        let next = if down {
            (line + 1..self.reader.text.lines().len()).find(|&i| self.note_fits(i, &boxes))
        } else {
            (0..line).rev().find(|&i| self.note_fits(i, &boxes))
        };
        let Some(next) = next else { return };
        let anchor = self.reader.text.lines()[next].anchor.unwrap_or_default();
        if let Some(Overlay::Note(e)) = &mut self.overlay {
            e.anchor = anchor;
        }
        self.keep_line_on_screen(next);
    }

    /// Keys while a note is being written; every key comes here, Ctrl+C too. Returns true to quit.
    pub(super) fn on_note_key(&mut self, k: KeyEvent) -> bool {
        let Some(Overlay::Note(e)) = &mut self.overlay else { return false };
        let ctrl = ctrl(&k);
        let quit = ctrl && matches!(k.code, KeyCode::Char('c' | 'C'));
        if let Some(question) = e.asking {
            if modified_char(&k) {
                return false;
            }
            match (k.code, question) {
                (KeyCode::Char('y' | 'Y'), Question::Discard { quit: true }) => {
                    self.save_place();
                    return true;
                }
                (KeyCode::Char('y' | 'Y'), Question::Discard { quit: false }) => self.overlay = None,
                (KeyCode::Char('y' | 'Y'), Question::DeletePage) => {
                    e.editor.delete_page();
                    e.asking = None;
                }
                (KeyCode::Char('y' | 'Y'), Question::DeleteNote) => {
                    if e.editing.is_some_and(|i| self.delete_note(i)) {
                        self.overlay = None;
                    } else if let Some(Overlay::Note(e)) = &mut self.overlay {
                        // Still open if it couldn't be deleted.
                        e.asking = None;
                    }
                }
                (KeyCode::Char('n' | 'N') | KeyCode::Esc, _) => e.asking = None,
                _ => {}
            }
            return false;
        }
        if quit || k.code == KeyCode::Esc {
            if e.editor.changed() {
                e.asking = Some(Question::Discard { quit });
                return false;
            }
            if quit {
                self.save_place();
                return true;
            }
            self.overlay = None;
            return false;
        }
        let save = (ctrl && matches!(k.code, KeyCode::Char('s' | 'S')))
            || (k.modifiers.contains(KeyModifiers::ALT) && !ctrl && matches!(k.code, KeyCode::Char('m' | 'M')));
        if save {
            self.save_note();
            return false;
        }
        if !e.chosen {
            match k.code {
                KeyCode::Up | KeyCode::Down => {
                    self.move_note_line(k.code == KeyCode::Down);
                    return false;
                }
                // Enter only chooses the line; typing chooses it and then types. Other keys do
                // nothing yet, so a stray one doesn't settle the line.
                KeyCode::Enter => {
                    e.chosen = true;
                    return false;
                }
                KeyCode::Char(_) if types_char(&k) => e.chosen = true,
                _ => return false,
            }
        }
        // Ctrl+X deletes the page shown, asking first if it has text.
        if ctrl && matches!(k.code, KeyCode::Char('x' | 'X')) {
            if e.editor.page_is_empty() {
                e.editor.delete_page();
            } else {
                e.asking = Some(Question::DeletePage);
            }
            return false;
        }
        e.editor.edit(&k);
        false
    }

    /// Saves the note and closes the box; empty pages are dropped. An empty new note just closes,
    /// and emptying a note asks whether to delete it. If it can't be saved, the box stays open and
    /// the footer says why.
    fn save_note(&mut self) {
        let Some(Overlay::Note(e)) = &mut self.overlay else { return };
        let (pages, anchor, was_editing) = (e.editor.pages(), e.anchor, e.editing.is_some());
        if was_editing && pages.is_empty() {
            e.asking = Some(Question::DeleteNote);
            return;
        }
        if pages.is_empty() || (was_editing && !e.editor.changed()) {
            self.overlay = None;
            return;
        }
        if let Err(err) = self.refresh_notes() {
            self.status = Some(Status::error(format!("Couldn't save the note: {err}")));
            return;
        }
        let Some(Overlay::Note(e)) = &self.overlay else { return };
        if let Some(i) = e.editing {
            let old = std::mem::replace(&mut self.notes[i].pages, pages);
            match self.save_notes() {
                Ok(()) => {
                    self.overlay = None;
                    self.status = Some(Status::info("Note saved"));
                    // Beside the text, the page shown is one it still has.
                    let last = self.notes[i].pages.len() - 1;
                    if let Some(page) = self.note_pages.get_mut(&i) {
                        *page = (*page).min(last);
                    }
                }
                Err(err) => {
                    self.notes[i].pages = old;
                    self.status = Some(Status::error(format!("Couldn't save the note: {err}")));
                }
            }
            return;
        }
        let Some(&topic) = self.book.chapters.get(self.reader.chapter) else { return };
        let place = Place { book: self.book.group.clone(), topic, anchor };
        self.notes.push(Note { place, excerpt: self.excerpt_at(self.line_of(anchor)), pages });
        match self.save_notes() {
            Ok(()) => {
                self.overlay = None;
                self.status = Some(Status::info(if was_editing {
                    "Saved as a new note: the old one was changed or deleted in another window"
                } else {
                    "Note saved"
                }));
            }
            Err(err) => {
                self.notes.pop();
                self.status = Some(Status::error(format!("Couldn't save the note: {err}")));
            }
        }
    }

    /// A click on the box: puts the cursor there, choosing the line if it wasn't yet.
    pub(super) fn click_note(&mut self, x: u16, y: u16) {
        if let Some(Overlay::Note(e)) = &mut self.overlay {
            if e.asking.is_none() {
                e.chosen = true;
                e.editor.click(usize::from(x.saturating_sub(e.area.x)), usize::from(y.saturating_sub(e.area.y)));
            }
        }
    }

    /// Draws the note being written over the dimmed screen: its line highlighted in the text
    /// `column`, the box in the margin beside it, and the footer's keys or question.
    pub(super) fn render_note(&mut self, f: &mut Frame, area: Rect, column: Rect, footer: Rect, theme: &Theme) {
        let Some(Overlay::Note(e)) = &self.overlay else { return };
        let (anchor, chosen, asking, editing) = (e.anchor, e.chosen, e.asking, e.editing);
        let line = self.line_of(anchor);
        let height = u16::try_from(self.body_height).unwrap_or(u16::MAX);
        let on_screen =
            |line: usize| u16::try_from(line.saturating_sub(self.reader.scroll)).unwrap_or(u16::MAX).min(height.saturating_sub(1));
        let row = on_screen(line);
        // A note being changed is opened over itself, which may be lower than its line.
        let box_row = editing.and_then(|i| self.note_boxes().into_iter().find(|b| b.note == i)).map_or(row, |b| on_screen(b.top));
        let buf = f.buffer_mut();
        for x in column.left()..column.right() {
            buf[(x, column.y + row)].set_style(theme.selected);
        }
        // In the margin; with no room for it (the window has narrowed), over the edge of the text.
        let side = self.notes_side().unwrap_or(self.prefs.margin_notes);
        let x = match side {
            Side::Left => i32::from(column.x) - i32::from(NOTE_WIDTH) - 4,
            _ => i32::from(column.right()) + 4,
        };
        let x = x.clamp(1, (i32::from(area.width) - i32::from(NOTE_WIDTH) - 1).max(1));
        let top = box_row.min(height.saturating_sub(BOX_HEIGHT));
        let rect = Rect::new(u16::try_from(x).unwrap_or(0), column.y + top, NOTE_WIDTH, BOX_HEIGHT.min(height)).intersection(area);
        f.render_widget(Clear, rect);
        let buf = f.buffer_mut();
        buf.set_style(rect, theme.popup);
        let Some(Overlay::Note(e)) = &mut self.overlay else { return };
        e.area = rect;
        for (k, text) in e.editor.lines().iter().enumerate().take(usize::from(rect.height)) {
            buf.set_stringn(rect.x, rect.y + k as u16, text, usize::from(NOTE_WIDTH), theme.popup);
        }
        let (page, pages) = e.editor.page();
        if pages > 1 {
            let number = format!("{}/{}", page + 1, pages);
            buf.set_stringn(rect.x, rect.bottom().saturating_sub(1), &number, usize::from(NOTE_WIDTH), theme.popup.patch(theme.footer));
        }
        // After a line that fills the box the cursor would be just outside it; it stays inside.
        let (cur_row, cur_col) = e.editor.cursor_at();
        let cursor = Position::new(
            (rect.x + u16::try_from(cur_col).unwrap_or(u16::MAX).min(NOTE_WIDTH - 1)).min(rect.right().saturating_sub(1)),
            (rect.y + u16::try_from(cur_row).unwrap_or(u16::MAX).min(rect.height)).min(rect.bottom().saturating_sub(1)),
        );
        let on_last_page = page + 1 == pages;
        let deletable = pages > 1 || !e.editor.page_is_empty();
        self.clicks.add(rect, Target::Text);
        // The cursor shows only while typing, not while choosing the line or answering.
        if chosen && asking.is_none() {
            f.set_cursor_position(cursor);
        }
        // The footer, over the dimmed one: what went wrong, the question, or the keys.
        let (text, style) = match (&self.status, asking) {
            (Some(status), _) => (format!(" {}", status.text), if status.error { theme.error } else { theme.footer }),
            (None, Some(question)) => (question.text().to_string(), theme.footer),
            (None, None) => {
                let keys: Vec<&str> = if !chosen {
                    vec!["↑↓ move the line", "Enter start writing", "Esc cancel"]
                } else {
                    let next = if on_last_page { "PgDn new page" } else { "PgDn next page" };
                    let mut keys = vec!["Ctrl+S save", "Esc cancel", next];
                    if page > 0 {
                        keys.push("PgUp previous page");
                    }
                    if deletable {
                        keys.push("Ctrl+X delete page");
                    }
                    keys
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
    use crate::layout::LaidOutChapter;
    use crate::orc::Title;
    use crate::settings::config_dir;
    use crate::tui::View;
    use crate::tui::test_support::browser;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    /// A browser reading a made-up chapter of 60 lines, line `i` holding paragraph `i` except for
    /// blank lines 3 and 4, with notes on the right and the text width Medium, drawn 120 wide.
    fn reading(title: &Title) -> Browser<'_> {
        let mut b = browser(title, Vec::new());
        (b.book.group, b.book.label, b.book.chapters) = ("ANTHEM".into(), "Anthem".into(), vec![1]);
        b.view = View::Reader;
        b.reader.text = LaidOutChapter::of_places((0..60).map(|i| (i != 3 && i != 4).then(|| Anchor::new(i, 0))));
        b.prefs.margin_notes = Side::Right;
        b.prefs.text_width = 1;
        b.status = None;
        draw(&mut b);
        b
    }

    fn draw(b: &mut Browser) -> Buffer {
        draw_at(b, 120, 24).backend().buffer().clone()
    }

    fn draw_at(b: &mut Browser, width: u16, height: u16) -> Terminal<TestBackend> {
        let mut term = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        b.reader.text.set_key(b.prefs.layout_key(b.reader_width(width)));
        term.draw(|f| b.render(f)).expect("draw");
        term
    }

    /// Where the cursor is drawn, if it shows.
    fn cursor(b: &mut Browser) -> Option<Position> {
        let term = draw_at(b, 120, 24);
        term.backend().cursor_visible().then(|| term.backend().cursor_position())
    }

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    fn press(b: &mut Browser, code: KeyCode) -> bool {
        b.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn press_with(b: &mut Browser, code: KeyCode, modifiers: KeyModifiers) -> bool {
        b.on_key(KeyEvent::new(code, modifiers))
    }

    fn type_text(b: &mut Browser, text: &str) {
        for c in text.chars() {
            press(b, if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) });
        }
    }

    fn entry<'a>(b: &'a Browser) -> &'a NoteEntry {
        match &b.overlay {
            Some(Overlay::Note(e)) => e,
            _ => panic!("no note being written"),
        }
    }

    #[test]
    fn m_writes_a_note_on_the_line_chosen() {
        let title = Title::empty();
        let mut b = reading(&title);
        b.reader.scroll = 3;
        press(&mut b, KeyCode::Char('M'));
        // The first line on screen with words, past the blank ones.
        assert_eq!(entry(&b).anchor, Anchor::new(5, 0));
        press(&mut b, KeyCode::Up);
        assert_eq!(entry(&b).anchor, Anchor::new(2, 0), "over the blank lines, scrolling");
        assert_eq!(b.reader.scroll, 2);
        press(&mut b, KeyCode::Down);
        press(&mut b, KeyCode::Down);
        assert_eq!(entry(&b).anchor, Anchor::new(6, 0));
        // w and s are typed, Enter only chooses the line, and the arrows then move the cursor.
        type_text(&mut b, "was\n");
        press(&mut b, KeyCode::Up);
        assert_eq!(entry(&b).anchor, Anchor::new(6, 0));
        assert_eq!(entry(&b).editor.pages(), ["was"]);
        let buf = draw(&mut b);
        assert_eq!(row(&buf, b.body_top + 6 - 2)[88..].trim_end(), "was", "beside its line");
        assert_eq!(row(&buf, 23).trim_end(), " Ctrl+S save  Esc cancel  PgDn new page  Ctrl+X delete page", "the reader's keys are gone");
        press_with(&mut b, KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert!(b.overlay.is_none());
        assert_eq!(b.status.as_ref().map(|s| s.text.as_str()), Some("Note saved"));
        assert_eq!(b.notes.len(), 1);
        assert_eq!((b.notes[0].place.anchor, b.notes[0].pages.clone()), (Anchor::new(6, 0), vec!["was".to_string()]));
        // Saved to the file, and shown beside its line.
        assert_eq!(crate::marginalia::load().unwrap(), b.notes);
        let buf = draw(&mut b);
        assert_eq!(row(&buf, b.body_top + 6 - 2)[88..].trim_end(), "was");
    }

    #[test]
    fn the_cursor_shows_only_while_typing_and_stays_in_the_box() {
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        assert_eq!(cursor(&mut b), None, "not while choosing the line");
        // Keys that don't type leave the line still to be chosen.
        for code in [KeyCode::Left, KeyCode::Tab, KeyCode::Home, KeyCode::Backspace, KeyCode::PageDown] {
            press(&mut b, code);
        }
        press_with(&mut b, KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert!(!entry(&b).chosen);
        press(&mut b, KeyCode::Down);
        assert_eq!(entry(&b).anchor, Anchor::new(1, 0), "the arrows still move the line");
        // A line that fills the box: the cursor stays on its last column.
        type_text(&mut b, &"x".repeat(usize::from(NOTE_WIDTH)));
        let shown = cursor(&mut b);
        let area = entry(&b).area;
        assert_eq!(shown, Some(Position::new(area.right() - 1, area.y)));
        press(&mut b, KeyCode::Esc);
        assert_eq!(cursor(&mut b), None, "not while asking");
    }

    #[test]
    fn a_resize_keeps_the_notes_line_on_screen() {
        let title = Title::empty();
        let mut b = reading(&title);
        // A tall window, the note on line 25, then shrunk to the smallest height.
        draw_at(&mut b, 120, 40);
        press(&mut b, KeyCode::Char('M'));
        for _ in 0..23 {
            press(&mut b, KeyCode::Down);
        }
        assert_eq!(entry(&b).anchor, Anchor::new(25, 0));
        assert_eq!(b.reader.scroll, 0);
        draw_at(&mut b, 120, 24);
        let (scroll, height) = (b.reader.scroll, b.body_height);
        assert!(height < 25, "the window has to shrink past the line");
        assert!(scroll > 0 && (scroll..scroll + height).contains(&25), "line 25 in {scroll}..{}", scroll + height);
    }

    /// A saved one-line note on line `i`.
    fn saved(i: usize) -> Note {
        Note {
            place: Place { book: "ANTHEM".into(), topic: 1, anchor: Anchor::new(i, 0) },
            excerpt: String::new(),
            pages: vec!["n".into()],
        }
    }

    #[test]
    fn a_new_note_goes_only_where_its_box_fits() {
        // With notes on screen M opens the picker, whose New note does this.
        let title = Title::empty();
        let mut b = reading(&title);
        assert_eq!(b.body_height, 20);
        // Each note takes 9 rows and a blank one: with notes on 10 and 30, a new one fits on 0
        // (just above the first), 20 (between them) or from 40 on.
        b.notes = vec![saved(10), saved(30)];
        b.new_note();
        assert_eq!(entry(&b).anchor, Anchor::new(0, 0));
        let mut lines = Vec::new();
        for code in [KeyCode::Down, KeyCode::Down, KeyCode::Down, KeyCode::Up, KeyCode::Up] {
            press(&mut b, code);
            lines.push(entry(&b).anchor.paragraph);
        }
        assert_eq!(lines, [20, 40, 41, 40, 20]);
        press(&mut b, KeyCode::Esc);
        // None fits on screen (25 to 44): the nearest off it, counted from its edges, so 55 (11
        // below the bottom) rather than 5 (20 above the top).
        b.notes = [15, 25, 35, 45].map(saved).to_vec();
        b.reader.scroll = 25;
        b.new_note();
        assert_eq!(entry(&b).anchor, Anchor::new(55, 0));
        assert_eq!(b.reader.scroll, 36, "scrolled to it");
        press(&mut b, KeyCode::Esc);
        // No room anywhere in the chapter.
        b.notes = [0, 10, 20, 30, 40, 50].map(saved).to_vec();
        b.new_note();
        assert!(b.overlay.is_none());
        assert_eq!(b.status.as_ref().map(|s| s.text.as_str()), Some("No room for another note in this chapter"));
    }

    #[test]
    fn alt_m_saves_and_an_empty_note_just_closes() {
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::Enter);
        press_with(&mut b, KeyCode::Char('m'), KeyModifiers::ALT);
        assert!(b.overlay.is_none() && b.notes.is_empty() && b.status.is_none());
        press(&mut b, KeyCode::Char('M'));
        type_text(&mut b, "Mm");
        press_with(&mut b, KeyCode::Char('m'), KeyModifiers::ALT);
        assert_eq!(b.notes.len(), 1);
        assert_eq!(b.notes[0].pages, ["Mm"], "m and M are typed");
    }

    #[test]
    fn esc_asks_before_discarding_changes() {
        let title = Title::empty();
        let mut b = reading(&title);
        // Nothing typed: Esc just closes.
        press(&mut b, KeyCode::Char('M'));
        press(&mut b, KeyCode::Esc);
        assert!(b.overlay.is_none());
        press(&mut b, KeyCode::Char('M'));
        type_text(&mut b, "draft");
        press(&mut b, KeyCode::Esc);
        assert_eq!(entry(&b).asking, Some(Question::Discard { quit: false }));
        assert!(row(&draw(&mut b), 23).contains("Discard changes?  y discard  n keep editing"));
        // n, or Esc, goes back to writing; other keys wait for an answer.
        press(&mut b, KeyCode::Char('x'));
        press(&mut b, KeyCode::Char('n'));
        assert_eq!(entry(&b).asking, None);
        assert_eq!(entry(&b).editor.pages(), ["draft"]);
        press(&mut b, KeyCode::Esc);
        press(&mut b, KeyCode::Esc);
        assert_eq!(entry(&b).asking, None);
        // Asked again, y discards.
        press(&mut b, KeyCode::Esc);
        press(&mut b, KeyCode::Char('y'));
        assert!(b.overlay.is_none() && b.notes.is_empty());
    }

    #[test]
    fn ctrl_c_quits_without_saving_the_note() {
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        assert!(press_with(&mut b, KeyCode::Char('c'), KeyModifiers::CONTROL), "nothing typed: quits");
        b.overlay = None;
        press(&mut b, KeyCode::Char('M'));
        type_text(&mut b, "draft");
        assert!(!press_with(&mut b, KeyCode::Char('c'), KeyModifiers::CONTROL), "asks first");
        assert_eq!(entry(&b).asking, Some(Question::Discard { quit: true }));
        assert!(!press(&mut b, KeyCode::Char('n')));
        press_with(&mut b, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(press(&mut b, KeyCode::Char('y')), "yes quits");
        assert!(b.notes.is_empty() && crate::marginalia::load().unwrap().is_empty(), "and nothing was saved");
        assert_eq!(crate::settings::Settings::load().get("last_place.book"), Some("ANTHEM"), "but the place was");
    }

    #[test]
    fn a_note_that_cant_be_saved_stays_open() {
        let title = Title::empty();
        let mut b = reading(&title);
        // A folder where the file should be can't be replaced.
        let path = config_dir().expect("config folder").join("marginalia.toml");
        std::fs::create_dir_all(&path).expect("folder");
        press(&mut b, KeyCode::Char('M'));
        type_text(&mut b, "kept");
        press_with(&mut b, KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(entry(&b).editor.pages(), ["kept"]);
        assert!(b.notes.is_empty());
        assert!(b.status.as_ref().is_some_and(|s| s.error && s.text.starts_with("Couldn't save the note")));
        assert!(row(&draw(&mut b), 23).contains("Couldn't save the note"));
    }

    /// A notes file that couldn't be read isn't replaced: saving keeps the note open, and says why.
    #[test]
    fn a_notes_file_that_couldnt_be_read_is_left_alone() {
        let path = config_dir().expect("config folder").join("marginalia.toml");
        std::fs::create_dir_all(path.parent().expect("config folder")).expect("folder");
        std::fs::write(&path, b"[[note]]\npages = [\"caf\xe9\"]\n").expect("write");
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        type_text(&mut b, "kept");
        press_with(&mut b, KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(entry(&b).editor.pages(), ["kept"]);
        assert!(b.notes.is_empty());
        let status = b.status.as_ref().expect("a message");
        assert_eq!(status.text, "Couldn't save the note: marginalia.toml couldn't be read when ORC-TUI started, so it isn't replaced");
        assert_eq!(std::fs::read(&path).expect("read"), b"[[note]]\npages = [\"caf\xe9\"]\n");
    }

    /// What another window saves, given its notes.
    fn other_window_saves(notes: &[Note]) {
        let title = Title::empty();
        let mut other = browser(&title, Vec::new());
        other.notes = notes.to_vec();
        other.save_notes().expect("saves");
    }

    /// Makes the notes file differ from what `b` last saw, as another process would: the record of
    /// what was seen is shared by the test's windows.
    fn other_process_saves(b: &Browser, notes: &[Note]) {
        let path = crate::marginalia::path().expect("config folder");
        let before = std::fs::read(&path).unwrap_or_default();
        other_window_saves(notes);
        let after = std::fs::read(&path).expect("read");
        std::fs::write(&path, before).expect("write");
        crate::marginalia::load().expect("loads");
        std::fs::write(&path, after).expect("write");
        assert_ne!(b.notes, notes);
    }

    fn paged(line: usize, pages: &[&str]) -> Note {
        let place = Place { book: "ANTHEM".into(), topic: 1, anchor: Anchor::new(line, 0) };
        Note { place, excerpt: String::new(), pages: pages.iter().map(|p| p.to_string()).collect() }
    }

    fn message<'a>(b: &'a Browser) -> &'a str {
        b.status.as_ref().map_or("", |s| s.text.as_str())
    }

    /// Editing, adding and deleting notes keeps what another window saved meanwhile.
    #[test]
    fn changes_from_another_window_are_kept() {
        let title = Title::empty();
        let mut b = reading(&title);
        let (mine, theirs) = (paged(30, &["mine", "two"]), paged(5, &["theirs"]));
        b.notes = vec![mine.clone()];
        b.save_notes().expect("saves");
        b.note_pages.insert(0, 1);
        b.edit_note(0);
        type_text(&mut b, "!");
        other_process_saves(&b, &[theirs.clone(), mine]);
        press_with(&mut b, KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(message(&b), "Note saved");
        assert_eq!(b.notes[0], theirs);
        assert_eq!(b.notes.len(), 2);
        assert!(b.notes[1].pages.concat().contains('!'), "{:?}", b.notes);
        assert_eq!(b.note_pages.get(&1), Some(&1), "the page shown stays with its note");
        assert_eq!(crate::marginalia::load().expect("loads"), b.notes);
        // Deleting one leaves the note the other window added.
        let edited = b.notes[1].clone();
        let added = paged(50, &["added"]);
        other_process_saves(&b, &[theirs.clone(), edited, added.clone()]);
        assert!(b.delete_note(1));
        assert_eq!(b.notes, [theirs.clone(), added.clone()]);
        assert_eq!(crate::marginalia::load().expect("loads"), b.notes);
        // One the other window changed isn't deleted, and one it deleted is just gone.
        let changed = paged(5, &["theirs, longer"]);
        other_process_saves(&b, &[changed.clone(), added]);
        assert!(b.delete_note(0));
        assert_eq!(message(&b), "Not deleted: the note was changed in another window");
        assert_eq!(b.notes.len(), 2);
        other_process_saves(&b, std::slice::from_ref(&changed));
        assert!(b.delete_note(1));
        assert_eq!((message(&b), &b.notes[..]), ("Note deleted", &[changed][..]));
    }

    /// The same note changed in two windows is kept as both saved it.
    #[test]
    fn a_note_changed_in_both_windows_is_kept_twice() {
        let title = Title::empty();
        let mut b = reading(&title);
        b.notes = vec![paged(5, &["note"])];
        b.save_notes().expect("saves");
        b.edit_note(0);
        type_text(&mut b, "mine");
        let theirs = paged(5, &["note, theirs"]);
        other_process_saves(&b, std::slice::from_ref(&theirs));
        press_with(&mut b, KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(message(&b), "Saved as a new note: the old one was changed or deleted in another window");
        assert_eq!((b.notes.len(), &b.notes[0]), (2, &theirs));
        assert!(b.notes[1].pages[0].contains("mine") && b.notes[1].place == theirs.place);
        assert_eq!(crate::marginalia::load().expect("loads"), b.notes);
    }

    /// AltGr+S, C and X (ś, ć and ź on a Polish keyboard), which Windows reports as Ctrl+Alt,
    /// don't save, quit or delete the page.
    #[test]
    fn altgr_keys_arent_shortcuts() {
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        type_text(&mut b, "kept");
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        for c in ['s', 'c', 'x'] {
            assert!(!press_with(&mut b, KeyCode::Char(c), altgr), "{c}");
            assert!(entry(&b).asking.is_none(), "{c}");
        }
        assert!(b.notes.is_empty(), "not saved");
        assert!(entry(&b).editor.pages()[0].starts_with("kept"));
    }

    #[test]
    fn m_does_nothing_with_notes_off_and_says_why_when_hidden() {
        let title = Title::empty();
        let mut b = reading(&title);
        b.prefs.margin_notes = Side::Off;
        press(&mut b, KeyCode::Char('M'));
        assert!(b.overlay.is_none() && b.status.is_none());
        b.prefs.margin_notes = Side::Left;
        b.prefs.text_width = 2;
        draw(&mut b);
        press(&mut b, KeyCode::Char('M'));
        assert!(b.overlay.is_none());
        assert_eq!(b.status.as_ref().map(|s| s.text.as_str()), Some("Margin notes need a window 136 columns wide"));
        // In a chapter with no text, nothing.
        b.prefs.text_width = 1;
        b.reader.text = LaidOutChapter::default();
        press(&mut b, KeyCode::Char('M'));
        assert!(b.overlay.is_none());
    }

    /// The footer's keys can be clicked, Ctrl+S too, and a click in the box moves the cursor; the
    /// wheel does nothing while the box is open.
    #[test]
    fn the_mouse_in_the_box_and_footer() {
        let title = Title::empty();
        let mut b = reading(&title);
        press(&mut b, KeyCode::Char('M'));
        type_text(&mut b, "one two");
        let scroll = b.reader.scroll;
        b.move_by(3);
        assert_eq!(b.reader.scroll, scroll);
        draw(&mut b);
        let area = entry(&b).area;
        b.click(area.x + 3, area.y);
        type_text(&mut b, "!");
        assert_eq!(entry(&b).editor.pages(), ["one! two"]);
        let buf = draw(&mut b);
        let x = row(&buf, 23).find("Ctrl+S").expect("Ctrl+S in the footer") as u16;
        b.click(x, 23);
        assert!(b.overlay.is_none());
        assert_eq!(b.notes[0].pages, ["one! two"]);
    }
}
