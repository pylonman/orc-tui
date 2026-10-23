//! Keyboard and mouse handling.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use super::{Browser, Overlay, View};
use super::bookmark_list::{bookmark_keys, bookmark_order};
use super::find::{hit_keys, FindScope};
use super::options::{OPTIONS, Opt};
use super::tree::TreeKey;
use super::widgets::{step, TextInput};

/// Arrow keys and WASD, which act alike: (up, down, left, right).
fn directions(k: &KeyEvent) -> (bool, bool, bool, bool) {
    (
        matches!(k.code, KeyCode::Up | KeyCode::Char('w' | 'W')),
        matches!(k.code, KeyCode::Down | KeyCode::Char('s' | 'S')),
        matches!(k.code, KeyCode::Left | KeyCode::Char('a' | 'A')),
        matches!(k.code, KeyCode::Right | KeyCode::Char('d' | 'D')),
    )
}

/// Mouse buttons held down, for clicking one while holding the other.
#[derive(Default)]
pub(super) struct MouseButtons {
    left: bool,
    right: bool,
    /// The other button was clicked while one was held, so letting go does nothing.
    chorded: bool,
}

impl Browser<'_> {
    fn move_by(&mut self, delta: i64) {
        match &mut self.overlay {
            Some(Overlay::DataFolder) => return,
            // Previews the highlighted theme immediately.
            Some(Overlay::Themes { .. }) => {
                self.theme = step(self.theme, delta, self.themes.len());
                return;
            }
            Some(Overlay::Options { sel }) => {
                *sel = step(*sel, delta, OPTIONS.len());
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
            Some(Overlay::About { scroll, .. } | Overlay::Help { scroll }) => {
                *scroll = (*scroll as i64 + delta).max(0) as usize;
                return;
            }
            Some(Overlay::Bookmarks) => {
                let order = bookmark_order(&self.library, &self.bookmarks);
                let rows = self.bookmark_tree.rows(&bookmark_keys(&self.bookmarks, &order)).len();
                self.bookmark_tree.sel = step(self.bookmark_tree.sel, delta, rows);
                return;
            }
            None => {}
        }
        match self.view {
            View::Library => self.row_sel = step(self.row_sel, delta, self.rows.len()),
            View::Chapters => self.chapter_sel = step(self.chapter_sel, delta, self.chapters.len()),
            View::Reader => {
                self.scroll = (self.scroll as i64 + delta).clamp(0, self.max_scroll() as i64) as usize;
            }
        }
    }

    /// Keys while a popup is open. 'q', 't' and 'o' close popups here rather than acting globally.
    fn on_overlay_key(&mut self, k: KeyEvent) {
        // These have a text box, so letters type rather than navigate.
        if matches!(self.overlay, Some(Overlay::Find)) {
            return self.on_find_key(k);
        }
        if matches!(self.overlay, Some(Overlay::DataFolder)) {
            return self.on_data_folder_key(k);
        }
        let (up, down, left, right) = directions(&k);
        if up {
            return self.move_by(-1);
        }
        if down {
            return self.move_by(1);
        }
        let close = left || matches!(k.code, KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('q'));
        match self.overlay {
            Some(Overlay::Themes { .. }) => match k.code {
                KeyCode::PageUp | KeyCode::Char('z' | 'Z') => self.move_by(-5),
                KeyCode::PageDown | KeyCode::Char(' ' | 'x' | 'X') => self.move_by(5),
                KeyCode::Home | KeyCode::Char('g') => self.move_by(-1_000_000),
                KeyCode::End | KeyCode::Char('G') => self.move_by(1_000_000),
                KeyCode::Enter => self.commit_picker(),
                KeyCode::Char('t' | 'T') => self.cancel_picker(),
                _ if close => self.cancel_picker(),
                _ => {}
            },
            Some(Overlay::Options { sel }) => {
                let activate = matches!(k.code, KeyCode::Enter | KeyCode::Char(' '));
                let step = if left { -1 } else { 1 };
                // ←/→ change the value on every row that has one, and → opens the others, so ←
                // never closes the menu: Esc or o does (q and Backspace too).
                match OPTIONS[sel] {
                    Opt::Theme if activate => self.open_picker(true),
                    Opt::Theme if left || right => self.cycle_theme(step),
                    Opt::TextWidth if activate || left || right => self.cycle_text_width(step),
                    Opt::LineSpacing if activate || left || right => self.toggle_line_spacing(),
                    Opt::Ruler if activate || left || right => self.toggle_ruler(),
                    Opt::HidePageMarkers if activate || left || right => self.toggle_page_markers(),
                    Opt::DataFolder if activate || right => {
                        self.data_input = TextInput::new(&self.data_folder);
                        self.data_message = None;
                        self.overlay = Some(Overlay::DataFolder);
                    }
                    Opt::About if activate || right => self.open_about(true),
                    _ if matches!(k.code, KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('q' | 'o' | 'O')) => {
                        self.overlay = None;
                    }
                    _ => {}
                }
            }
            Some(Overlay::About { .. }) => match k.code {
                KeyCode::PageUp | KeyCode::Char('z' | 'Z') => self.move_by(-5),
                KeyCode::PageDown | KeyCode::Char(' ' | 'x' | 'X') => self.move_by(5),
                KeyCode::Home | KeyCode::Char('g') => self.move_by(-1_000_000),
                KeyCode::End | KeyCode::Char('G') => self.move_by(1_000_000),
                KeyCode::Enter | KeyCode::Char('i' | 'I') => self.close_about(),
                _ if close => self.close_about(),
                _ => {}
            },
            // Pages a whole window at a time, since the help is long.
            Some(Overlay::Help { .. }) => {
                let page = (self.body_height as i64 - 1).max(1);
                match k.code {
                    KeyCode::PageUp | KeyCode::Char('z' | 'Z') => self.move_by(-page),
                    KeyCode::PageDown | KeyCode::Char(' ' | 'x' | 'X') => self.move_by(page),
                    KeyCode::Home | KeyCode::Char('g') => self.move_by(-1_000_000),
                    KeyCode::End | KeyCode::Char('G') => self.move_by(1_000_000),
                    KeyCode::Enter | KeyCode::Char('h' | 'H') => self.overlay = None,
                    _ if close => self.overlay = None,
                    _ => {}
                }
            }
            Some(Overlay::Bookmarks) => {
                let order = bookmark_order(&self.library, &self.bookmarks);
                let keys = bookmark_keys(&self.bookmarks, &order);
                let enter = k.code == KeyCode::Enter;
                match k.code {
                    KeyCode::PageUp | KeyCode::Char('z' | 'Z') => self.move_by(-5),
                    KeyCode::PageDown | KeyCode::Char(' ' | 'x' | 'X') => self.move_by(5),
                    KeyCode::Home | KeyCode::Char('g') => self.move_by(-1_000_000),
                    KeyCode::End | KeyCode::Char('G') => self.move_by(1_000_000),
                    // Not x, which pages down.
                    KeyCode::Delete | KeyCode::Char('r' | 'R') => {
                        if let Some(i) = self.bookmark_tree.selected_item(&keys) {
                            self.remove_bookmark(order[i]);
                        }
                    }
                    KeyCode::Char('b' | 'B') => self.overlay = None,
                    _ if left || right || enter => match self.bookmark_tree.on_key(&keys, left, right, enter) {
                        TreeKey::Go(i) => self.open_bookmark(order[i]),
                        TreeKey::Leave => self.overlay = None,
                        TreeKey::Stay => {}
                    },
                    _ if close => self.overlay = None,
                    _ => {}
                }
            }
            Some(Overlay::Results) => {
                let enter = k.code == KeyCode::Enter;
                match k.code {
                    KeyCode::PageUp | KeyCode::Char('z' | 'Z') => self.move_by(-5),
                    KeyCode::PageDown | KeyCode::Char(' ' | 'x' | 'X') => self.move_by(5),
                    KeyCode::Home | KeyCode::Char('g') => self.move_by(-1_000_000),
                    KeyCode::End | KeyCode::Char('G') => self.move_by(1_000_000),
                    _ if left || right || enter => {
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
                    }
                    _ if close => self.overlay = Some(Overlay::Find),
                    _ => {}
                }
            }
            // The prompts with text boxes are handled above.
            Some(Overlay::Find | Overlay::DataFolder) | None => {}
        }
    }

    /// Handles a key press; returns true to quit.
    pub(super) fn on_key(&mut self, k: KeyEvent) -> bool {
        self.status = None;
        let ch = |c: char| k.code == KeyCode::Char(c);
        if ch('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            self.save_place();
            return true;
        }
        if self.overlay.is_some() {
            self.on_overlay_key(k);
            return false;
        }
        let (up, down, left, right) = directions(&k);
        let esc = k.code == KeyCode::Esc;
        let backspace = k.code == KeyCode::Backspace;
        let escape = esc || backspace;

        let page = self.body_height as i64 - 1;
        if up {
            return self.moved(-1);
        }
        if down {
            return self.moved(1);
        }
        match k.code {
            // z/x page too, so the left hand can stay on WASD.
            KeyCode::PageUp | KeyCode::Char('z' | 'Z') => return self.moved(-page),
            KeyCode::PageDown | KeyCode::Char(' ' | 'x' | 'X') => return self.moved(page),
            KeyCode::Home | KeyCode::Char('g') => return self.moved(-1_000_000),
            KeyCode::End | KeyCode::Char('G') => return self.moved(1_000_000),
            _ => {}
        }

        if ch('q') {
            self.save_place();
            return true;
        }
        if ch('o') || ch('O') {
            self.overlay = Some(Overlay::Options { sel: 0 });
            return false;
        }
        if ch('i') || ch('I') {
            self.open_about(false);
            return false;
        }
        if ch('h') || ch('H') {
            self.overlay = Some(Overlay::Help { scroll: 0 });
            return false;
        }
        // Shortcut straight to the theme picker.
        if ch('t') || ch('T') {
            self.open_picker(false);
            return false;
        }
        if ch('m') || ch('M') {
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
        // While reading after a search, the first Esc ends it (and its highlights); 'f' then
        // searches the chapter in view.
        if esc && self.view == View::Reader && self.search.is_some() {
            self.search = None;
            return false;
        }
        // While reading, 'b' adds or removes a bookmark; elsewhere it lists the bookmarks.
        if ch('b') || ch('B') {
            if self.view == View::Reader {
                self.toggle_bookmark();
            } else {
                self.open_bookmarks();
            }
            return false;
        }

        let forward = right || k.code == KeyCode::Enter;
        let back = left || escape;
        match self.view {
            View::Library => {
                // Enter toggles a folder; right only opens and left only closes.
                if k.code == KeyCode::Enter {
                    self.open_row();
                } else if right {
                    self.expand_row();
                } else if back {
                    self.collapse_row();
                }
            }
            View::Chapters => {
                if forward {
                    if self.open_chapter(self.chapter_sel as i64) {
                        self.save_place();
                    }
                } else if back {
                    self.view = View::Library;
                }
            }
            View::Reader => {
                // Left/right page through the book's chapters; left on the first chapter (or
                // Backspace) goes up to the chapter list, and Esc goes straight to the library.
                if right {
                    if self.open_chapter(self.chapter as i64 + 1) {
                        self.save_place();
                    }
                } else if left && self.chapter > 0 {
                    if self.open_chapter(self.chapter as i64 - 1) {
                        self.save_place();
                    }
                } else if esc {
                    self.save_place();
                    self.view = View::Library;
                } else if left || backspace {
                    self.save_place();
                    self.chapter_sel = self.chapter;
                    self.view = View::Chapters;
                }
            }
        }
        false
    }

    /// A mouse event. Scrolling and clicks clear the footer message, as a key press does;
    /// plain movement (reported constantly) leaves it.
    ///
    /// Clicks act when the button is let go, so a click can start a chord instead: holding the
    /// left button and clicking the right pages down, holding the right and clicking the left
    /// pages up, as many times as clicked. The held button then does nothing when let go.
    pub(super) fn on_mouse(&mut self, m: MouseEvent) {
        if matches!(m.kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown | MouseEventKind::Down(_)) {
            self.status = None;
        }
        let page = |b: &mut Self, code| {
            b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
            b.mouse.chorded = true;
        };
        match m.kind {
            MouseEventKind::ScrollUp => self.move_by(-3),
            MouseEventKind::ScrollDown => self.move_by(3),
            MouseEventKind::Down(MouseButton::Left) if self.mouse.right => page(self, KeyCode::PageUp),
            MouseEventKind::Down(MouseButton::Right) if self.mouse.left => page(self, KeyCode::PageDown),
            MouseEventKind::Down(MouseButton::Left) => self.mouse.left = true,
            MouseEventKind::Down(MouseButton::Right) => self.mouse.right = true,
            MouseEventKind::Up(MouseButton::Left) => {
                if std::mem::take(&mut self.mouse.left) && !self.mouse.chorded {
                    self.click(m.row);
                }
            }
            // Right click backs out, exactly like Esc (which never quits the app).
            MouseEventKind::Up(MouseButton::Right) => {
                if std::mem::take(&mut self.mouse.right) && !self.mouse.chorded {
                    self.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
                }
            }
            // Movement with no button down: a release outside the window may have been missed.
            MouseEventKind::Moved => self.mouse = MouseButtons::default(),
            _ => {}
        }
        if !self.mouse.left && !self.mouse.right {
            self.mouse.chorded = false;
        }
    }

    /// A left click on screen row `y`. In the library and chapter list it highlights the row
    /// clicked, and a click on the highlighted row opens it like Enter. Elsewhere it does nothing.
    fn click(&mut self, y: u16) {
        if self.overlay.is_some() {
            return;
        }
        let Some(row) = y.checked_sub(self.body_top).map(usize::from).filter(|&r| r < self.body_height) else { return };
        let (sel, i, count) = match self.view {
            View::Library => (&mut self.row_sel, self.row_top + row, self.rows.len()),
            View::Chapters => (&mut self.chapter_sel, self.chapter_top + row, self.chapters.len()),
            View::Reader => return,
        };
        if i >= count {
            return;
        }
        if *sel == i {
            self.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        } else {
            *sel = i;
        }
    }

    fn moved(&mut self, delta: i64) -> bool {
        self.move_by(delta);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::Bookmark;
    use crate::library::LibraryEntry;
    use crate::settings::Settings;
    use crate::title::Title;
    use std::path::Path;

    #[test]
    fn z_and_x_page_like_page_up_and_down() {
        let title = Title::empty();
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), Vec::new(), Settings::default());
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
        let mark = |topic, paragraph| Bookmark { book: "B".into(), topic, anchor: (paragraph, 0), excerpt: String::new() };
        b.bookmarks = vec![mark(0, 0), mark(0, 1), mark(1, 0), mark(2, 0)];
        b.open_bookmarks();
        press(&mut b, KeyCode::Char('x'));
        assert_eq!(b.bookmarks.len(), 4);
        assert_eq!(b.bookmark_tree.sel, 3);
        press(&mut b, KeyCode::Char('r'));
        assert_eq!(b.bookmarks.iter().map(|m| m.topic).collect::<Vec<_>>(), [0, 0, 1]);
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

    fn folder(id: &str, children: Vec<LibraryEntry>) -> LibraryEntry {
        LibraryEntry { id: id.into(), kind: '+', group: String::new(), label: id.into(), children }
    }

    #[test]
    fn clicks_highlight_then_open_list_rows() {
        let title = Title::empty();
        let library = vec![folder("A", vec![folder("A.1", vec![])]), folder("B", vec![]), folder("C", vec![])];
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), library, Settings::default());
        b.body_top = 2;
        b.body_height = 10;
        let top = b.body_top;
        // Rows: A, A.1, B, C.
        b.click(top + 2);
        assert_eq!(b.rows[b.row_sel].id, "B", "a click highlights");
        b.click(top);
        assert_eq!(b.row_sel, 0);
        b.click(top);
        assert!(b.collapsed.contains("A"), "a second click opens or closes, like Enter");
        assert_eq!(b.rows.len(), 3);

        // Clicks on the header, past the last row or under a popup do nothing.
        for y in [0, top + 5] {
            b.click(y);
            assert_eq!(b.row_sel, 0);
        }
        b.overlay = Some(Overlay::Options { sel: 0 });
        b.click(top + 1);
        assert_eq!(b.row_sel, 0);
    }

    #[test]
    fn a_book_in_collapsed_folders_gets_its_row_back() {
        let title = Title::empty();
        let book = LibraryEntry { id: "A.1.1".into(), kind: '1', group: "ATLAS".into(), label: "Atlas".into(), children: vec![] };
        let library = vec![folder("A", vec![folder("A.1", vec![book])]), folder("B", vec![])];
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), library, Settings::default());
        b.collapsed.extend(["A".to_string(), "A.1".to_string(), "B".to_string()]);
        b.rebuild_rows();
        assert_eq!(b.rows.len(), 2);
        let i = b.book_row("atlas").expect("the book's row");
        assert_eq!(b.rows[i].id, "A.1.1");
        assert!(b.collapsed.contains("B"), "other folders stay as they were");
        assert_eq!(b.book_row("NOPE"), None);
    }

    #[test]
    fn scrolling_and_clicks_clear_the_footer_message() {
        let title = Title::empty();
        let library = vec![folder("A", vec![]), folder("B", vec![]), folder("C", vec![])];
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), library, Settings::default());
        b.body_top = 2;
        b.body_height = 10;
        let mouse = |kind, row| MouseEvent { kind, column: 5, row, modifiers: KeyModifiers::NONE };
        let message = || Some(("Bookmark added".to_string(), false));

        b.status = message();
        b.on_mouse(mouse(MouseEventKind::Moved, 3));
        assert!(b.status.is_some(), "moving the mouse leaves it");
        b.on_mouse(mouse(MouseEventKind::ScrollDown, 3));
        assert!(b.status.is_none(), "the wheel clears it");
        assert_eq!(b.row_sel, 2);

        b.status = message();
        b.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), b.body_top));
        assert!(b.status.is_none(), "a click that only highlights clears it");
        assert_eq!(b.row_sel, 2, "a click acts when let go");
        b.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), b.body_top));
        assert_eq!(b.row_sel, 0);
    }

    #[test]
    fn clicking_one_button_while_holding_the_other_pages() {
        let title = Title::empty();
        let library: Vec<_> = (0..40).map(|i| folder(&i.to_string(), vec![])).collect();
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), library, Settings::default());
        b.body_top = 2;
        b.body_height = 10;
        let send = |b: &mut Browser, kind| b.on_mouse(MouseEvent { kind, column: 5, row: 4, modifiers: KeyModifiers::NONE });
        use MouseButton::{Left, Right};
        use MouseEventKind::{Down, Moved, Up};

        // Hold left, click right twice: two pages down, and letting go of left doesn't click.
        send(&mut b, Down(Left));
        for _ in 0..2 {
            send(&mut b, Down(Right));
            send(&mut b, Up(Right));
        }
        assert_eq!(b.row_sel, 18);
        send(&mut b, Up(Left));
        assert_eq!(b.row_sel, 18, "no click on letting go");

        // Hold right, click left: a page up, and letting go of right isn't Esc.
        b.view = View::Chapters;
        send(&mut b, Down(Right));
        send(&mut b, Down(Left));
        send(&mut b, Up(Left));
        send(&mut b, Up(Right));
        assert!(b.view == View::Chapters, "no Esc on letting go");
        b.view = View::Library;
        send(&mut b, Down(Right));
        send(&mut b, Down(Left));
        send(&mut b, Up(Left));
        send(&mut b, Up(Right));
        assert_eq!(b.row_sel, 9);

        // A plain right click is still Esc, when let go.
        b.view = View::Chapters;
        send(&mut b, Down(Right));
        assert!(b.view == View::Chapters);
        send(&mut b, Up(Right));
        assert!(b.view == View::Library);

        // A release missed outside the window is forgotten once the mouse moves with no button.
        send(&mut b, Down(Left));
        send(&mut b, Moved);
        send(&mut b, Down(Right));
        send(&mut b, Up(Right));
        assert_eq!(b.row_sel, 9, "a right click after that isn't a chord");
    }
}
