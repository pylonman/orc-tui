//! Keyboard handling. The mouse is in `mouse`.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use super::{Browser, Overlay, View};
use super::bookmark_list::bookmark_keys;
use super::find::{hit_keys, FindScope};
use super::options::{options_menu, Opt, OPTIONS};
use super::widgets::{ctrl, step};

/// Which way a key points, if it's an arrow key or one of WASD, which act alike.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Directions {
    pub(super) up: bool,
    pub(super) down: bool,
    pub(super) left: bool,
    pub(super) right: bool,
}

pub(super) fn directions(k: &KeyEvent) -> Directions {
    Directions {
        up: matches!(k.code, KeyCode::Up | KeyCode::Char('w' | 'W')),
        down: matches!(k.code, KeyCode::Down | KeyCode::Char('s' | 'S')),
        left: matches!(k.code, KeyCode::Left | KeyCode::Char('a' | 'A')),
        right: matches!(k.code, KeyCode::Right | KeyCode::Char('d' | 'D')),
    }
}

/// The paging keys, the same on every screen and list: how far they move with `page` rows to a
/// page. z/x page and e/c go to the top and bottom too, so the left hand can stay on WASD: e and c
/// sit in the top and bottom rows, beside w and s.
pub(super) fn paging(k: &KeyEvent, page: i64) -> Option<i64> {
    // Letters page only on their own, so Ctrl+C, Alt+C (match case) and the like never move.
    let letter = |c: char| plain_letter(k, c);
    match k.code {
        KeyCode::PageUp => Some(-page),
        KeyCode::PageDown => Some(page),
        KeyCode::Home => Some(-1_000_000),
        KeyCode::End => Some(1_000_000),
        _ if letter('z') => Some(-page),
        _ if letter('x') => Some(page),
        _ if letter('e') => Some(-1_000_000),
        _ if letter('c') => Some(1_000_000),
        _ => None,
    }
}

/// Whether `k` is the letter `c`, in either case (so Caps Lock doesn't matter), without Ctrl or Alt.
pub(super) fn plain_letter(k: &KeyEvent, c: char) -> bool {
    matches!(k.code, KeyCode::Char(x) if x.eq_ignore_ascii_case(&c)) && !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

/// Whether `k` is a character with Ctrl or Alt, which no shortcut outside a text box uses (but
/// Ctrl+C, handled first). Ignored, so Ctrl+R, say, doesn't remove a bookmark as r does.
pub(super) fn modified_char(k: &KeyEvent) -> bool {
    matches!(k.code, KeyCode::Char(_)) && k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

/// Keys that close a popup: ← (and A), Esc, Backspace and q.
pub(super) fn closes(k: &KeyEvent) -> bool {
    directions(k).left || matches!(k.code, KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('q'))
}

impl Browser<'_> {
    pub(super) fn move_by(&mut self, delta: i64) {
        match &mut self.overlay {
            // A note being written doesn't scroll: its line stays where it is.
            Some(Overlay::DataFolder { .. } | Overlay::DataFound { .. } | Overlay::DataLost { .. } | Overlay::Note(_)) => return,
            // Previews the highlighted theme immediately.
            Some(Overlay::Themes { .. }) => {
                self.prefs.theme = step(self.prefs.theme, delta, self.prefs.themes.len());
                return;
            }
            Some(Overlay::Options { sel, .. }) => {
                *sel = step(*sel, delta, OPTIONS.len());
                return;
            }
            // The notes on screen, then New note.
            Some(Overlay::NotePicker { deleting: Some(_), .. }) => return,
            Some(Overlay::NotePicker { .. }) => {
                let count = self.picker_len();
                if let Some(Overlay::NotePicker { sel, .. }) = &mut self.overlay {
                    *sel = step((*sel).min(count - 1), delta, count);
                }
                return;
            }
            Some(Overlay::Find) => {
                let n = self.find.items.len();
                self.find.sel = step(self.find.sel, delta, n);
                return;
            }
            Some(Overlay::Results) => {
                if let Some(s) = &mut self.search {
                    let rows = s.tree.rows(&hit_keys(&s.hits)).len();
                    s.tree.sel = step(s.tree.sel, delta, rows);
                }
                return;
            }
            // Clamped to the text's length when drawn.
            Some(Overlay::About { scroll, .. } | Overlay::Help { scroll, .. }) => {
                *scroll = scroll.saturating_add_signed(delta as isize);
                return;
            }
            Some(Overlay::Notes { deleting: Some(_) }) => return,
            Some(Overlay::Notes { .. }) => {
                let rows = self.note_list_rows();
                self.note_tree.sel = step(self.note_tree.sel, delta, rows);
                return;
            }
            Some(Overlay::Bookmarks) => {
                let order = self.listed_bookmarks();
                let rows = self.bookmark_tree.rows(&bookmark_keys(&self.bookmarks, &order)).len();
                self.bookmark_tree.sel = step(self.bookmark_tree.sel, delta, rows);
                return;
            }
            None => {}
        }
        match self.view {
            View::Library => self.library.sel = step(self.library.sel, delta, self.library.rows.len()),
            View::Chapters => self.book.sel = step(self.book.sel, delta, self.book.chapters.len()),
            View::Reader => {
                self.reader.scroll_to((self.reader.scroll as i64 + delta).clamp(0, self.max_scroll() as i64) as usize);
                self.reader.landed = None;
            }
        }
    }

    /// Keys while a popup is open. 'q', 't' and 'o' close popups here rather than acting globally.
    fn on_overlay_key(&mut self, k: KeyEvent) {
        // These have a text box, so letters type rather than navigate.
        if matches!(self.overlay, Some(Overlay::Find)) {
            return self.on_find_key(k);
        }
        if matches!(self.overlay, Some(Overlay::DataFolder { .. })) {
            return self.on_data_folder_key(k);
        }
        if modified_char(&k) {
            return;
        }
        // While the note picker asks before deleting, only y and n answer.
        if let Some(Overlay::NotePicker { sel, deleting: Some(i) }) = self.overlay {
            return self.on_note_picker_key(&k, sel, Some(i));
        }
        if let Some(Overlay::Notes { deleting: Some(i) }) = self.overlay {
            return self.on_notes_key(&k, Some(i));
        }
        let Directions { up, down, .. } = directions(&k);
        if up {
            return self.move_by(-1);
        }
        if down {
            return self.move_by(1);
        }
        // Options has no paging (Space activates), and Help uses paging keys to turn pages.
        if !matches!(self.overlay, Some(Overlay::Options { .. } | Overlay::Help { .. })) {
            if let Some(delta) = paging(&k, 5) {
                return self.move_by(delta);
            }
        }
        match self.overlay {
            Some(Overlay::Themes { .. }) => self.on_picker_key(&k),
            Some(Overlay::Options { sel, .. }) => self.on_options_key(&k, sel),
            Some(Overlay::About { .. }) => self.on_about_key(&k),
            Some(Overlay::Help { .. }) => self.on_help_key(&k),
            Some(Overlay::Bookmarks) => self.on_bookmarks_key(&k),
            Some(Overlay::Notes { deleting }) => self.on_notes_key(&k, deleting),
            Some(Overlay::Results) => self.on_results_key(&k),
            Some(Overlay::DataFound { .. }) => self.on_data_found_key(&k),
            Some(Overlay::DataLost { .. }) => self.on_data_lost_key(&k),
            Some(Overlay::NotePicker { sel, deleting }) => self.on_note_picker_key(&k, sel, deleting),
            // The prompts with text boxes are handled above, and a note being written in `on_key`.
            Some(Overlay::Find | Overlay::DataFolder { .. } | Overlay::Note(_)) | None => {}
        }
    }

    /// Handles a key press; returns true to quit.
    pub(super) fn on_key(&mut self, k: KeyEvent) -> bool {
        self.status = None;
        self.reader.landed = None;
        let ch = |c: char| k.code == KeyCode::Char(c);
        // A note being written gets every key, Ctrl+C too: it asks before losing what was typed.
        if matches!(self.overlay, Some(Overlay::Note(_))) {
            return self.on_note_key(k);
        }
        // Either case: a terminal can report Ctrl+C with Caps Lock on as Ctrl+Shift+C.
        if (ch('c') || ch('C')) && ctrl(&k) {
            self.save_place();
            return true;
        }
        if self.overlay.is_some() {
            self.on_overlay_key(k);
            return false;
        }
        if modified_char(&k) {
            return false;
        }
        let Directions { up, down, left, right } = directions(&k);
        let escape = matches!(k.code, KeyCode::Esc | KeyCode::Backspace);

        let page = self.body_height as i64 - 1;
        let step = if up {
            Some(-1)
        } else if down {
            Some(1)
        } else {
            paging(&k, page)
        };
        if let Some(delta) = step {
            self.move_by(delta);
            return false;
        }

        if ch('q') {
            self.save_place();
            return true;
        }
        if ch('o') || ch('O') {
            self.overlay = Some(options_menu(Opt::Theme));
            return false;
        }
        if ch('i') || ch('I') {
            self.open_about(false);
            return false;
        }
        if ch('h') || ch('H') {
            self.overlay = Some(Overlay::Help { page: 0, scroll: 0 });
            return false;
        }
        // Shortcut straight to the theme picker.
        if ch('t') || ch('T') {
            self.open_picker(false);
            return false;
        }
        // l for last place; m and M are kept for margin notes.
        if ch('l') || ch('L') {
            self.resume();
            return false;
        }
        // Reading a match from a library or chapter-list search, 'f' goes back to its results;
        // otherwise it opens the find prompt for this screen.
        if ch('f') || ch('F') {
            match &mut self.search {
                Some(s) if self.view == View::Reader && s.scope != FindScope::Chapter => {
                    s.tree.reveal(&hit_keys(&s.hits), s.current);
                    self.overlay = Some(Overlay::Results);
                }
                _ => self.open_find(),
            }
            return false;
        }
        if (ch('n') || ch('N')) && self.search.is_some() {
            self.next_match(if ch('n') { 1 } else { -1 });
            return false;
        }
        // While reading after a search, the first Esc or Backspace ends it (and its highlights);
        // 'f' then searches the chapter in view.
        if escape && self.view == View::Reader && self.search.is_some() {
            self.search = None;
            return false;
        }
        // 'm' lists the margin notes, as 'b' does bookmarks; 'M' while reading writes or picks one.
        if ch('m') {
            self.open_notes();
            return false;
        }
        // 'b' lists the bookmarks (all in the library, this book's elsewhere), and 'B' while
        // reading adds one. Only adds: Caps Lock+b sends 'B', so it mustn't remove anything.
        if ch('b') || ch('B') {
            if self.view == View::Reader && ch('B') {
                self.add_bookmark();
            } else {
                self.open_bookmarks();
            }
            return false;
        }

        if self.view == View::Reader {
            if ch('M') {
                self.note_key();
                return false;
            }
            // + (or =, the same key without Shift) and - turn the pages of the top margin note.
            if matches!(k.code, KeyCode::Char('+' | '=' | '-')) {
                self.turn_note_page(if ch('-') { -1 } else { 1 });
                return false;
            }
            match k.code {
                KeyCode::Tab => {
                    self.step_history(true);
                    return false;
                }
                KeyCode::BackTab => {
                    self.step_history(false);
                    return false;
                }
                _ => {}
            }
            if self.on_link_key(&k) {
                return false;
            }
        }

        let forward = right || k.code == KeyCode::Enter;
        let back = left || escape;
        match self.view {
            View::Library => {
                // Enter toggles a folder; right only opens and left only closes.
                if k.code == KeyCode::Enter {
                    self.activate_row();
                } else if right {
                    self.expand_row();
                } else if back {
                    self.collapse_row();
                }
            }
            View::Chapters => {
                if forward {
                    let from = self.jump_origin();
                    if self.open_chapter(self.book.sel) {
                        self.record_jump(from);
                    }
                } else if back {
                    self.view = View::Library;
                }
            }
            View::Reader => {
                // Left/right page through the book's chapters; left on the first chapter, Esc and
                // Backspace go up to the chapter list.
                if right {
                    let from = self.jump_origin();
                    if self.open_chapter(self.reader.chapter + 1) {
                        self.record_jump(from);
                    }
                } else if left && self.reader.chapter > 0 {
                    let from = self.jump_origin();
                    if self.open_chapter(self.reader.chapter - 1) {
                        self.record_jump(from);
                    }
                } else if left || escape {
                    self.save_place();
                    self.book.sel = self.reader.chapter;
                    self.view = View::Chapters;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::{Bookmark, Place};
    use crate::layout::{Anchor, TextLine};
    use crate::orc::{LibraryEntry, Title};
    use crate::tui::options::{option_index, Opt};
    use crate::tui::test_support::{browser, folder};

    #[test]
    fn z_and_x_page_like_page_up_and_down() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        let press = |b: &mut Browser, code| b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        let scroll = |b: &Browser| match b.overlay {
            Some(Overlay::About { scroll, .. }) => scroll,
            _ => usize::MAX,
        };
        // The About dialog's scroll isn't clamped until it's drawn, so steps show exactly.
        b.open_about(false);
        press(&mut b, KeyCode::Char('x'));
        assert_eq!(scroll(&b), 5);
        press(&mut b, KeyCode::PageDown);
        assert_eq!(scroll(&b), 10);
        press(&mut b, KeyCode::Char('z'));
        assert_eq!(scroll(&b), 5);
        press(&mut b, KeyCode::PageUp);
        assert_eq!(scroll(&b), 0);

        // In the bookmarks list x pages rather than deleting; r and Del remove. The only book
        // starts open: rows are the book, a chapter with two bookmarks, and two chapters' only
        // bookmarks.
        let mark = |topic, paragraph| Bookmark {
            place: Place { book: "B".into(), topic, anchor: Anchor::new(paragraph, 0) },
            excerpt: String::new(),
        };
        b.bookmarks = vec![mark(0, 0), mark(0, 1), mark(1, 0), mark(2, 0)];
        b.open_bookmarks();
        press(&mut b, KeyCode::Char('x'));
        assert_eq!(b.bookmarks.len(), 4);
        assert_eq!(b.bookmark_tree.sel, 3);
        press(&mut b, KeyCode::Char('r'));
        assert_eq!(b.bookmarks.iter().map(|m| m.place.topic).collect::<Vec<_>>(), [0, 0, 1]);
        press(&mut b, KeyCode::Delete);
        assert_eq!(b.bookmarks.len(), 2);
        press(&mut b, KeyCode::Up);
        press(&mut b, KeyCode::Char('r'));
        assert_eq!(b.bookmarks.len(), 2, "a chapter row isn't removed");
        // Open the chapter and remove one of its two; the other then stands for the chapter.
        press(&mut b, KeyCode::Right);
        press(&mut b, KeyCode::Down);
        press(&mut b, KeyCode::Char('r'));
        assert_eq!(b.bookmarks.len(), 1);
    }

    #[test]
    fn the_chapter_list_lists_only_its_books_bookmarks() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        let press = |b: &mut Browser, code| b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        let mark =
            |book: &str, topic| Bookmark { place: Place { book: book.into(), topic, anchor: Anchor::new(0, 0) }, excerpt: String::new() };
        b.bookmarks = vec![mark("A", 0), mark("B", 5), mark("A", 1), mark("B", 6)];
        let listed = |b: &Browser| b.listed_bookmarks().iter().map(|&i| b.bookmarks[i].place.topic).collect::<Vec<_>>();

        // From the library: every book's.
        press(&mut b, KeyCode::Char('b'));
        assert!(matches!(b.overlay, Some(Overlay::Bookmarks)));
        assert_eq!(listed(&b), [0, 1, 5, 6]);
        press(&mut b, KeyCode::Char('b'));
        assert!(b.overlay.is_none());

        // From B's chapter list: only B's, opened, and removing one removes that one.
        b.view = View::Chapters;
        b.book.group = "B".into();
        press(&mut b, KeyCode::Char('b'));
        assert_eq!(listed(&b), [5, 6]);
        press(&mut b, KeyCode::Down);
        press(&mut b, KeyCode::Down);
        press(&mut b, KeyCode::Char('r'));
        assert_eq!(b.bookmarks.iter().map(|m| m.place.topic).collect::<Vec<_>>(), [0, 5, 1]);
        assert_eq!(listed(&b), [5]);

        // Uppercase B lists them too outside the reader, so Caps Lock+b is harmless there.
        press(&mut b, KeyCode::Esc);
        press(&mut b, KeyCode::Char('B'));
        assert!(matches!(b.overlay, Some(Overlay::Bookmarks)));
        assert_eq!(listed(&b), [5]);
        press(&mut b, KeyCode::Char('B'));
        assert!(b.overlay.is_none());

        // From the reader: lowercase b lists this book's bookmarks, uppercase B adds one.
        b.view = View::Reader;
        b.book.group = "B".into();
        b.book.chapters = vec![5, 6];
        b.reader.chapter = 0;
        press(&mut b, KeyCode::Char('b'));
        assert!(matches!(b.overlay, Some(Overlay::Bookmarks)));
        assert_eq!(listed(&b), [5]);
        press(&mut b, KeyCode::Char('b'));
        assert!(b.overlay.is_none());
        let before = b.bookmarks.len();
        press(&mut b, KeyCode::Char('B'));
        assert!(b.overlay.is_none());
        assert_eq!(b.bookmarks.len(), before + 1);
        b.bookmarks.remove(0);

        // Back in the library the list shows every book again.
        b.view = View::Library;
        press(&mut b, KeyCode::Char('b'));
        assert_eq!(listed(&b), [0, 1, 5]);
    }

    #[test]
    fn popups_share_the_paging_keys_except_options() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        let press = |b: &mut Browser, code| b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        // Lists page 5 rows; e and c (either case) go to the ends, but not with Ctrl or Alt; Space
        // does not page.
        b.prefs.theme = 0;
        b.open_picker(false);
        press(&mut b, KeyCode::Char(' '));
        assert_eq!(b.prefs.theme, 0, "Space is unbound from paging");
        press(&mut b, KeyCode::Char('x'));
        assert_eq!(b.prefs.theme, 5.min(b.prefs.themes.len() - 1));
        press(&mut b, KeyCode::Char('c'));
        assert_eq!(b.prefs.theme, b.prefs.themes.len() - 1);
        press(&mut b, KeyCode::Char('e'));
        assert_eq!(b.prefs.theme, 0);
        press(&mut b, KeyCode::Char('C'));
        assert_eq!(b.prefs.theme, b.prefs.themes.len() - 1);
        press(&mut b, KeyCode::Home);
        assert_eq!(b.prefs.theme, 0);
        for modifier in [KeyModifiers::ALT, KeyModifiers::CONTROL] {
            for c in ['c', 'x'] {
                b.on_key(KeyEvent::new(KeyCode::Char(c), modifier));
                assert_eq!(b.prefs.theme, 0, "{modifier:?}+{c}");
            }
        }
        // AltGr+C (ć on a Polish keyboard), reported by Windows as Ctrl+Alt+C, doesn't quit.
        assert!(!b.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL | KeyModifiers::ALT)));
        // Ctrl+C there is quitting, in either case (Caps Lock), not moving.
        assert!(b.on_key(KeyEvent::new(KeyCode::Char('C'), KeyModifiers::CONTROL)));
        press(&mut b, KeyCode::Esc);
        // In help, e and c scroll to the top and bottom of the page.
        press(&mut b, KeyCode::Char('h'));
        press(&mut b, KeyCode::Char('c'));
        assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: usize::MAX })));
        // Moving before a draw has clamped it (the window too small) moves from the bottom.
        b.move_by(-1);
        assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: s }) if s == usize::MAX - 1));
        press(&mut b, KeyCode::Char('e'));
        assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: 0 })));
        press(&mut b, KeyCode::Esc);
        // Help turns pages with ←/→ and PgUp/PgDn (z/x), resetting vertical scroll.
        press(&mut b, KeyCode::Char('h'));
        press(&mut b, KeyCode::Down);
        assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: 1 })));
        press(&mut b, KeyCode::Char('x'));
        assert!(matches!(b.overlay, Some(Overlay::Help { page: 1, scroll: 0 })));
        press(&mut b, KeyCode::Char('z'));
        assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: 0 })));
        press(&mut b, KeyCode::Esc);
        // In Options, Space changes the highlighted setting and the paging keys do nothing.
        press(&mut b, KeyCode::Char('o'));
        let ruler = option_index(Opt::Ruler);
        b.overlay = Some(Overlay::Options { sel: ruler });
        let before = b.prefs.ruler;
        press(&mut b, KeyCode::Char(' '));
        assert_eq!(b.prefs.ruler, !before);
        for code in [KeyCode::Char('x'), KeyCode::PageDown, KeyCode::End, KeyCode::Char('e')] {
            press(&mut b, code);
            assert!(matches!(b.overlay, Some(Overlay::Options { sel, .. }) if sel == ruler), "{code:?}");
        }
    }

    #[test]
    fn e_and_c_type_in_the_find_box() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.open_find();
        for c in "ecEC".chars() {
            b.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert!(matches!(b.overlay, Some(Overlay::Find)));
        assert_eq!(b.find.query.text, "ecEC");
    }

    #[test]
    fn a_book_in_collapsed_folders_gets_its_row_back() {
        let title = Title::empty();
        let book = LibraryEntry { id: "A.1.1".into(), kind: 'G', group: "ATLAS".into(), label: "Atlas".into(), children: vec![] };
        let library = vec![folder("A", vec![folder("A.1", vec![book])]), folder("B", vec![])];
        let mut b = browser(&title, library);
        b.library.collapsed.extend(["A".to_string(), "A.1".to_string(), "B".to_string()]);
        b.rebuild_rows();
        assert_eq!(b.library.rows.len(), 2);
        let i = b.book_row("ATLAS").expect("the book's row");
        assert_eq!(b.library.rows[i].id, "A.1.1");
        assert!(b.library.collapsed.contains("B"), "other folders stay as they were");
        assert_eq!(b.book_row("NOPE"), None);
    }

    /// Letters with Ctrl or Alt aren't the shortcuts the letters are: Ctrl+D doesn't turn to the
    /// next chapter, nor Ctrl+R remove a bookmark.
    #[test]
    fn letters_with_ctrl_or_alt_do_nothing() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        (b.book.group, b.book.chapters) = ("A".into(), vec![1, 2, 3]);
        b.reader.chapter = 1;
        b.reader.lines = (0..60).map(|i| TextLine { anchor: Some(Anchor::new(i, 0)), ..TextLine::default() }).collect();
        b.body_height = 20;
        b.bookmarks = vec![Bookmark { place: Place { book: "A".into(), topic: 2, anchor: Anchor::default() }, excerpt: String::new() }];
        for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT, KeyModifiers::CONTROL | KeyModifiers::ALT] {
            for view in [View::Library, View::Chapters, View::Reader] {
                b.view = view;
                for c in ('a'..='z').chain('A'..='Z').filter(|c| !c.eq_ignore_ascii_case(&'c')) {
                    assert!(!b.on_key(KeyEvent::new(KeyCode::Char(c), modifiers)), "{modifiers:?} {c} quits");
                    assert!(b.view == view && b.overlay.is_none(), "{modifiers:?} {c}");
                    assert_eq!((b.reader.chapter, b.reader.scroll), (1, 0), "{modifiers:?} {c}");
                }
            }
            b.open_bookmarks();
            for c in ['r', 'R', 'b', 'q', 'a'] {
                b.on_key(KeyEvent::new(KeyCode::Char(c), modifiers));
                assert!(matches!(b.overlay, Some(Overlay::Bookmarks)) && b.bookmarks.len() == 1, "{modifiers:?} {c}");
            }
            b.overlay = None;
        }
    }
}
