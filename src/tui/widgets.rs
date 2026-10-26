//! Small drawing helpers and the one-line text box, shared by every screen and popup.

use crate::theme::{self, Theme};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use std::cell::Cell;
use super::APP_NAME;

pub(super) const UNOFFICIAL: &str = "Unofficial reader of The Objectivism Research CD-ROM ";

/// The tag shown instead in windows too narrow for the whole one.
pub(super) const UNOFFICIAL_SHORT: &str = "Unofficial reader ";

/// The smallest terminal (columns, rows) the screens are drawn in; a smaller one shows a note.
const MIN_SIZE: (u16, u16) = (24, 8);

/// Shows a note in place of the screen when the terminal is smaller than MIN_SIZE, and returns
/// true then.
pub(super) fn too_small(f: &mut Frame, style: Style) -> bool {
    let area = f.area();
    if area.width >= MIN_SIZE.0 && area.height >= MIN_SIZE.1 {
        return false;
    }
    let note = format!("Window too small for {APP_NAME} (needs {}×{}).", MIN_SIZE.0, MIN_SIZE.1);
    f.render_widget(Paragraph::new(note).style(style).wrap(Wrap { trim: true }), area);
    true
}

/// Draws the "unofficial reader" tag at the right of the title bar, whose first `used` columns hold
/// the title: the whole tag if it fits, else the short one, else nothing.
pub(super) fn unofficial_tag(f: &mut Frame, header: Rect, used: usize, theme: &Theme) {
    let room = usize::from(header.width).saturating_sub(used + 3);
    if let Some(tag) = [UNOFFICIAL, UNOFFICIAL_SHORT].into_iter().find(|t| t.chars().count() <= room) {
        f.render_widget(Paragraph::new(tag).alignment(Alignment::Right).style(theme.footer), header);
    }
}

/// Recedes everything already drawn so a popup drawn on top stands out: colours are faded
/// towards the theme's background, or dimmed where the colours aren't known (the Terminal
/// theme uses the terminal's own palette).
pub(super) fn dim_background(buf: &mut Buffer, theme: &Theme) {
    const AMOUNT: f32 = 0.55;
    let target = theme.base.bg.unwrap_or(Color::Reset);
    for cell in &mut buf.content {
        match theme::fade(cell.fg, target, AMOUNT) {
            Some(fg) => cell.fg = fg,
            None => cell.modifier.insert(Modifier::DIM),
        }
        if let Some(bg) = theme::fade(cell.bg, target, AMOUNT) {
            cell.bg = bg;
        }
    }
}

/// `text` cut to `room` characters, ending in "…" if it was cut. For a path, the start (the
/// drive or home folder) tells more about where it is than its last folder, and the full path
/// is shown when the entry is opened.
pub(super) fn cut_end(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(room.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// The footer's key hints in `room` columns. Whole hints are dropped from the right until the
/// rest fit, but never "h help", which lists them all; a window too narrow even then cuts it.
pub(super) fn fit_hints(hints: &[&str], room: usize) -> String {
    let mut shown = hints.to_vec();
    let width = |s: &[&str]| s.iter().map(|h| h.chars().count() + 2).sum::<usize>().saturating_sub(1);
    while width(&shown) > room {
        let Some(i) = shown.iter().rposition(|&h| h != "h help") else { break };
        shown.remove(i);
    }
    format!(" {}", shown.join("  "))
}

/// Keeps `sel` inside the visible window [top, top + height).
pub(super) fn follow(sel: usize, height: usize, top: &mut usize) {
    if sel < *top {
        *top = sel;
    }
    if sel >= *top + height {
        *top = sel + 1 - height;
    }
}

pub(super) fn step(sel: usize, delta: i64, count: usize) -> usize {
    (sel as i64 + delta).clamp(0, count.saturating_sub(1) as i64) as usize
}

/// Row `i` of `area`. Rows past the bottom are empty, so nothing drawn there can spill outside
/// the area (or the terminal) when the window is short.
pub(super) fn row_rect(area: Rect, i: usize) -> Rect {
    match u16::try_from(i) {
        Ok(i) if i < area.height => Rect::new(area.x, area.y + i, area.width, 1),
        _ => Rect::new(area.x, area.bottom(), area.width, 0),
    }
}

/// True if a character key types its character rather than being a shortcut. Windows reports
/// AltGr, which types characters such as \ and @ on many non-US keyboards, as Ctrl+Alt.
pub(super) fn types_char(k: &KeyEvent) -> bool {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    if cfg!(windows) {
        ctrl == alt
    } else {
        !ctrl && !alt
    }
}

/// A one-line text box with a cursor, used by the find prompt and the data-folder prompts.
#[derive(Default)]
pub(super) struct TextInput {
    pub(super) text: String,
    /// Cursor position, in characters.
    pub(super) cursor: usize,
    /// First character shown when the text is wider than the box; set while drawing.
    scroll: Cell<usize>,
}

impl TextInput {
    pub(super) fn new(text: &str) -> TextInput {
        TextInput { text: text.to_string(), cursor: text.chars().count(), scroll: Cell::new(0) }
    }

    /// Byte index of character `i` (the text's length when past the end).
    fn byte_at(&self, i: usize) -> usize {
        self.text.char_indices().nth(i).map_or(self.text.len(), |(b, _)| b)
    }

    pub(super) fn len(&self) -> usize {
        self.text.chars().count()
    }

    fn insert(&mut self, c: char) {
        let at = self.byte_at(self.cursor);
        self.text.insert(at, c);
        self.cursor += 1;
    }

    /// Deletes the character before the cursor.
    fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            let at = self.byte_at(self.cursor);
            self.text.remove(at);
        }
    }

    /// Deletes the character after the cursor.
    fn delete(&mut self) {
        if self.cursor < self.len() {
            let at = self.byte_at(self.cursor);
            self.text.remove(at);
        }
    }

    /// Applies a text-editing key: typing, ←/→, Home/End, Backspace, Delete and Ctrl+U (clear).
    /// Returns false for other keys.
    pub(super) fn edit(&mut self, k: &KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.len(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Char('u') if ctrl => *self = TextInput::default(),
            KeyCode::Char(c) if types_char(k) => self.insert(c),
            _ => return false,
        }
        true
    }

    /// The first character to show in `room` columns. The view stays put while the cursor moves
    /// inside it and scrolls only when the cursor would leave it. The character under the cursor
    /// is always shown; at the end of the text the cursor sits in the column after it.
    fn view_start(&self, room: usize) -> usize {
        let len = self.len();
        let min = (self.cursor + usize::from(self.cursor < len)).saturating_sub(room);
        let start = self.scroll.get().min(self.cursor).min(len.saturating_sub(room)).max(min);
        self.scroll.set(start);
        start
    }

    /// Draws `label` and the text on one row, scrolled sideways so the cursor stays in view, and
    /// places the terminal cursor.
    pub(super) fn render(&self, f: &mut Frame, area: Rect, label: &str, label_style: Style, style: Style) {
        let label_width = label.chars().count();
        let room = usize::from(area.width).saturating_sub(label_width + 2).max(1);
        let start = self.view_start(room);
        let shown: String = self.text.chars().skip(start).take(room).collect();
        let line = Line::from(vec![Span::styled(label.to_string(), label_style), Span::styled(shown, style)]);
        f.render_widget(Paragraph::new(line), area);
        f.set_cursor_position((area.x + (label_width + self.cursor - start) as u16, area.y));
    }
}

/// Word-wraps plain text to `width` columns, hard-splitting words that are too long (paths).
pub(super) fn wrap_plain(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        let cur_len = cur.chars().count();
        if cur_len > 0 && cur_len + 1 + word.len() > width {
            lines.push(std::mem::take(&mut cur));
        }
        while word.len() > width {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            lines.push(word.drain(..width).collect());
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.extend(word);
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_hints_drop_whole_hints_but_keep_help() {
        let hints = ["↑↓ scroll", "←→ chapter", "b bookmark", "f find", "Esc library", "o options", "h help", "q quit"];
        let all = " ↑↓ scroll  ←→ chapter  b bookmark  f find  Esc library  o options  h help  q quit";
        assert_eq!(fit_hints(&hints, 82), all);
        // q quit goes first, then from the right of h help.
        assert_eq!(fit_hints(&hints, 81), " ↑↓ scroll  ←→ chapter  b bookmark  f find  Esc library  o options  h help");
        assert_eq!(fit_hints(&hints, 58), " ↑↓ scroll  ←→ chapter  b bookmark  f find  h help");
        assert_eq!(fit_hints(&hints, 3), " h help");
        for room in 0..90 {
            let shown = fit_hints(&hints, room);
            assert!(shown.contains("h help"));
            assert!(shown.chars().count() <= room.max(" h help".len()), "{room}: {shown}");
        }
    }

    #[test]
    fn cuts_long_paths_at_the_end() {
        let path = r"C:\Program Files (x86)\Oliver Computing\The Objectivism Research CDROM";
        assert_eq!(cut_end(path, 28), r"C:\Program Files (x86)\Oliv…");
        assert_eq!(cut_end(path, 28).chars().count(), 28);
        assert_eq!(cut_end("~/ORC", 28), "~/ORC");
        assert_eq!(cut_end("~/ORC", 5), "~/ORC");
        assert_eq!(cut_end("~/ORC", 4), "~/O…");
    }

    #[test]
    fn wraps_words_and_splits_long_ones() {
        assert_eq!(wrap_plain("an unofficial third-party reader", 14), ["an unofficial", "third-party", "reader"]);
        assert_eq!(wrap_plain("Data: /media/cdrom/ORC/OBJ.aaa", 12), ["Data:", "/media/cdrom", "/ORC/OBJ.aaa"]);
        assert_eq!(wrap_plain("", 10), [""]);
    }

    #[test]
    fn altgr_types_on_windows() {
        let mut p = TextInput::default();
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        p.edit(&KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
        p.edit(&KeyEvent::new(KeyCode::Char(':'), KeyModifiers::SHIFT));
        p.edit(&KeyEvent::new(KeyCode::Char('\\'), altgr));
        p.edit(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
        p.edit(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        // Windows reports AltGr as Ctrl+Alt; elsewhere the terminal sends the character plainly.
        assert_eq!(p.text, if cfg!(windows) { "C:\\" } else { "C:" });
    }

    #[test]
    fn editing_at_the_cursor() {
        let mut p = TextInput::default();
        for c in "Galt".chars() {
            p.insert(c);
        }
        p.cursor = 0;
        for c in "Joh ".chars() {
            p.insert(c);
        }
        p.cursor = 3;
        p.insert('n');
        assert_eq!((p.text.as_str(), p.cursor), ("John Galt", 4));
        p.backspace();
        p.delete();
        assert_eq!((p.text.as_str(), p.cursor), ("JohGalt", 3));
        // Multi-byte characters are edited whole.
        let mut p = TextInput::new("café");
        p.backspace();
        p.insert('é');
        p.cursor = 0;
        p.delete();
        assert_eq!(p.text, "afé");
    }

    #[test]
    fn scrolls_only_at_the_edges() {
        // The CD's Windows install folder is wider than the data-folder popup's 66 columns.
        let mut p = TextInput::new(r"C:\Program Files (x86)\Oliver Computing\The Objectivism Research CDROM");
        let room = 66;
        assert_eq!(p.view_start(room), 4, "the end of the text is shown, with the cursor after it");
        // Moving left keeps the view, so the end of the text stays visible.
        for cursor in (4..70).rev() {
            p.cursor = cursor;
            assert_eq!(p.view_start(room), 4);
        }
        p.cursor = 3;
        assert_eq!(p.view_start(room), 3, "scrolls once the cursor reaches the left edge");
        p.cursor = 0;
        assert_eq!(p.view_start(room), 0);
        // Moving right keeps the view until the character under the cursor would be hidden.
        p.cursor = 65;
        assert_eq!(p.view_start(room), 0);
        p.cursor = 66;
        assert_eq!(p.view_start(room), 1);
        p.cursor = 70;
        assert_eq!(p.view_start(room), 4);
        // Deleting text pulls the view back so the box stays full.
        p.text.truncate(60);
        p.cursor = 60;
        assert_eq!(p.view_start(room), 0);
        // Short text never scrolls.
        let p = TextInput::new("/mnt/cdrom");
        assert_eq!(p.view_start(room), 0);
    }
}
