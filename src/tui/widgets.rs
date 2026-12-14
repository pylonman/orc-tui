//! Small drawing helpers and the one-line text box, shared by every screen and popup.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Alignment, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use std::cell::Cell;
use std::path::Path;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use super::APP_NAME;
use super::theme::{self, Theme};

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

/// Draws what every screen has around its body: the background, the title bar and the rules
/// above and below the body. Returns the body and footer areas.
pub(super) fn draw_frame(f: &mut Frame, title: &str, theme: &Theme) -> (Rect, Rect) {
    let area = f.area();
    debug_assert!(area.height >= MIN_SIZE.1, "too_small comes first");
    let row = |y| Rect::new(area.x, y, area.width, 1);
    let (header, rule1, rule2, footer) = (row(area.y), row(area.y + 1), row(area.bottom() - 2), row(area.bottom() - 1));
    let body = Rect::new(area.x, area.y + 2, area.width, area.height - 4);
    let buf = f.buffer_mut();
    // Setting an empty style (the Terminal theme's) changes nothing, and the frame usually covers
    // the whole buffer, whose cells can then be styled without working out their positions.
    if theme.base != Style::default() {
        if area == buf.area {
            for cell in &mut buf.content {
                cell.set_style(theme.base);
            }
        } else {
            buf.set_style(area, theme.base);
        }
    }
    put_line(buf, header, &format!(" {title}"), theme.header, Alignment::Left);
    unofficial_tag(buf, header, title.chars().count() + 1, theme);
    for row in [rule1, rule2] {
        for x in row.left()..row.right() {
            buf[(x, row.y)].set_symbol("─").set_style(theme.rule);
        }
    }
    (body, footer)
}

/// Draws `text` on the first row of `area` as a one-line `Paragraph` would, `style` filling the
/// whole area, but writes the buffer directly: the frame and footer are drawn on every frame.
pub(super) fn put_line(buf: &mut Buffer, area: Rect, text: &str, style: Style, align: Alignment) {
    buf.set_style(area, style);
    let room = area.width.saturating_sub(text.width().try_into().unwrap_or(u16::MAX));
    let x = area.x
        + match align {
            Alignment::Left => 0,
            Alignment::Center => room / 2,
            Alignment::Right => room,
        };
    buf.set_stringn(x, area.y, text, usize::from(area.right() - x), style);
}

/// Draws the "unofficial reader" tag at the right of the title bar, whose first `used` columns hold
/// the title: the whole tag if it fits, else the short one, else nothing. It makes clear this
/// isn't part of the original product.
fn unofficial_tag(buf: &mut Buffer, header: Rect, used: usize, theme: &Theme) {
    let room = usize::from(header.width).saturating_sub(used + 3);
    if let Some(tag) = [UNOFFICIAL, UNOFFICIAL_SHORT].into_iter().find(|t| t.chars().count() <= room) {
        // Only the tag's own cells: the title earlier in the row keeps the header style.
        let width = tag.width() as u16;
        buf.set_stringn(header.right() - width, header.y, tag, usize::from(width), theme.footer);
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

/// `text` cut to `room` characters, ending in "…" if it was cut. Spaces and an ellipsis left at
/// the cut are dropped, so it never ends in " …" or "……". For a path, the start (the drive or
/// home folder) tells more about where it is than its last folder, and the full path is shown
/// when the entry is opened.
pub(super) fn cut_end(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.to_string();
    }
    if room == 0 {
        return String::new();
    }
    let cut: String = text.chars().take(room - 1).collect();
    format!("{}…", cut.trim_end_matches(|c: char| c.is_whitespace() || c == '…'))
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

/// Shortens a path under the home directory to "~/...".
pub(super) fn display_path(p: &Path) -> String {
    match std::env::var_os("HOME").filter(|h| !h.is_empty()).map(std::path::PathBuf::from) {
        Some(home) if !cfg!(windows) && p.starts_with(&home) => {
            format!("~/{}", p.strip_prefix(&home).unwrap_or(p).display())
        }
        _ => p.display().to_string(),
    }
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

/// Like `step`, but moving past either end comes round to the other.
pub(super) fn step_round(sel: usize, delta: i64, count: usize) -> usize {
    (sel as i64 + delta).rem_euclid(count.max(1) as i64) as usize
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

/// Screen columns a character of typed text takes: 2 for wide ones (Chinese, Japanese, Korean,
/// most emoji), 0 for combining accents.
fn columns(c: char) -> usize {
    c.width().unwrap_or(0)
}

/// A one-line text box with a cursor, used by the find prompt and the data-folder prompts.
/// Positions in the text count characters; positions on screen count columns.
#[derive(Default)]
pub(super) struct TextInput {
    pub(super) text: String,
    /// Cursor position, in characters.
    pub(super) cursor: usize,
    /// First character shown when the text is wider than the box; set while drawing.
    scroll: Cell<usize>,
    /// Screen column where the text starts, after the label; set while drawing.
    text_x: Cell<u16>,
}

impl TextInput {
    pub(super) fn new(text: &str) -> TextInput {
        TextInput { text: text.to_string(), cursor: text.chars().count(), ..TextInput::default() }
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

    /// Deletes characters `from` to `to` and puts the cursor where they were.
    fn remove(&mut self, from: usize, to: usize) {
        let (a, b) = (self.byte_at(from), self.byte_at(to));
        self.text.replace_range(a..b, "");
        self.cursor = from;
    }

    /// Where the word before the cursor starts. A word is a run of letters and digits, so in a
    /// path each folder name is a word.
    fn word_start(&self) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor;
        while i > 0 && !chars[i - 1].is_alphanumeric() {
            i -= 1;
        }
        while i > 0 && chars[i - 1].is_alphanumeric() {
            i -= 1;
        }
        i
    }

    /// Where the word after the cursor ends.
    fn word_end(&self) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = self.cursor;
        while i < chars.len() && !chars[i].is_alphanumeric() {
            i += 1;
        }
        while i < chars.len() && chars[i].is_alphanumeric() {
            i += 1;
        }
        i
    }

    /// Applies a text-editing key, returning false for other keys. Besides typing, ←/→,
    /// Home/End, Backspace and Delete, the usual terminal keys work: Ctrl+A/E start and end,
    /// Ctrl+B/F and Alt+B/F (or Ctrl+←/→) back and forward a character or word, Ctrl+D delete,
    /// Ctrl+H backspace, Ctrl+W and Alt+Backspace delete a word back, Alt+D a word forward, and
    /// Ctrl+U/K delete to the start or the end.
    pub(super) fn edit(&mut self, k: &KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let (cursor, len) = (self.cursor, self.len());
        match k.code {
            KeyCode::Left if ctrl || alt => self.cursor = self.word_start(),
            KeyCode::Right if ctrl || alt => self.cursor = self.word_end(),
            KeyCode::Backspace if ctrl || alt => self.remove(self.word_start(), cursor),
            KeyCode::Char(c) if !types_char(k) && (ctrl != alt) => match (ctrl, c.to_ascii_lowercase()) {
                (true, 'a') => self.cursor = 0,
                (true, 'e') => self.cursor = len,
                (true, 'b') => self.cursor = cursor.saturating_sub(1),
                (true, 'f') => self.cursor = (cursor + 1).min(len),
                (true, 'd') => self.remove(cursor, (cursor + 1).min(len)),
                (true, 'h') => self.remove(cursor.saturating_sub(1), cursor),
                (true, 'w') => self.remove(self.word_start(), cursor),
                (true, 'u') => self.remove(0, cursor),
                (true, 'k') => self.remove(cursor, len),
                (false, 'b') => self.cursor = self.word_start(),
                (false, 'f') => self.cursor = self.word_end(),
                (false, 'd') => self.remove(cursor, self.word_end()),
                _ => return false,
            },
            KeyCode::Left => self.cursor = cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = len,
            KeyCode::Backspace => self.remove(cursor.saturating_sub(1), cursor),
            KeyCode::Delete => self.remove(cursor, (cursor + 1).min(len)),
            KeyCode::Char(c) if types_char(k) => self.insert(c),
            _ => return false,
        }
        true
    }

    /// A click at screen column `x`: on the text, the cursor goes to the character there; left
    /// of the text, on the label, the cursor stays.
    pub(super) fn click(&mut self, x: u16) {
        let Some(at) = x.checked_sub(self.text_x.get()).map(usize::from) else { return };
        let start = self.scroll.get();
        let mut right = 0; // the column after the character
        let hit = self.text.chars().skip(start).position(|c| {
            right += columns(c);
            right > at
        });
        self.cursor = hit.map_or(self.len(), |i| start + i);
    }

    /// The first character to show in `room` columns. The view stays put while the cursor moves
    /// inside it and scrolls only when the cursor would leave it. The character under the cursor
    /// is always shown; at the end of the text the cursor sits in the column after it.
    fn view_start(&self, room: usize) -> usize {
        let widths: Vec<usize> = self.text.chars().map(columns).collect();
        // The first character from which the ones before `end` fit in `room` columns.
        let fits_before = |end: usize, room: usize| {
            let (mut start, mut used) = (end, 0);
            while start > 0 && used + widths[start - 1] <= room {
                start -= 1;
                used += widths[start];
            }
            start
        };
        let under_cursor = widths.get(self.cursor).copied().unwrap_or(0);
        let min = fits_before(self.cursor, room.saturating_sub(under_cursor));
        let start = self.scroll.get().min(self.cursor).min(fits_before(widths.len(), room)).max(min);
        self.scroll.set(start);
        start
    }

    /// Draws `label` and the text on one row, scrolled sideways so the cursor stays in view. When
    /// the box has the focus, the terminal cursor goes where the text cursor is.
    pub(super) fn render(&self, f: &mut Frame, area: Rect, label: &str, label_style: Style, style: Style, focused: bool) {
        let label_width = label.width();
        let room = usize::from(area.width).saturating_sub(label_width + 2).max(1);
        let start = self.view_start(room);
        self.text_x.set(area.x + label_width as u16);
        let mut used = 0;
        let shown: String = self
            .text
            .chars()
            .skip(start)
            .take_while(|&c| {
                used += columns(c);
                used <= room
            })
            .collect();
        let before_cursor: usize = self.text.chars().skip(start).take(self.cursor - start).map(columns).sum();
        let line = Line::from(vec![Span::styled(label.to_string(), label_style), Span::styled(shown, style)]);
        f.render_widget(Paragraph::new(line), area);
        if focused {
            f.set_cursor_position(Position::new(area.x + (label_width + before_cursor) as u16, area.y));
        }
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
        let hints = ["↑↓ scroll", "←→ chapter", "B bookmark", "f find", "Esc chapters", "o options", "h help", "q quit"];
        let all = " ↑↓ scroll  ←→ chapter  B bookmark  f find  Esc chapters  o options  h help  q quit";
        assert_eq!(fit_hints(&hints, 83), all);
        // q quit goes first, then from the right of h help.
        assert_eq!(fit_hints(&hints, 82), " ↑↓ scroll  ←→ chapter  B bookmark  f find  Esc chapters  o options  h help");
        assert_eq!(fit_hints(&hints, 58), " ↑↓ scroll  ←→ chapter  B bookmark  f find  h help");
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
        assert_eq!(cut_end("~/ORC", 0), "");
        // No space or second ellipsis before the one added.
        assert_eq!(cut_end("one two three", 5), "one…");
        assert_eq!(cut_end("wait… what then", 7), "wait…");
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
        p.edit(&key(KeyCode::Backspace, KeyModifiers::NONE));
        p.edit(&key(KeyCode::Delete, KeyModifiers::NONE));
        assert_eq!((p.text.as_str(), p.cursor), ("JohGalt", 3));
        // Multi-byte characters are edited whole.
        let mut p = TextInput::new("café");
        p.edit(&key(KeyCode::Backspace, KeyModifiers::NONE));
        p.insert('é');
        p.cursor = 0;
        p.edit(&key(KeyCode::Delete, KeyModifiers::NONE));
        assert_eq!(p.text, "afé");
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn terminal_editing_keys() {
        let ctrl = |c| key(KeyCode::Char(c), KeyModifiers::CONTROL);
        let alt = |c| key(KeyCode::Char(c), KeyModifiers::ALT);
        let mut p = TextInput::new("/home/alice/.wine/drive_c");
        let mut press = |k: KeyEvent| {
            assert!(p.edit(&k), "{k:?}");
            (p.text.clone(), p.cursor)
        };
        assert_eq!(press(ctrl('a')).1, 0);
        assert_eq!(press(alt('f')).1, 5, "end of home");
        assert_eq!(press(key(KeyCode::Right, KeyModifiers::CONTROL)).1, 11, "end of alice");
        assert_eq!(press(ctrl('f')).1, 12);
        assert_eq!(press(ctrl('b')).1, 11);
        assert_eq!(press(alt('d')), ("/home/alice/drive_c".into(), 11), "deletes /.wine");
        assert_eq!(press(ctrl('e')).1, 19);
        assert_eq!(press(ctrl('w')), ("/home/alice/drive_".into(), 18), "_ ends a word");
        assert_eq!(press(alt('b')).1, 12, "start of drive");
        assert_eq!(press(ctrl('d')), ("/home/alice/rive_".into(), 12));
        assert_eq!(press(ctrl('h')), ("/home/alicerive_".into(), 11));
        assert_eq!(press(key(KeyCode::Backspace, KeyModifiers::ALT)), ("/home/rive_".into(), 6));
        assert_eq!(press(ctrl('k')), ("/home/".into(), 6));
        assert_eq!(press(ctrl('u')), ("".into(), 0));
        // Other control keys are left to the screen, and typing still works.
        assert!(!p.edit(&ctrl('x')));
        assert!(!p.edit(&alt('c')));
        assert!(p.edit(&key(KeyCode::Char('A'), KeyModifiers::SHIFT)));
        assert_eq!(p.text, "A");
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

    #[test]
    fn wide_characters_take_two_columns() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        // 8 wide characters (16 columns), then 4 narrow ones.
        let mut p = TextInput::new("日本語のフォルダ/ORC");
        let mut term = Terminal::new(TestBackend::new(20, 1)).expect("test terminal");
        let mut draw = |p: &TextInput| {
            term.draw(|f| p.render(f, f.area(), "Folder: ", Style::default(), Style::default(), true)).expect("draw");
            let cursor = term.get_cursor_position().expect("cursor");
            let buf = term.backend().buffer();
            // A wide character's second cell is left blank.
            let (mut row, mut x) = (String::new(), 0);
            while x < buf.area.width {
                let s = buf[(x, 0)].symbol();
                row.push_str(s);
                x += s.width().max(1) as u16;
            }
            (row, cursor.x)
        };
        // 10 columns of room: the end shows, with the cursor in the column after it.
        let (row, x) = draw(&p);
        assert!(row.starts_with("Folder: ォルダ/ORC"), "{row}");
        assert_eq!((p.scroll.get(), x), (5, 18));
        // A click on either column of a wide character puts the cursor on it.
        for (x, cursor) in [(10, 6), (11, 6), (12, 7), (14, 8), (19, 12)] {
            p.click(x);
            assert_eq!(p.cursor, cursor, "click at {x}");
        }
        // The cursor at the start scrolls back a wide character at a time.
        p.cursor = 0;
        let (row, x) = draw(&p);
        assert!(row.starts_with("Folder: 日本語のフ"), "{row}");
        assert_eq!((p.scroll.get(), x), (0, 8));
        p.cursor = 4;
        assert_eq!((draw(&p).1, p.scroll.get()), (16, 0), "the cursor is on フ, the last that fits");
        p.cursor = 5;
        assert_eq!((draw(&p).1, p.scroll.get()), (16, 1), "ォ scrolls the view one character");
    }
}
