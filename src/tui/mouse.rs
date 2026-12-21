//! Mouse handling: the wheel, clicks, and paging with both buttons.
//!
//! Each frame records what can be clicked where as it's drawn (`Clicks`), so a click acts on what
//! was under it on screen. While a window is open only the window can be clicked: the dimmed
//! screen behind it, footer included, ignores clicks.

use std::cell::RefCell;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use super::{Browser, Overlay, View};
use super::options::{Opt, OPTIONS};

/// Mouse buttons held down, for clicking one while holding the other.
#[derive(Default)]
pub(super) struct MouseButtons {
    left: bool,
    right: bool,
    /// The other button was clicked while one was held, so letting go does nothing.
    chorded: bool,
    /// What the left button went down on, and the screen row (the library and chapter lists'
    /// rows aren't recorded as targets).
    pressed: (Option<Target>, u16),
}

/// What a click on part of the screen does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// A key named in the footer or a window's hint line: the click presses it.
    Key(KeyEvent),
    /// Row `i` of the open window's list (options, themes, bookmarks or matches). The first click
    /// highlights it and a click on the highlighted row presses Enter; a checkbox ticks at once.
    Row(usize),
    /// Option `i` of the find window, ticked by a click.
    FindOption(usize),
    /// Book or chapter `i` of the find window's checklist, ticked by a click.
    FindItem(usize),
    /// The open window's text box: a click on its text puts the cursor there.
    Text,
    /// Link `i` of the chapter being read: a click follows it.
    Link(usize),
    /// Margin note `i` (in `Browser::notes`), while reading or in the note picker: a click opens it
    /// to change.
    Note(usize),
    /// The note picker's **New note**: a click writes a new note.
    NewNote,
}

/// The parts of the screen that can be clicked, recorded while a frame is drawn. Later entries
/// are drawn over earlier ones.
#[derive(Default)]
pub(super) struct Clicks(RefCell<Vec<(Rect, Target)>>);

impl Clicks {
    pub(super) fn add(&self, area: Rect, target: Target) {
        if !area.is_empty() {
            self.0.borrow_mut().push((area, target));
        }
    }

    pub(super) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    /// Makes the keys in a line of hints drawn at `area` clickable. Hints are separated by
    /// `sep`, as in " Enter find · Esc cancel ".
    pub(super) fn add_hints(&self, text: &str, sep: &str, area: Rect) {
        self.add_keys(&hint_keys(text, sep), area);
    }

    /// Makes the keys `hint_keys` found in a line of hints drawn at `area` clickable.
    pub(super) fn add_keys(&self, keys: &[(usize, usize, KeyEvent)], area: Rect) {
        for &(start, width, key) in keys {
            let (Ok(start), Ok(width)) = (u16::try_from(start), u16::try_from(width)) else { continue };
            let width = width.min(area.width.saturating_sub(start));
            self.add(Rect::new(area.x + start, area.y, width, 1), Target::Key(key));
        }
    }

    pub(super) fn at(&self, x: u16, y: u16) -> Option<Target> {
        self.0.borrow().iter().rev().find(|(r, _)| r.contains(Position::new(x, y))).map(|&(_, t)| t)
    }
}

/// A key as hints write it: Enter, Esc, Tab, Space, Del, PgUp, PgDn, an arrow or a character.
fn named_key(name: &str) -> Option<KeyCode> {
    Some(match name {
        "Enter" => KeyCode::Enter,
        "Esc" => KeyCode::Esc,
        "Tab" => KeyCode::Tab,
        "Space" => KeyCode::Char(' '),
        "Del" => KeyCode::Delete,
        "PgUp" => KeyCode::PageUp,
        "PgDn" => KeyCode::PageDown,
        "↑" => KeyCode::Up,
        "↓" => KeyCode::Down,
        "←" => KeyCode::Left,
        "→" => KeyCode::Right,
        _ => {
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => KeyCode::Char(c),
                _ => return None,
            }
        }
    })
}

/// The keys in one word of a hint, each with its place in the word (start and width, in
/// characters), or None if the word isn't keys. Keys come alone ("Enter", "Ctrl+S"), as
/// alternatives ("Esc/o", "n/N") or as a run of arrows ("↑↓").
fn word_keys(word: &str) -> Option<Vec<(usize, usize, KeyEvent)>> {
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let mut keys = Vec::new();
    let mut at = 0;
    for part in word.split('/') {
        let n = part.chars().count();
        if let Some(k) = part.strip_prefix("Ctrl+").and_then(named_key) {
            let k = match k {
                KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
                k => k,
            };
            keys.push((at, n, KeyEvent::new(k, KeyModifiers::CONTROL)));
        } else if let Some(k) = named_key(part) {
            keys.push((at, n, plain(k)));
        } else if n > 1 && part.chars().all(|c| "↑↓←→".contains(c)) {
            for (i, c) in part.chars().enumerate() {
                keys.push((at + i, 1, plain(named_key(&c.to_string())?)));
            }
        } else {
            return None;
        }
        at += n + 1;
    }
    Some(keys)
}

/// Where the keys are in a line of hints separated by `sep`, and what each presses: (start,
/// width, key), in characters. A hint is its keys then what they do, as in "Enter find". The
/// words saying what they do press the hint's key too, unless its keys do different things
/// ("↑↓ move", "n/N next/prev match"), when only the keys themselves can be clicked.
pub(super) fn hint_keys(text: &str, sep: &str) -> Vec<(usize, usize, KeyEvent)> {
    let mut out = Vec::new();
    let mut start = 0;
    for hint in text.split(sep) {
        let mut keys: Vec<(usize, usize, KeyEvent)> = Vec::new();
        let mut words = None;
        let mut at = start;
        for word in hint.split(' ') {
            if words.is_none() && !word.is_empty() {
                match word_keys(word) {
                    Some(k) => keys.extend(k.into_iter().map(|(s, w, key)| (at + s, w, key))),
                    None if keys.is_empty() => break,
                    None => words = Some(at),
                }
            }
            at += word.chars().count() + 1;
        }
        let arrows = keys.iter().any(|k| matches!(k.2.code, KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right));
        let cases = keys.iter().any(|a| {
            keys.iter()
                .any(|b| matches!((a.2.code, b.2.code), (KeyCode::Char(x), KeyCode::Char(y)) if x != y && x.eq_ignore_ascii_case(&y)))
        });
        out.extend(keys.iter().copied());
        if let (Some(w), Some(&(_, _, key))) = (words, keys.first()) {
            if keys.len() == 1 || !(arrows || cases) {
                out.push((w, start + hint.trim_end().chars().count() - w, key));
            }
        }
        start += hint.chars().count() + sep.chars().count();
    }
    out
}

impl Browser<'_> {
    /// A mouse event. Scrolling and clicks clear the footer message, as a key press does;
    /// plain movement (reported constantly) leaves it.
    ///
    /// Clicks act when the button is let go, so a click can start a chord instead: holding the
    /// left button and clicking the right pages down, holding the right and clicking the left
    /// pages up, as many times as clicked. The held button then does nothing when let go.
    /// Returns true to quit, from a click on the footer's "q quit".
    pub(super) fn on_mouse(&mut self, m: MouseEvent) -> bool {
        if matches!(m.kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown | MouseEventKind::Down(_)) {
            self.status = None;
        }
        let page = |b: &mut Self, code| {
            b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
            b.mouse.chorded = true;
        };
        match m.kind {
            // The note picker has a few entries, so the wheel moves one at a time.
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let notch = if matches!(self.overlay, Some(Overlay::NotePicker { .. })) { 1 } else { 3 };
                self.move_by(if m.kind == MouseEventKind::ScrollUp { -notch } else { notch });
            }
            MouseEventKind::Down(MouseButton::Left) if self.mouse.right => page(self, KeyCode::PageUp),
            MouseEventKind::Down(MouseButton::Right) if self.mouse.left => page(self, KeyCode::PageDown),
            MouseEventKind::Down(MouseButton::Left) => {
                self.mouse.left = true;
                self.mouse.pressed = (self.clicks.at(m.column, m.row), m.row);
            }
            MouseEventKind::Down(MouseButton::Right) => self.mouse.right = true,
            MouseEventKind::Up(MouseButton::Left) => {
                if std::mem::take(&mut self.mouse.left)
                    && !self.mouse.chorded
                    && self.let_go_where_pressed(m)
                    && self.click(m.column, m.row)
                {
                    return true;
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
        false
    }

    /// Whether the left button was let go on what it went down on: the same target, or for the
    /// library and chapter lists the same row. So a press dragged onto something else, such as
    /// "q quit", doesn't click it, while a hand that slips a column or two still clicks.
    fn let_go_where_pressed(&self, m: MouseEvent) -> bool {
        match (self.mouse.pressed.0, self.clicks.at(m.column, m.row)) {
            (None, None) => self.mouse.pressed.1 == m.row,
            (down, up) => down == up,
        }
    }

    /// A left click at column `x` of screen row `y`, on whatever was drawn there. Returns true to
    /// quit.
    pub(super) fn click(&mut self, x: u16, y: u16) -> bool {
        match self.clicks.at(x, y) {
            Some(Target::Key(k)) => return self.on_key(k),
            Some(Target::Row(i)) => self.click_row(i),
            Some(Target::FindOption(i)) => self.find.click_option(i),
            Some(Target::FindItem(i)) => self.find.click_item(i),
            Some(Target::Link(i)) => {
                self.reader.link = Some(i);
                self.follow_link(i);
            }
            Some(Target::Note(i)) => self.edit_note(i),
            Some(Target::NewNote) => {
                self.overlay = None;
                self.new_note();
            }
            Some(Target::Text) => match &mut self.overlay {
                Some(Overlay::Find) => self.find.click_query(x),
                Some(Overlay::DataFolder { input, .. }) => input.click(x),
                Some(Overlay::Note(_)) => self.click_note(x, y),
                _ => {}
            },
            None if self.overlay.is_none() => self.click_list(y),
            None => {}
        }
        false
    }

    /// A click on row `i` of the open window's list.
    fn click_row(&mut self, i: usize) {
        let checkbox = matches!(self.overlay, Some(Overlay::Options { .. }))
            && matches!(OPTIONS.get(i), Some(Opt::Ruler | Opt::HidePageMarkers | Opt::ReducedMemory));
        let sel = match &mut self.overlay {
            Some(Overlay::Options { sel, .. }) => sel,
            // Highlighting a theme previews it, as moving to it does.
            Some(Overlay::Themes { .. }) => &mut self.prefs.theme,
            Some(Overlay::Bookmarks) => &mut self.bookmark_tree.sel,
            Some(Overlay::Notes { deleting: None }) => &mut self.note_tree.sel,
            Some(Overlay::Results) => match &mut self.search {
                Some(s) => &mut s.tree.sel,
                None => return,
            },
            _ => return,
        };
        if std::mem::replace(sel, i) == i || checkbox {
            self.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
    }

    /// A click on screen row `y` of the library or chapter list: it highlights the row clicked,
    /// and a click on the highlighted row opens it like Enter.
    fn click_list(&mut self, y: u16) {
        // The rows aren't on screen: what's there is the note that the window is too small.
        if self.too_small {
            return;
        }
        let Some(row) = y.checked_sub(self.body_top).map(usize::from).filter(|&r| r < self.body_height) else { return };
        let (sel, i, count) = match self.view {
            View::Library => (&mut self.library.sel, self.library.top + row, self.library.rows.len()),
            View::Chapters => (&mut self.book.sel, self.book.top + row, self.book.chapters.len()),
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orc::Title;
    use crate::tui::Status;
    use crate::tui::test_support::{browser, folder};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn clicks_highlight_then_open_list_rows() {
        let title = Title::empty();
        let library = vec![folder("A", vec![folder("A.1", vec![])]), folder("B", vec![]), folder("C", vec![])];
        let mut b = browser(&title, library);
        b.body_top = 2;
        b.body_height = 10;
        let top = b.body_top;
        // Rows: A, A.1, B, C.
        b.click(5, top + 2);
        assert_eq!(b.library.rows[b.library.sel].id, "B", "a click highlights");
        b.click(5, top);
        assert_eq!(b.library.sel, 0);
        b.click(5, top);
        assert!(b.library.collapsed.contains("A"), "a second click opens or closes, like Enter");
        assert_eq!(b.library.rows.len(), 3);

        // Clicks on the header, past the last row or under a popup do nothing.
        for y in [0, top + 5] {
            b.click(5, y);
            assert_eq!(b.library.sel, 0);
        }
        b.overlay = Some(Overlay::Options { sel: 0 });
        b.click(5, top + 1);
        assert_eq!(b.library.sel, 0);
    }

    /// While the window is too small, clicks on the note saying so don't reach the rows last drawn.
    #[test]
    fn clicks_do_nothing_while_the_window_is_too_small() {
        let title = Title::empty();
        let mut b = browser(&title, vec![folder("A", vec![]), folder("B", vec![]), folder("C", vec![])]);
        let (width, height) = crate::tui::widgets::MIN_SIZE;
        Terminal::new(TestBackend::new(width, height)).expect("terminal").draw(|f| b.render(f)).expect("draw");
        let row_b = b.body_top + 1;
        Terminal::new(TestBackend::new(width - 1, height)).expect("terminal").draw(|f| b.render(f)).expect("draw");
        b.click(5, row_b);
        b.click(5, row_b);
        assert_eq!(b.library.sel, 0, "nothing highlighted or opened");
        Terminal::new(TestBackend::new(width, height)).expect("terminal").draw(|f| b.render(f)).expect("draw");
        b.click(5, row_b);
        assert_eq!(b.library.sel, 1, "clicks work again once it's big enough");
    }

    #[test]
    fn scrolling_and_clicks_clear_the_footer_message() {
        let title = Title::empty();
        let library = vec![folder("A", vec![]), folder("B", vec![]), folder("C", vec![])];
        let mut b = browser(&title, library);
        b.body_top = 2;
        b.body_height = 10;
        let mouse = |kind, row| MouseEvent { kind, column: 5, row, modifiers: KeyModifiers::NONE };
        let message = || Some(Status::info("Bookmark added"));

        b.status = message();
        b.on_mouse(mouse(MouseEventKind::Moved, 3));
        assert!(b.status.is_some(), "moving the mouse leaves it");
        b.on_mouse(mouse(MouseEventKind::ScrollDown, 3));
        assert!(b.status.is_none(), "the wheel clears it");
        assert_eq!(b.library.sel, 2);

        b.status = message();
        b.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), b.body_top));
        assert!(b.status.is_none(), "a click that only highlights clears it");
        assert_eq!(b.library.sel, 2, "a click acts when let go");
        b.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), b.body_top));
        assert_eq!(b.library.sel, 0);
    }

    #[test]
    fn clicking_one_button_while_holding_the_other_pages() {
        let title = Title::empty();
        let library: Vec<_> = (0..40).map(|i| folder(&i.to_string(), vec![])).collect();
        let mut b = browser(&title, library);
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
        assert_eq!(b.library.sel, 18);
        send(&mut b, Up(Left));
        assert_eq!(b.library.sel, 18, "no click on letting go");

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
        assert_eq!(b.library.sel, 9);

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
        assert_eq!(b.library.sel, 9, "a right click after that isn't a chord");
    }

    #[test]
    fn a_press_let_go_elsewhere_clicks_only_the_same_thing() {
        let title = Title::empty();
        let mut b = browser(&title, vec![folder("Alpha", vec![]), folder("Beta", vec![])]);
        b.status = None;
        let send =
            |b: &mut Browser, kind, (column, row): (u16, u16)| b.on_mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE });
        use MouseButton::Left;
        use MouseEventKind::{Down, Up};

        let (find, quit) = (spot(&mut b, "f find"), spot(&mut b, "q quit"));
        send(&mut b, Down(Left), find);
        assert!(!send(&mut b, Up(Left), quit), "pressed on f find, let go on q quit");
        assert!(b.overlay.is_none());
        // Moving within the same hint or list row still clicks.
        let (alpha, beta) = (spot(&mut b, "Alpha"), spot(&mut b, "Beta"));
        send(&mut b, Down(Left), beta);
        send(&mut b, Up(Left), (beta.0 + 2, beta.1));
        assert_eq!(b.library.sel, 1);
        send(&mut b, Down(Left), alpha);
        send(&mut b, Up(Left), beta);
        assert_eq!(b.library.sel, 1, "pressed on Alpha, let go on Beta");
        send(&mut b, Down(Left), quit);
        assert!(send(&mut b, Up(Left), (quit.0 + 3, quit.1)), "q quit, let go on its word");
    }

    #[test]
    fn hints_name_the_keys_they_press() {
        let text = " Enter find · Esc/o close · ↑↓ move · n/N next/prev match · Del/r remove ";
        let named: Vec<(String, KeyCode)> =
            hint_keys(text, " · ").into_iter().map(|(start, width, k)| (text.chars().skip(start).take(width).collect(), k.code)).collect();
        let expect = [
            ("Enter", KeyCode::Enter),
            ("find", KeyCode::Enter),
            ("Esc", KeyCode::Esc),
            ("o", KeyCode::Char('o')),
            ("close", KeyCode::Esc),
            ("↑", KeyCode::Up),
            ("↓", KeyCode::Down),
            ("n", KeyCode::Char('n')),
            ("N", KeyCode::Char('N')),
            ("Del", KeyCode::Delete),
            ("r", KeyCode::Char('r')),
            ("remove", KeyCode::Delete),
        ];
        assert_eq!(named, expect.map(|(s, k)| (s.to_string(), k)));
        // The footer's hints are separated by two spaces; a message there has no keys.
        let footer: Vec<_> = hint_keys(" → open  q quit", "  ").into_iter().map(|(s, w, k)| (s, w, k.code)).collect();
        assert_eq!(footer, [(1, 1, KeyCode::Right), (3, 4, KeyCode::Right), (9, 1, KeyCode::Char('q')), (11, 4, KeyCode::Char('q'))]);
        assert!(hint_keys(" Bookmark added; b in the library lists them", "  ").is_empty());
        // Ctrl keys, and a question's answers.
        let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(hint_keys(" Ctrl+S save  Esc cancel", "  ")[..2], [(1, 6, ctrl_s), (8, 4, ctrl_s)]);
        let answers: Vec<_> =
            hint_keys(" Discard changes?  y discard  n keep editing", "  ").into_iter().map(|(s, w, k)| (s, w, k.code)).collect();
        assert_eq!(
            answers,
            [(19, 1, KeyCode::Char('y')), (21, 7, KeyCode::Char('y')), (30, 1, KeyCode::Char('n')), (32, 12, KeyCode::Char('n'))]
        );
    }

    /// Draws `b` and returns where `text` first shows on screen.
    fn spot(b: &mut Browser, text: &str) -> (u16, u16) {
        let mut term = Terminal::new(TestBackend::new(100, 30)).expect("test terminal");
        term.draw(|f| b.render(f)).expect("draw");
        let buf = term.backend().buffer();
        for y in 0..buf.area.height {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            if let Some(i) = row.find(text) {
                return (row[..i].chars().count() as u16, y);
            }
        }
        panic!("{text:?} isn't on screen");
    }

    /// Clicks where `text` shows; returns true if that quits.
    fn click_on(b: &mut Browser, text: &str) -> bool {
        let (column, row) = spot(b, text);
        let send = |b: &mut Browser, kind| b.on_mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE });
        send(b, MouseEventKind::Down(MouseButton::Left));
        send(b, MouseEventKind::Up(MouseButton::Left))
    }

    #[test]
    fn clicking_a_hint_presses_its_key() {
        let title = Title::empty();
        let mut b = browser(&title, vec![folder("A", vec![])]);
        b.status = None;
        click_on(&mut b, "f find");
        assert!(matches!(b.overlay, Some(Overlay::Find)), "the footer's f find opens the find window");
        // While a window is open the footer behind it can't be clicked.
        assert!(!click_on(&mut b, "q quit"));
        assert!(matches!(b.overlay, Some(Overlay::Find)));
        click_on(&mut b, "Esc cancel");
        assert!(b.overlay.is_none(), "the window's Esc cancel closes it");
        click_on(&mut b, "o options");
        click_on(&mut b, "close");
        assert!(b.overlay.is_none(), "the words of a hint press its key too");
        assert!(click_on(&mut b, "q quit"), "q quit quits");
    }

    #[test]
    fn clicks_in_the_find_window() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.view = View::Chapters;
        (b.book.group, b.book.label, b.book.chapters) = ("ANTHEM".into(), "Anthem".into(), vec![1, 2]);
        b.open_find();
        for c in "Galt".chars() {
            b.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        // One click ticks an option and gives the options the focus.
        click_on(&mut b, "Whole word only");
        let (_, row) = spot(&mut b, "[x] Whole word only");
        assert!(spot(&mut b, "Tab checklist").1 > row, "the options have the focus");
        // One click ticks or unticks a book or chapter, and Alt+A all/none can be clicked.
        let (x, heading) = spot(&mut b, "Search in:");
        let (_, item) = spot(&mut b, "[x]   ");
        assert_eq!(item, heading + 1);
        b.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: item, modifiers: KeyModifiers::NONE });
        b.on_mouse(MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), column: x, row: item, modifiers: KeyModifiers::NONE });
        spot(&mut b, "1 of 2 ticked");
        click_on(&mut b, "all/none");
        spot(&mut b, "2 of 2 ticked");
        // A click in the text box puts the cursor there, here before the a of Galt.
        let (x, y) = spot(&mut b, "Galt");
        b.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x + 1, row: y, modifiers: KeyModifiers::NONE });
        b.on_mouse(MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), column: x + 1, row: y, modifiers: KeyModifiers::NONE });
        b.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        spot(&mut b, "Find: Gxalt");
    }

    #[test]
    fn clicks_in_window_lists() {
        let title = Title::empty();
        let mut b = browser(&title, vec![folder("A", vec![])]);
        b.on_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        // A checkbox ticks with one click; other rows are highlighted first, then opened.
        let ruler = b.prefs.ruler;
        click_on(&mut b, "Visual ruler");
        assert_eq!(b.prefs.ruler, !ruler);
        let width = b.prefs.text_width;
        click_on(&mut b, "Text width");
        assert_eq!(b.prefs.text_width, width, "the first click only highlights");
        click_on(&mut b, "Text width");
        assert_ne!(b.prefs.text_width, width);
        // Clicks outside the window do nothing.
        let (_, row) = spot(&mut b, "Text width");
        b.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 0, row, modifiers: KeyModifiers::NONE });
        b.on_mouse(MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), column: 0, row, modifiers: KeyModifiers::NONE });
        assert!(matches!(b.overlay, Some(Overlay::Options { .. })));
        // Themes: the first click previews, the second saves.
        b.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        b.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
        let name = b.prefs.themes[1].name.clone();
        click_on(&mut b, &name);
        assert_eq!(b.prefs.theme, 1);
        assert!(matches!(b.overlay, Some(Overlay::Themes { .. })));
        click_on(&mut b, &name);
        assert!(!matches!(b.overlay, Some(Overlay::Themes { .. })));
        assert_eq!(b.prefs.theme, 1);
    }
}
