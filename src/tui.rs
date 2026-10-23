//! Terminal browser: library (books) -> chapters -> reader, with an options menu on 'o'
//! (colour theme, page markers).

use crate::bookmarks::{self, Bookmark};
use crate::layout::{layout, Anchor, Line as TextLine, Run, RunColor};
use crate::library::{self, LibraryEntry, TitleLocation};
use crate::search::{self, Hit};
use crate::settings::{self, Settings};
use crate::theme::{self, ColorMode, Theme};
use crate::title::{Paragraph as TextParagraph, Title, Topic};
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
    MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const APP_NAME: &str = "ORC-TUI";
/// Width of the explanatory text on the locate-your-data screen.
const MAX_PROSE_WIDTH: usize = 76;
const UNOFFICIAL: &str = "Unofficial reader of The Objectivism Research CD-ROM ";
/// The tag shown instead in windows too narrow for the whole one.
const UNOFFICIAL_SHORT: &str = "Unofficial reader ";
/// The reading place is saved once it has stayed put this long. Closing the terminal window ends
/// the app at once, so this is the most reading that can be lost.
const SAVE_PLACE_AFTER: Duration = Duration::from_secs(1);

/// The smallest terminal (columns, rows) the screens are drawn in; a smaller one shows a note.
const MIN_SIZE: (u16, u16) = (24, 8);

/// Shows a note in place of the screen when the terminal is smaller than MIN_SIZE, and returns
/// true then.
fn too_small(f: &mut Frame, style: Style) -> bool {
    let area = f.area();
    if area.width >= MIN_SIZE.0 && area.height >= MIN_SIZE.1 {
        return false;
    }
    let note = format!("Window too small for {APP_NAME} (needs {}×{}).", MIN_SIZE.0, MIN_SIZE.1);
    f.render_widget(Paragraph::new(note).style(style).wrap(Wrap { trim: true }), area);
    true
}

/// Reading column widths offered in the options menu: (settings value, columns, label).
/// None means the full terminal width.
const TEXT_WIDTHS: [(&str, Option<usize>, &str); 4] = [
    ("narrow", Some(60), "Narrow (60)"),
    ("medium", Some(80), "Medium (80)"),
    ("wide", Some(100), "Wide (100)"),
    ("full", None, "Full width"),
];
/// "wide", the original fixed width.
const DEFAULT_TEXT_WIDTH: usize = 2;

/// Lays out a chapter for the reader: wrapped to `width`, with a blank row after every line of
/// text when `double_spacing` is on (so paragraphs, already a blank line apart, get two).
/// Draws the "unofficial reader" tag at the right of the title bar, whose first `used` columns hold
/// the title: the whole tag if it fits, else the short one, else nothing.
fn unofficial_tag(f: &mut Frame, header: Rect, used: usize, theme: &Theme) {
    let room = usize::from(header.width).saturating_sub(used + 3);
    if let Some(tag) = [UNOFFICIAL, UNOFFICIAL_SHORT].into_iter().find(|t| t.chars().count() <= room) {
        f.render_widget(Paragraph::new(tag).alignment(Alignment::Right).style(theme.footer), header);
    }
}

fn reader_lines(title: &Title, paragraphs: &[TextParagraph], width: usize, hide_markers: bool, double_spacing: bool) -> Vec<TextLine> {
    let lines = layout(title, paragraphs, width, hide_markers);
    if !double_spacing {
        return lines;
    }
    let mut out = Vec::with_capacity(lines.len() * 2);
    for line in lines {
        let blank = line.is_blank();
        out.push(line);
        if !blank {
            out.push(TextLine::default());
        }
    }
    while out.last().is_some_and(TextLine::is_blank) {
        out.pop();
    }
    out
}

/// "Anthem:Chap.  1" -> "Chap. 1": drop the book prefix and collapse runs of spaces.
fn chapter_label(t: &Topic) -> String {
    let s = match t.title.find(':') {
        Some(colon) if colon + 1 < t.title.len() => &t.title[colon + 1..],
        _ => t.title.as_str(),
    };
    let label = s.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    if label.is_empty() {
        format!("Topic {}", t.number)
    } else {
        label
    }
}

fn run_style(r: &Run, theme: &Theme) -> Style {
    let mut s = Style::default();
    if r.bold {
        s = s.add_modifier(Modifier::BOLD);
    }
    if r.italic {
        s = s.add_modifier(Modifier::ITALIC);
    }
    if r.underline {
        s = s.add_modifier(Modifier::UNDERLINED);
    }
    let colour = if r.page_marker {
        theme.page_marker
    } else if r.link {
        theme.link
    } else {
        match r.color {
            RunColor::Red => theme.red,
            RunColor::Blue => theme.blue,
            RunColor::Default => Style::default(),
        }
    };
    s.patch(colour)
}

fn render_line<'a>(line: &'a TextLine, theme: &Theme) -> Line<'a> {
    Line::from(line.runs.iter().map(|r| Span::styled(r.text.as_str(), run_style(r, theme))).collect::<Vec<_>>())
}

/// Recedes everything already drawn so a popup drawn on top stands out: colours are faded
/// towards the theme's background, or dimmed where the colours aren't known (the Terminal
/// theme uses the terminal's own palette).
fn dim_background(buf: &mut Buffer, theme: &Theme) {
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

/// The built-in themes and the index of the one chosen in the settings.
fn load_themes(settings: &Settings) -> (Vec<Theme>, usize) {
    let mode = match settings.get("colors") {
        Some("truecolor" | "24bit") => ColorMode::TrueColor,
        Some("256") => ColorMode::Indexed256,
        _ => ColorMode::detect(),
    };
    let themes = theme::all(mode);
    let current = settings
        .get("theme")
        .and_then(|name| themes.iter().position(|t| t.name.eq_ignore_ascii_case(name)))
        .unwrap_or(0);
    (themes, current)
}

/// A path typed by the user, with a leading "~" meaning the home folder.
fn expand_home(input: &str) -> PathBuf {
    let input = input.trim();
    match (input.strip_prefix('~'), std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            PathBuf::from(home).join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(input),
    }
}

/// Opens OBJ.aaa and CNT.IDX in a folder typed by the user.
fn open_data(input: &str) -> Result<(Title, TitleLocation), String> {
    if input.trim().is_empty() {
        return Err("Type the folder that contains OBJ.aaa and CNT.IDX".into());
    }
    let path = expand_home(input);
    // In full, so the folder remembered still points here when started from another folder.
    let path = std::path::absolute(&path).unwrap_or(path);
    let loc = library::locate_title(&path)
        .ok_or_else(|| format!("No OBJ.aaa / CNT.IDX found in {}", display_path(&path)))?;
    let title = Title::open(&loc.title).map_err(|e| format!("Couldn't read {}: {e}", display_path(&loc.title)))?;
    Ok((title, loc))
}

/// Remembers the folder data was opened from in `settings` (and saves them), so it is found first
/// next time.
fn remember_data_folder(settings: &mut Settings, loc: &TitleLocation) -> io::Result<()> {
    let folder = loc.title.parent().unwrap_or(&loc.title);
    settings.set("data_folder", &folder.to_string_lossy());
    settings.save().map(|_| ())
}

/// Folders searched for the data at startup: the one chosen last time, then the usual places.
/// Each folder appears once, though e.g. the current and the program's folder are often the same.
fn data_search_folders(settings: &Settings) -> impl Iterator<Item = PathBuf> {
    let mut seen = Vec::new();
    settings
        .get("data_folder")
        .map(PathBuf::from)
        .into_iter()
        .chain(library::default_search_folders())
        .filter(move |p| {
            let new = !seen.contains(p);
            if new {
                seen.push(p.clone());
            }
            new
        })
}

/// Shortens a path under the home directory to "~/...".
fn display_path(p: &Path) -> String {
    match std::env::var_os("HOME").map(std::path::PathBuf::from) {
        Some(home) if !cfg!(windows) && p.starts_with(&home) => {
            format!("~/{}", p.strip_prefix(&home).unwrap_or(p).display())
        }
        _ => p.display().to_string(),
    }
}

/// `text` cut to `room` characters, ending in "…" if it was cut. For a path, the start (the
/// drive or home folder) tells more about where it is than its last folder, and the full path
/// is shown when the entry is opened.
fn cut_end(text: &str, room: usize) -> String {
    if text.chars().count() <= room {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(room.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Index of the line that contains `target`, given each line's anchor (the first word on it):
/// the first line starting with that word, else the last line starting before it. Anchors only
/// increase down the text (a hard-split long word starts two lines).
fn line_of(anchors: impl Iterator<Item = Option<Anchor>>, target: Anchor) -> usize {
    let mut found = 0;
    for (i, a) in anchors.enumerate() {
        match a {
            Some(a) if a == target => return i,
            Some(a) if a > target => break,
            Some(_) => found = i,
            None => {}
        }
    }
    found
}

/// Keeps `sel` inside the visible window [top, top + height).
fn follow(sel: usize, height: usize, top: &mut usize) {
    if sel < *top {
        *top = sel;
    }
    if sel >= *top + height {
        *top = sel + 1 - height;
    }
}

fn step(sel: usize, delta: i64, count: usize) -> usize {
    (sel as i64 + delta).clamp(0, count.saturating_sub(1) as i64) as usize
}

/// Row `i` of `area`. Rows past the bottom are empty, so nothing drawn there can spill outside
/// the area (or the terminal) when the window is short.
fn row_rect(area: Rect, i: usize) -> Rect {
    match u16::try_from(i) {
        Ok(i) if i < area.height => Rect::new(area.x, area.y + i, area.width, 1),
        _ => Rect::new(area.x, area.bottom(), area.width, 0),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Library,
    Chapters,
    Reader,
}

struct Row {
    id: String,
    kind: char,
    group: String,
    label: String,
    depth: usize,
    has_children: bool,
}

/// Entries of the options menu.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Opt {
    Theme,
    TextWidth,
    LineSpacing,
    Ruler,
    HidePageMarkers,
    DataFolder,
    About,
}

/// The options menu, in display order.
const OPTIONS: [Opt; 7] = [
    Opt::Theme,
    Opt::TextWidth,
    Opt::LineSpacing,
    Opt::Ruler,
    Opt::HidePageMarkers,
    Opt::DataFolder,
    Opt::About,
];

fn option_index(o: Opt) -> usize {
    OPTIONS.iter().position(|&x| x == o).unwrap_or(0)
}

/// The help window: sections of (keys, what they do), moving around first.
const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Moving around",
        &[
            ("↑ ↓  W S", "Move up or down a row; scroll a line while reading"),
            ("PgUp  Z", "Page up"),
            ("PgDn  X  Space", "Page down"),
            ("Home  g", "Go to the top"),
            ("End  G", "Go to the bottom"),
            ("Esc", "Close a window, or go back"),
        ],
    ),
    (
        "Library",
        &[
            ("→  D", "Open a folder, or a book's chapter list"),
            ("←  A", "Close a folder, or go to the folder it is in"),
            ("Enter", "Open a book, or open or close a folder"),
            ("m", "Return to your last reading place"),
        ],
    ),
    (
        "Chapter list",
        &[
            ("Enter  →  D", "Read the chapter"),
            ("←  A  Esc", "Back to the library"),
        ],
    ),
    (
        "Reading",
        &[
            ("→  D", "Next chapter"),
            ("←  A", "Previous chapter; on the first chapter, back to the chapter list"),
            ("Backspace", "Back to the chapter list"),
            ("Esc", "Back to the library"),
        ],
    ),
    (
        "Mouse",
        &[
            ("Wheel", "Scroll"),
            ("Left click", "Highlight a row in a list; click it again to open it"),
            ("Right click", "Go back, like Esc"),
            ("Hold left, click right", "Page down"),
            ("Hold right, click left", "Page up"),
        ],
    ),
    (
        "Bookmarks",
        &[
            ("b", "While reading: add a bookmark, or remove the one on screen"),
            ("b", "In the library or chapter list: list the bookmarks"),
            ("Enter  →  D", "In the list: open a book or chapter, or go to the bookmark"),
            ("←  A", "In the list: close a book or chapter"),
            ("Del  R", "In the list: remove the bookmark"),
        ],
    ),
    (
        "Find",
        &[
            ("f", "Find in the library, a book, or the chapter you're reading"),
            ("Tab  Shift+Tab", "In the find window: tick or untick where to search, and move"),
            ("Alt+C  Alt+W", "Match case; whole words"),
            ("Alt+A", "Tick all or none"),
            ("Ctrl+U", "Clear the text box"),
            ("n  N", "Next or previous match"),
            ("f", "While reading a match: back to the matches, or refine the search"),
            ("Esc", "While reading a match: end the search"),
        ],
    ),
    (
        "Options and more",
        &[
            ("o", "Options (theme, text width, line spacing and more)"),
            ("←  →", "In Options: change the highlighted setting"),
            ("t", "Choose a theme"),
            ("i", "About ORC-TUI"),
            ("h", "This help"),
            ("q  Ctrl+C", "Quit; your reading place is saved"),
        ],
    ),
];

/// A popup over the current screen.
enum Overlay {
    /// The options menu, with the highlighted entry.
    Options { sel: usize },
    /// The theme picker. The highlighted theme is applied live and `original` is restored on
    /// cancel; `from_options` returns to the options menu when it closes.
    Themes { original: usize, top: usize, from_options: bool },
    /// The About dialog, scrolled by `scroll` lines; `from_options` returns to the options menu.
    About { scroll: usize, from_options: bool },
    /// The keyboard and mouse help, scrolled by `scroll` lines.
    Help { scroll: usize },
    /// The bookmarks list (state in `Browser::bookmark_tree`).
    Bookmarks,
    /// The find prompt (state in `Browser::find`).
    Find,
    /// The list of matches from the last search (state in `Browser::search`).
    Results,
    /// Choosing another data folder, from the options menu.
    DataFolder,
}

/// What a find searches, set by the screen it is started from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FindScope {
    /// The chapter being read.
    #[default]
    Chapter,
    /// Ticked chapters of the open book.
    Book,
    /// Ticked books of the library.
    Library,
}

/// A book or chapter in the find prompt's checklist.
struct FindItem {
    label: String,
    group: String,
    topics: Vec<i32>,
    checked: bool,
}

/// The find prompt. It is kept between searches so the query, options and ticks can be refined.
#[derive(Default)]
struct FindPrompt {
    query: TextInput,
    opts: search::Options,
    scope: FindScope,
    /// The book whose chapters are listed, for FindScope::Book.
    book: String,
    items: Vec<FindItem>,
    sel: usize,
    top: usize,
    /// "No matches" and the like, shown under the query.
    message: Option<String>,
}

/// True if a character key types its character rather than being a shortcut. Windows reports
/// AltGr, which types characters such as \ and @ on many non-US keyboards, as Ctrl+Alt.
fn types_char(k: &KeyEvent) -> bool {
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
struct TextInput {
    text: String,
    /// Cursor position, in characters.
    cursor: usize,
    /// First character shown when the text is wider than the box; set while drawing.
    scroll: Cell<usize>,
}

impl TextInput {
    fn new(text: &str) -> TextInput {
        TextInput { text: text.to_string(), cursor: text.chars().count(), scroll: Cell::new(0) }
    }

    /// Byte index of character `i` (the text's length when past the end).
    fn byte_at(&self, i: usize) -> usize {
        self.text.char_indices().nth(i).map_or(self.text.len(), |(b, _)| b)
    }

    fn len(&self) -> usize {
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
    fn edit(&mut self, k: &KeyEvent) -> bool {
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
    fn render(&self, f: &mut Frame, area: Rect, label: &str, label_style: Style, style: Style) {
        let label_width = label.chars().count();
        let room = usize::from(area.width).saturating_sub(label_width + 2).max(1);
        let start = self.view_start(room);
        let shown: String = self.text.chars().skip(start).take(room).collect();
        let line = Line::from(vec![Span::styled(label.to_string(), label_style), Span::styled(shown, style)]);
        f.render_widget(Paragraph::new(line), area);
        f.set_cursor_position((area.x + (label_width + self.cursor - start) as u16, area.y));
    }
}

/// The last search's matches. While set, they are highlighted in the reader and n/N move
/// between them.
struct SearchResults {
    /// Where the search was started; a library or chapter-list search has a results list that
    /// `f` returns to from the reader.
    scope: FindScope,
    query: String,
    hits: Vec<Hit>,
    truncated: bool,
    /// The match last jumped to.
    current: usize,
    /// The results list, grouped by book and chapter.
    tree: Tree,
}

/// A row of a list grouped by book, then chapter: the bookmarks and the find results. Entries
/// are numbered in the order the list shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TreeRow {
    /// A book: its first entry and how many it holds.
    Book { first: usize, count: usize },
    /// A chapter of the book above: its first entry and how many it holds.
    Chapter { first: usize, count: usize },
    /// An entry.
    Item(usize),
    /// The only entry of a chapter, shown in its place like a book among library folders.
    Single(usize),
}

impl TreeRow {
    fn depth(self) -> usize {
        match self {
            TreeRow::Book { .. } => 0,
            TreeRow::Chapter { .. } | TreeRow::Single(_) => 1,
            TreeRow::Item(_) => 2,
        }
    }

    /// The entry this row shows, if it's not a book or chapter.
    fn entry(self) -> Option<usize> {
        match self {
            TreeRow::Item(i) | TreeRow::Single(i) => Some(i),
            TreeRow::Book { .. } | TreeRow::Chapter { .. } => None,
        }
    }
}

/// Where an entry's text starts in a grouped list: a little in from its chapter's name.
const TREE_ITEM_INDENT: usize = 7;
/// Where a chapter's only entry starts, level with the other chapters' names.
const TREE_SINGLE_INDENT: usize = 5;

/// What a key did in a grouped list.
#[derive(Debug, PartialEq, Eq)]
enum TreeKey {
    /// Moved or opened or closed something, or nothing.
    Stay,
    /// Go to this entry.
    Go(usize),
    /// ← on a closed book: leave the list.
    Leave,
}

/// Which books and chapters of a grouped list are open, and its highlighted and first visible
/// rows. Everything starts closed. A list's entries are given as (book, chapter) keys in the
/// order shown, with each book's and each chapter's entries together.
#[derive(Default)]
struct Tree {
    /// Open books by group name, and open chapters by topic number.
    books: HashSet<String>,
    chapters: HashSet<i32>,
    sel: usize,
    top: usize,
}

impl Tree {
    /// The rows shown: every book, the chapters of open books and the entries of open chapters.
    /// A chapter holding one entry shows it instead, with nothing to open.
    fn rows(&self, keys: &[(&str, i32)]) -> Vec<TreeRow> {
        let mut rows = Vec::new();
        let mut i = 0;
        while i < keys.len() {
            let book = keys[i].0;
            let end = i + keys[i..].iter().take_while(|k| k.0 == book).count();
            rows.push(TreeRow::Book { first: i, count: end - i });
            let mut j = i;
            while self.books.contains(book) && j < end {
                let topic = keys[j].1;
                let chapter_end = j + keys[j..end].iter().take_while(|k| k.1 == topic).count();
                if chapter_end - j == 1 {
                    rows.push(TreeRow::Single(j));
                    j = chapter_end;
                    continue;
                }
                rows.push(TreeRow::Chapter { first: j, count: chapter_end - j });
                if self.chapters.contains(&topic) {
                    rows.extend((j..chapter_end).map(TreeRow::Item));
                }
                j = chapter_end;
            }
            i = end;
        }
        rows
    }

    /// True for an open book or chapter.
    fn is_open(&self, keys: &[(&str, i32)], row: TreeRow) -> bool {
        match row {
            TreeRow::Book { first, .. } => self.books.contains(keys[first].0),
            TreeRow::Chapter { first, .. } => self.chapters.contains(&keys[first].1),
            TreeRow::Item(_) | TreeRow::Single(_) => false,
        }
    }

    fn set_open(&mut self, keys: &[(&str, i32)], row: TreeRow, open: bool) {
        match row {
            TreeRow::Book { first, .. } if open => _ = self.books.insert(keys[first].0.to_string()),
            TreeRow::Book { first, .. } => _ = self.books.remove(keys[first].0),
            TreeRow::Chapter { first, .. } if open => _ = self.chapters.insert(keys[first].1),
            TreeRow::Chapter { first, .. } => _ = self.chapters.remove(&keys[first].1),
            TreeRow::Item(_) | TreeRow::Single(_) => {}
        }
    }

    /// Opens the only book, and then its chapter if it has only one, so a list from a single
    /// book or chapter doesn't start folded away.
    fn open_single(&mut self, keys: &[(&str, i32)]) {
        let Some(&(book, topic)) = keys.first() else { return };
        if keys.iter().all(|k| k.0 == book) {
            self.books.insert(book.to_string());
            if keys.iter().all(|k| k.1 == topic) {
                self.chapters.insert(topic);
            }
        }
    }

    /// Opens the book and chapter of entry `i` and highlights it.
    fn reveal(&mut self, keys: &[(&str, i32)], i: usize) {
        let Some(&(book, topic)) = keys.get(i) else { return };
        self.books.insert(book.to_string());
        self.chapters.insert(topic);
        if let Some(row) = self.rows(keys).iter().position(|r| r.entry() == Some(i)) {
            self.sel = row;
        }
    }

    /// The entry highlighted, if the highlight is on one.
    fn selected_item(&self, keys: &[(&str, i32)]) -> Option<usize> {
        // The highlight can be past the end until the next draw, after a removal.
        let rows = self.rows(keys);
        rows.get(self.sel.min(rows.len().saturating_sub(1))).and_then(|r| r.entry())
    }

    /// Keys that work like the library's: → opens a book or chapter, ← closes it, or on an entry
    /// or a closed chapter goes up to what holds it, and on a closed book leaves the list. Enter
    /// opens or closes; on an entry (or a chapter's only entry), → and Enter go to it.
    fn on_key(&mut self, keys: &[(&str, i32)], left: bool, right: bool, enter: bool) -> TreeKey {
        let rows = self.rows(keys);
        self.sel = self.sel.min(rows.len().saturating_sub(1));
        let Some(&row) = rows.get(self.sel) else { return if left { TreeKey::Leave } else { TreeKey::Stay } };
        let open = self.is_open(keys, row);
        match row {
            TreeRow::Item(i) | TreeRow::Single(i) if right || enter => return TreeKey::Go(i),
            TreeRow::Book { .. } | TreeRow::Chapter { .. } if (left || enter) && open => self.set_open(keys, row, false),
            TreeRow::Book { .. } | TreeRow::Chapter { .. } if (right || enter) && !open => self.set_open(keys, row, true),
            _ if left => match rows[..self.sel].iter().rposition(|r| r.depth() < row.depth()) {
                Some(parent) => self.sel = parent,
                None => return TreeKey::Leave,
            },
            _ => {}
        }
        TreeKey::Stay
    }
}

/// Each book's place in the library, by upper-case group name.
fn library_order(entries: &[LibraryEntry]) -> HashMap<String, usize> {
    fn walk(entries: &[LibraryEntry], order: &mut HashMap<String, usize>) {
        for e in entries {
            if e.kind != '+' {
                let n = order.len();
                order.entry(e.group.to_ascii_uppercase()).or_insert(n);
            }
            walk(&e.children, order);
        }
    }
    let mut order = HashMap::new();
    walk(entries, &mut order);
    order
}

/// The bookmarks (indexes into `bookmarks`) in the order the list shows them: by book in library
/// order, then chapter, then place in the chapter.
fn bookmark_order(library: &[LibraryEntry], bookmarks: &[Bookmark]) -> Vec<usize> {
    let books = library_order(library);
    let mut order: Vec<usize> = (0..bookmarks.len()).collect();
    order.sort_by_cached_key(|&i| {
        let b = &bookmarks[i];
        (books.get(&b.book.to_ascii_uppercase()).copied().unwrap_or(usize::MAX), b.book.clone(), b.topic, b.anchor)
    });
    order
}

/// The (book, chapter) keys of the bookmarks in `order`.
fn bookmark_keys<'b>(bookmarks: &'b [Bookmark], order: &[usize]) -> Vec<(&'b str, i32)> {
    order.iter().map(|&i| (bookmarks[i].book.as_str(), bookmarks[i].topic)).collect()
}

/// A match's snippet in `room` columns, with the match highlighted and kept in view when the
/// snippet is wider.
fn snippet_spans(h: &Hit, room: usize, muted: Style, base: Style) -> Vec<Span<'static>> {
    let (m0, m1) = h.snippet_match;
    let chars: Vec<char> = h.snippet.chars().collect();
    let cut = if m1 + 10 > room { (m1 + 10 - room).min(m0) } else { 0 };
    let lead = if cut > 0 { "…" } else { "" };
    let part = |a: usize, b: usize| chars[a.min(chars.len())..b.min(chars.len())].iter().collect::<String>();
    vec![
        Span::styled(format!("{lead}{}", part(cut, m0)), muted),
        Span::styled(part(m0, m1), base.add_modifier(Modifier::REVERSED | Modifier::BOLD)),
        Span::styled(part(m1, chars.len()), muted),
    ]
}

/// The (book, chapter) keys of search matches, which come in book order.
fn hit_keys(hits: &[Hit]) -> Vec<(&str, i32)> {
    hits.iter().map(|h| (h.group.as_str(), h.topic)).collect()
}

/// Lines of text kept above a match when jumping to it.
const MATCH_CONTEXT: usize = 2;

/// Marks bookmarked places in the reader.
const BOOKMARK_MARK: &str = "★";

/// Word-wraps plain text to `width` columns, hard-splitting words that are too long (paths).
fn wrap_plain(text: &str, width: usize) -> Vec<String> {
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

/// Arrow keys and WASD, which act alike: (up, down, left, right).
fn directions(k: &KeyEvent) -> (bool, bool, bool, bool) {
    (
        matches!(k.code, KeyCode::Up | KeyCode::Char('w' | 'W')),
        matches!(k.code, KeyCode::Down | KeyCode::Char('s' | 'S')),
        matches!(k.code, KeyCode::Left | KeyCode::Char('a' | 'A')),
        matches!(k.code, KeyCode::Right | KeyCode::Char('d' | 'D')),
    )
}

/// Line anchors of chapters laid out for the bookmarks list, valid for one (width,
/// hide_page_markers, double_spacing) setting.
#[derive(Default)]
struct AnchorCache {
    key: (usize, bool, bool),
    chapters: HashMap<i32, Vec<Option<Anchor>>>,
}

/// Mouse buttons held down, for clicking one while holding the other.
#[derive(Default)]
struct MouseButtons {
    left: bool,
    right: bool,
    /// The other button was clicked while one was held, so letting go does nothing.
    chorded: bool,
}

struct Browser<'a> {
    title: &'a Title,
    /// OBJ.aaa, for the About dialog.
    title_path: String,
    /// The folder the data was opened from, shown and edited in the options menu.
    data_folder: String,
    data_input: TextInput,
    /// "Not found" and the like, shown in the data-folder prompt.
    data_message: Option<String>,
    /// Other data opened from the options menu; the app switches to it.
    reload: Option<(Title, TitleLocation)>,
    library: Vec<LibraryEntry>,
    /// Newest first.
    bookmarks: Vec<Bookmark>,
    /// The bookmarks list, grouped by book and chapter.
    bookmark_tree: Tree,
    find: FindPrompt,
    search: Option<SearchResults>,
    /// Lines to scroll back from the pending position, so a match isn't on the very top line.
    pending_context: usize,
    view: View,
    body_height: usize,
    /// Screen row of the body's first line, for mouse clicks.
    body_top: u16,
    mouse: MouseButtons,

    rows: Vec<Row>,
    collapsed: HashSet<String>,
    row_sel: usize,
    row_top: usize,

    book_label: String,
    /// Group name of the open book.
    book_group: String,
    /// Topic numbers of the open book.
    chapters: Vec<i32>,
    chapter_sel: usize,
    chapter_top: usize,

    chapter: usize,
    paragraphs: Vec<TextParagraph>,
    lines: Vec<TextLine>,
    layout_width: Option<usize>,
    scroll: usize,
    /// Text position to scroll to once the chapter is laid out.
    pending_anchor: Option<Anchor>,
    /// The exact text position the view was last placed on, with the scroll it gave. While the
    /// scroll is unchanged this is the reading position, so resizing back and forth (which moves
    /// that word to mid-line in a narrow window) doesn't creep upwards.
    placed: Option<(usize, Anchor)>,
    anchor_cache: AnchorCache,

    themes: Vec<Theme>,
    theme: usize,
    overlay: Option<Overlay>,
    hide_page_markers: bool,
    /// Index into TEXT_WIDTHS.
    text_width: usize,
    double_spacing: bool,
    /// Faint lines marking the edges of the reading column.
    ruler: bool,
    settings: Settings,
    /// The reading place last written to the settings, so unchanged places aren't rewritten.
    saved_place: Option<(String, i32, Anchor)>,
    /// Message shown in place of the key hints until the next key press; true = error.
    status: Option<(String, bool)>,
}

impl<'a> Browser<'a> {
    fn new(title: &'a Title, title_path: &Path, library: Vec<LibraryEntry>, settings: Settings) -> Self {
        let (themes, current) = load_themes(&settings);
        let hide_page_markers = settings.get("hide_page_markers") == Some("true");
        let text_width = settings
            .get("text_width")
            .and_then(|v| TEXT_WIDTHS.iter().position(|w| w.0 == v))
            .unwrap_or(DEFAULT_TEXT_WIDTH);
        let double_spacing = settings.get("line_spacing") == Some("double");
        let ruler = settings.get("ruler") == Some("true");
        let mut b = Browser {
            title,
            title_path: display_path(title_path),
            data_folder: display_path(title_path.parent().unwrap_or(title_path)),
            data_input: TextInput::default(),
            data_message: None,
            reload: None,
            bookmarks: bookmarks::load(),
            bookmark_tree: Tree::default(),
            find: FindPrompt::default(),
            search: None,
            pending_context: 0,
            library,
            view: View::Library,
            body_height: 20,
            body_top: 2,
            mouse: MouseButtons::default(),
            rows: Vec::new(),
            collapsed: HashSet::new(),
            row_sel: 0,
            row_top: 0,
            book_label: String::new(),
            book_group: String::new(),
            chapters: Vec::new(),
            chapter_sel: 0,
            chapter_top: 0,
            chapter: 0,
            paragraphs: Vec::new(),
            lines: Vec::new(),
            layout_width: None,
            scroll: 0,
            pending_anchor: None,
            placed: None,
            anchor_cache: AnchorCache::default(),
            themes,
            theme: current,
            overlay: None,
            hide_page_markers,
            text_width,
            double_spacing,
            ruler,
            settings,
            saved_place: None,
            status: None,
        };
        b.rebuild_rows();
        if let Some((group, topic, _)) = b.saved_place() {
            let chapter = title.topic(topic).map(chapter_label).unwrap_or_default();
            b.status = Some((format!("Press m to return to {} — {}", b.label_for(&group), chapter), false));
        }
        b
    }

    fn render(&mut self, f: &mut Frame) {
        let area = f.area();
        let theme = self.themes[self.theme].clone();
        if too_small(f, theme.base) {
            return;
        }
        f.render_widget(Block::new().style(theme.base), area);

        let [header, rule1, body, rule2, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        self.body_height = usize::from(body.height).max(1);
        self.body_top = body.y;
        let rule = "─".repeat(usize::from(area.width));
        f.render_widget(Paragraph::new(rule.as_str()).style(theme.rule), rule1);
        f.render_widget(Paragraph::new(rule.as_str()).style(theme.rule), rule2);

        // Width taken by the reader's position indicator at the right of the footer.
        let mut indicator_width = 0;
        let keys = match self.view {
            View::Library => {
                self.render_library(f, body, &theme);
                " ↑↓ move  Enter open  b bookmarks  f find  o options  h help  q quit"
            }
            View::Chapters => {
                self.render_chapters(f, body, &theme);
                " ↑↓ move  Enter read  Esc back  b bookmarks  f find  o options  h help  q quit"
            }
            View::Reader => {
                let width = self.reader_width(area.width);
                if self.layout_width != Some(width) {
                    self.relayout(width);
                }
                self.render_reader(f, body, width, &theme);
                let position = format!(
                    "{}/{}  line {}/{} ",
                    self.chapter + 1,
                    self.chapters.len(),
                    (self.scroll + 1).min(self.lines.len()),
                    self.lines.len()
                );
                // A star when a bookmarked line is on screen.
                let mark = if self.visible_bookmarks().is_empty() { "" } else { BOOKMARK_MARK };
                let indicator = Line::from(vec![
                    Span::styled(format!("{mark} "), theme.header),
                    Span::styled(position, theme.footer),
                ]);
                indicator_width = indicator.width() as u16 + 2;
                f.render_widget(Paragraph::new(indicator).alignment(Alignment::Right), footer);
                match &self.search {
                    Some(s) if s.scope != FindScope::Chapter => {
                        " ↑↓ scroll  n/N next/prev match  f results  Esc end search  o options  h help  q quit"
                    }
                    Some(_) => " ↑↓ scroll  n/N next/prev match  f refine  Esc end search  o options  h help  q quit",
                    None => {
                        " ↑↓ scroll  ←→ chapter  b bookmark  f find  Esc library  o options  h help  q quit"
                    }
                }
            }
        };
        // The same title bar on every screen; the book and chapter show in the text itself. It makes
        // clear this isn't part of the original product.
        f.render_widget(Paragraph::new(format!(" {APP_NAME}")).style(theme.header), header);
        unofficial_tag(f, header, APP_NAME.len() + 1, &theme);
        let hints = Rect { width: footer.width.saturating_sub(indicator_width), ..footer };
        match &self.status {
            Some((msg, error)) => {
                let style = if *error { theme.error } else { theme.footer };
                f.render_widget(Paragraph::new(format!(" {msg}")).style(style), hints);
            }
            None => f.render_widget(Paragraph::new(keys).style(theme.footer), hints),
        }
        match self.overlay {
            Some(Overlay::Options { sel }) => {
                dim_background(f.buffer_mut(), &theme);
                self.render_options(f, area, &theme, sel);
            }
            Some(Overlay::Themes { .. }) => self.render_picker(f, area, &theme),
            Some(Overlay::About { .. }) => {
                dim_background(f.buffer_mut(), &theme);
                self.render_about(f, area, &theme);
            }
            Some(Overlay::Help { .. }) => {
                dim_background(f.buffer_mut(), &theme);
                self.render_help(f, area, &theme);
            }
            Some(Overlay::Bookmarks) => {
                dim_background(f.buffer_mut(), &theme);
                self.render_bookmarks(f, area, &theme);
            }
            Some(Overlay::Find) => {
                dim_background(f.buffer_mut(), &theme);
                self.render_find(f, area, &theme);
            }
            Some(Overlay::Results) => {
                dim_background(f.buffer_mut(), &theme);
                self.render_results(f, area, &theme);
            }
            Some(Overlay::DataFolder) => {
                dim_background(f.buffer_mut(), &theme);
                self.render_data_folder(f, area, &theme);
            }
            None => {}
        }
    }

    fn rebuild_rows(&mut self) {
        fn walk(entries: &[LibraryEntry], depth: usize, collapsed: &HashSet<String>, rows: &mut Vec<Row>) {
            for e in entries {
                rows.push(Row {
                    id: e.id.clone(),
                    kind: e.kind,
                    group: e.group.clone(),
                    label: e.label.clone(),
                    depth,
                    has_children: !e.children.is_empty(),
                });
                if !collapsed.contains(&e.id) {
                    walk(&e.children, depth + 1, collapsed, rows);
                }
            }
        }
        self.rows.clear();
        walk(&self.library, 0, &self.collapsed, &mut self.rows);
        self.row_sel = self.row_sel.min(self.rows.len().saturating_sub(1));
    }

    /// Style for list row `i`. Every other row gets the theme's stripe (a slightly lighter or
    /// darker background); parity comes from the absolute row index so the stripes don't shift
    /// when scrolling.
    fn row_style(theme: &Theme, i: usize, selected: bool, folder: bool) -> Style {
        let mut style = if folder { theme.folder } else { theme.item };
        if !i.is_multiple_of(2) {
            style = style.patch(if folder { theme.stripe_folder } else { theme.stripe });
        }
        if selected {
            style = style.patch(theme.selected);
        }
        style
    }

    fn render_library(&mut self, f: &mut Frame, body: Rect, theme: &Theme) {
        follow(self.row_sel, self.body_height, &mut self.row_top);
        for (k, i) in (self.row_top..self.rows.len()).take(self.body_height).enumerate() {
            let r = &self.rows[i];
            let folder = r.kind == '+';
            let mark = match (folder, self.collapsed.contains(&r.id)) {
                (false, _) => "  ",
                (true, true) => "▸ ",
                (true, false) => "▾ ",
            };
            let text = format!("{}{}{}", " ".repeat(r.depth * 2 + 1), mark, r.label);
            let style = Self::row_style(theme, i, i == self.row_sel, folder);
            f.render_widget(Paragraph::new(text).style(style), row_rect(body, k));
        }
    }

    fn render_chapters(&mut self, f: &mut Frame, body: Rect, theme: &Theme) {
        follow(self.chapter_sel, self.body_height, &mut self.chapter_top);
        for (k, i) in (self.chapter_top..self.chapters.len()).take(self.body_height).enumerate() {
            let label = self.title.topic(self.chapters[i]).map(chapter_label).unwrap_or_default();
            let style = Self::row_style(theme, i, i == self.chapter_sel, false);
            f.render_widget(Paragraph::new(format!("  {label}")).style(style), row_rect(body, k));
        }
        if self.chapters.is_empty() {
            f.render_widget(Paragraph::new("  (this book has no topics)").style(theme.footer), row_rect(body, 0));
        }
    }

    fn render_reader(&mut self, f: &mut Frame, body: Rect, width: usize, theme: &Theme) {
        self.scroll = self.scroll.min(self.max_scroll());
        let width = (width as u16).min(body.width);
        let column = Rect::new(body.x + (body.width - width) / 2, body.y, width, body.height);
        for (k, line) in self.lines.iter().skip(self.scroll).take(self.body_height).enumerate() {
            f.render_widget(Paragraph::new(render_line(line, theme)), row_rect(column, k));
        }
        self.highlight_matches(f, column, theme);
        // The ruler: faint lines one column outside each edge of the text.
        if self.ruler && column.x >= body.x + 2 {
            let right = column.x + width + 1;
            for y in body.y..body.y + body.height {
                f.buffer_mut().set_string(column.x - 2, y, "│", theme.rule);
                if right < body.x + body.width {
                    f.buffer_mut().set_string(right, y, "│", theme.rule);
                }
            }
        }
        // Bookmarked lines get a star in the margin, two columns left of the text (on the ruler
        // when it's shown).
        if column.x >= body.x + 2 {
            for (_, k) in self.visible_bookmarks() {
                let gutter = Rect::new(column.x - 2, column.y + k as u16, 1, 1);
                f.render_widget(Paragraph::new(BOOKMARK_MARK).style(theme.header), gutter);
            }
        }
        if self.lines.is_empty() {
            f.render_widget(Paragraph::new("(This topic has no text.)").style(theme.footer), row_rect(column, 0));
        }
    }

    /// Draws an empty bordered popup centred in `area` and returns its inner area.
    fn popup(f: &mut Frame, area: Rect, theme: &Theme, title: &str, hint: &str, width: usize, height: usize) -> Rect {
        let width = width.min(usize::from(area.width)) as u16;
        let height = height.min(usize::from(area.height).saturating_sub(2)).max(3).min(usize::from(area.height)) as u16;
        let rect = Rect::new(area.x + (area.width - width) / 2, area.y + (area.height - height) / 2, width, height);
        let block = Block::bordered()
            .title(format!(" {title} "))
            .title_bottom(Line::from(format!(" {hint} ")).centered())
            .border_style(theme.popup_border)
            .style(theme.popup);
        let inner = block.inner(rect);
        f.render_widget(Clear, rect);
        f.render_widget(block, rect);
        inner
    }

    fn render_options(&self, f: &mut Frame, area: Rect, theme: &Theme, sel: usize) {
        let inner = Self::popup(f, area, theme, "Options", "↑↓ select · ←→ change · Esc/o close", 46, OPTIONS.len() + 2);
        let width = usize::from(inner.width);
        let spread = |left: &str, right: &str| {
            let pad = width.saturating_sub(left.chars().count() + right.chars().count());
            format!("{left}{}{right}", " ".repeat(pad))
        };
        let check = |on: bool| if on { "x" } else { " " };
        // In a short window the menu scrolls to keep the highlighted entry in view.
        let top = (sel + 1).saturating_sub(usize::from(inner.height));
        for (i, opt) in OPTIONS.iter().enumerate().skip(top) {
            let text = match opt {
                Opt::Theme => spread(" Theme", &format!("‹ {} › ", self.themes[self.theme].name)),
                Opt::TextWidth => spread(" Text width", &format!("‹ {} › ", TEXT_WIDTHS[self.text_width].2)),
                Opt::LineSpacing => {
                    spread(" Line spacing", &format!("‹ {} › ", if self.double_spacing { "Double" } else { "Single" }))
                }
                Opt::Ruler => format!(" [{}] Visual ruler", check(self.ruler)),
                Opt::HidePageMarkers => format!(" [{}] Hide page markers", check(self.hide_page_markers)),
                Opt::DataFolder => {
                    let shown = cut_end(&self.data_folder, width.saturating_sub(16).max(1));
                    spread(" Data folder", &format!("{shown} › "))
                }
                Opt::About => spread(" About ORC-TUI", "› "),
            };
            let style = if i == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            f.render_widget(Paragraph::new(text).style(style), row_rect(inner, i - top));
        }
    }

    fn render_picker(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let name_width = self.themes.iter().map(|t| t.name.chars().count()).max().unwrap_or(10);
        let swatch_width = self.themes.iter().map(|t| t.swatch.len() * 2).max().unwrap_or(0).max(18);
        let width = (name_width + swatch_width + 7).max(44);
        let inner = Self::popup(f, area, theme, "Theme", "↑↓ preview · Enter save · Esc cancel", width, self.themes.len() + 2);

        let visible = usize::from(inner.height).max(1);
        let sel = self.theme;
        let Some(Overlay::Themes { top, .. }) = self.overlay.as_mut() else { return };
        follow(sel, visible, top);
        for (k, i) in (*top..self.themes.len()).take(visible).enumerate() {
            let t = &self.themes[i];
            let mut spans = vec![Span::raw(format!(" {:<name_width$}  ", t.name))];
            if t.swatch.is_empty() {
                spans.push(Span::styled("terminal colours", theme.footer));
            } else {
                spans.extend(t.swatch.iter().map(|&c| Span::styled("██", Style::new().fg(c))));
            }
            let style = if i == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            f.render_widget(Paragraph::new(Line::from(spans)).style(style), row_rect(inner, k));
        }
    }

    /// Paragraphs of the About dialog: (text, style kind) where kind 0 = heading, 1 = body,
    /// 2 = muted detail.
    fn about_text(&self) -> Vec<(String, u8)> {
        let settings = settings::path().map(|p| display_path(&p)).unwrap_or_else(|| "(no config folder)".into());
        vec![
            (format!("ORC-TUI {}", env!("CARGO_PKG_VERSION")), 0),
            ("An unofficial, third-party reader for the data files of the Objectivism Research CD-ROM.".into(), 1),
            (
                "ORC-TUI is not affiliated with, endorsed by or supported by the publishers of the Objectivism \
                 Research CD-ROM or the copyright holders of its content."
                    .into(),
                1,
            ),
            (
                "It contains none of the CD's content and does not replace the original product. It reads the \
                 data files (OBJ.aaa and CNT.IDX) from your own copy of the CD; all texts remain the property \
                 of their copyright holders."
                    .into(),
                1,
            ),
            (format!("Data: {}", self.title_path), 2),
            (format!("Settings: {settings}"), 2),
            ("Written in Rust with ratatui.".into(), 2),
        ]
    }

    fn render_about(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        // Wrap to the popup's text column: 2 border columns plus 2 columns of padding each side.
        let width = usize::from(area.width).saturating_sub(4).clamp(24, 66);
        let text_width = width - 6;
        let mut lines: Vec<(String, Style)> = vec![(String::new(), theme.popup)];
        let mut prev_kind = None;
        for (text, kind) in self.about_text() {
            let style = match kind {
                0 => theme.popup.patch(theme.header),
                1 => theme.popup,
                _ => theme.popup.patch(theme.footer),
            };
            // Blank line between paragraphs; the muted detail lines stay together.
            if prev_kind.is_some() && !(kind == 2 && prev_kind == Some(2)) {
                lines.push((String::new(), theme.popup));
            }
            prev_kind = Some(kind);
            lines.extend(wrap_plain(&text, text_width).into_iter().map(|l| (l, style)));
        }
        lines.push((String::new(), theme.popup));

        let fits = lines.len() + 2 <= usize::from(area.height).saturating_sub(2);
        let hint = if fits { "Esc close" } else { "↑↓ scroll · Esc close" };
        let inner = Self::popup(f, area, theme, "About ORC-TUI", hint, width, lines.len() + 2);
        let visible = usize::from(inner.height).max(1);
        let Some(Overlay::About { scroll, .. }) = self.overlay.as_mut() else { return };
        *scroll = (*scroll).min(lines.len().saturating_sub(visible));
        for (k, (text, style)) in lines.iter().skip(*scroll).take(visible).enumerate() {
            f.render_widget(Paragraph::new(format!("  {text}")).style(*style), row_rect(inner, k));
        }
    }

    /// Lines of the help window for a text column `width` wide: a heading per section, then each
    /// shortcut with its keys in a column on the left (or on a line of their own when narrow).
    fn help_lines(theme: &Theme, width: usize) -> Vec<Line<'static>> {
        let heading = theme.popup.patch(theme.folder).add_modifier(Modifier::BOLD);
        let keys_style = theme.popup.patch(theme.header);
        let key_width = HELP.iter().flat_map(|(_, rows)| rows.iter().map(|(k, _)| k.chars().count())).max().unwrap_or(0) + 2;
        let side_by_side = width >= key_width + 24;
        let mut lines = vec![Line::default()];
        for (i, (section, rows)) in HELP.iter().enumerate() {
            if i > 0 {
                lines.push(Line::default());
            }
            lines.push(Line::styled(*section, heading));
            for (keys, what) in rows.iter() {
                if side_by_side {
                    for (j, text) in wrap_plain(what, width - key_width).into_iter().enumerate() {
                        let keys = if j == 0 { *keys } else { "" };
                        lines.push(Line::from(vec![
                            Span::styled(format!("{keys:<key_width$}"), keys_style),
                            Span::styled(text, theme.popup),
                        ]));
                    }
                } else {
                    lines.push(Line::styled(*keys, keys_style));
                    lines.extend(wrap_plain(what, width.saturating_sub(2).max(1)).into_iter().map(|t| Line::styled(format!("  {t}"), theme.popup)));
                }
            }
        }
        lines.push(Line::default());
        lines
    }

    fn render_help(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        // Like About: 2 border columns plus 2 columns of padding each side.
        let width = usize::from(area.width).saturating_sub(4).clamp(24, 96);
        let lines = Self::help_lines(theme, width - 6);
        let fits = lines.len() + 2 <= usize::from(area.height).saturating_sub(2);
        let hint = if fits { "Esc close" } else { "↑↓ PgUp PgDn scroll · Esc close" };
        let inner = Self::popup(f, area, theme, "Keys and mouse", hint, width, lines.len() + 2);
        let visible = usize::from(inner.height).max(1);
        let Some(Overlay::Help { scroll }) = self.overlay.as_mut() else { return };
        *scroll = (*scroll).min(lines.len().saturating_sub(visible));
        for (k, line) in lines.into_iter().skip(*scroll).take(visible).enumerate() {
            let mut spans = vec![Span::raw("  ")];
            spans.extend(line.spans);
            f.render_widget(Paragraph::new(Line::from(spans)).style(theme.popup), row_rect(inner, k));
        }
    }

    fn open_about(&mut self, from_options: bool) {
        self.overlay = Some(Overlay::About { scroll: 0, from_options });
    }

    /// Closes the About dialog, returning to the options menu if it was opened from there.
    fn close_about(&mut self) {
        let from_options = matches!(self.overlay, Some(Overlay::About { from_options: true, .. }));
        self.overlay = from_options.then_some(Overlay::Options { sel: option_index(Opt::About) });
    }

    fn relayout(&mut self, width: usize) {
        // Keep the same text at the top when the terminal is resized or page markers toggled.
        let anchor = self.pending_anchor.take().or_else(|| (!self.lines.is_empty()).then(|| self.current_anchor()));
        self.lines = reader_lines(self.title, &self.paragraphs, width, self.hide_page_markers, self.double_spacing);
        self.layout_width = Some(width);
        self.scroll = anchor.map_or(0, |a| self.line_of(a));
        self.placed = anchor.map(|a| (self.scroll, a));
        if self.pending_context > 0 {
            self.scroll = self.scroll.saturating_sub(self.pending_context);
            self.pending_context = 0;
            self.placed = None;
        }
    }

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

    fn open_picker(&mut self, from_options: bool) {
        self.overlay = Some(Overlay::Themes { original: self.theme, top: 0, from_options });
    }

    /// Where the theme picker goes when it closes: back to the options menu, or nowhere.
    fn after_picker(&mut self) {
        let from_options = matches!(self.overlay, Some(Overlay::Themes { from_options: true, .. }));
        self.overlay = from_options.then_some(Overlay::Options { sel: option_index(Opt::Theme) });
    }

    /// Closes the picker, keeping the highlighted theme and saving it.
    fn commit_picker(&mut self) {
        self.after_picker();
        let name = self.themes[self.theme].name.clone();
        self.settings.set("theme", &name);
        self.status = Some(match self.settings.save() {
            Ok(path) => (format!("Theme \"{name}\" saved to {}", display_path(&path)), false),
            Err(e) => (format!("Couldn't save settings: {e}"), true),
        });
    }

    /// Closes the picker and restores the theme that was active before it opened.
    fn cancel_picker(&mut self) {
        if let Some(Overlay::Themes { original, .. }) = self.overlay {
            self.theme = original;
        }
        self.after_picker();
    }

    /// Saves one setting, reporting a failure in the footer.
    fn save_setting(&mut self, key: &str, value: &str) {
        self.settings.set(key, value);
        if let Err(e) = self.settings.save() {
            self.status = Some((format!("Couldn't save settings: {e}"), true));
        }
    }

    /// Width of the reading column for a terminal `term_width` columns wide.
    fn reader_width(&self, term_width: u16) -> usize {
        let available = usize::from(term_width).saturating_sub(4);
        TEXT_WIDTHS[self.text_width].1.map_or(available, |w| w.min(available))
    }

    fn toggle_page_markers(&mut self) {
        self.hide_page_markers = !self.hide_page_markers;
        self.save_setting("hide_page_markers", if self.hide_page_markers { "true" } else { "false" });
        // Re-wrap the open chapter; relayout keeps the same text at the top.
        self.layout_width = None;
    }

    /// Steps through the themes (wrapping round) from the options menu, and saves the choice.
    fn cycle_theme(&mut self, delta: isize) {
        let n = self.themes.len() as isize;
        self.theme = (self.theme as isize + delta).rem_euclid(n) as usize;
        let name = self.themes[self.theme].name.clone();
        self.save_setting("theme", &name);
    }

    /// Steps through the text widths (wrapping round); the reader re-wraps when next drawn.
    fn cycle_text_width(&mut self, delta: isize) {
        let n = TEXT_WIDTHS.len() as isize;
        self.text_width = (self.text_width as isize + delta).rem_euclid(n) as usize;
        self.save_setting("text_width", TEXT_WIDTHS[self.text_width].0);
    }

    fn toggle_line_spacing(&mut self) {
        self.double_spacing = !self.double_spacing;
        self.save_setting("line_spacing", if self.double_spacing { "double" } else { "single" });
        self.layout_width = None;
    }

    fn toggle_ruler(&mut self) {
        self.ruler = !self.ruler;
        self.save_setting("ruler", if self.ruler { "true" } else { "false" });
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
    fn on_key(&mut self, k: KeyEvent) -> bool {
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
    fn on_mouse(&mut self, m: MouseEvent) {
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

    fn open_row(&mut self) {
        let Some(row) = self.rows.get(self.row_sel) else { return };
        if row.kind == '+' {
            let id = row.id.clone();
            if !self.collapsed.remove(&id) {
                self.collapsed.insert(id);
            }
            self.rebuild_rows();
            return;
        }
        let (group, label) = (row.group.clone(), row.label.clone());
        self.open_book(&group, &label);
    }

    /// Shows a book's chapter list. Returns false if the title has no such group.
    fn open_book(&mut self, group: &str, label: &str) -> bool {
        let Some(g) = self.title.group(group) else { return false };
        self.book_group = g.name.clone();
        self.book_label = label.to_string();
        self.chapters = (g.first..=g.last).filter(|&n| self.title.topic(n).is_some()).collect();
        self.chapter_sel = 0;
        self.chapter_top = 0;
        self.view = View::Chapters;
        true
    }

    /// The library label of the book backed by `group`, or the group name if it isn't listed.
    fn label_for(&self, group: &str) -> String {
        fn find(entries: &[LibraryEntry], group: &str) -> Option<String> {
            entries.iter().find_map(|e| {
                if e.kind != '+' && e.group.eq_ignore_ascii_case(group) {
                    Some(e.label.clone())
                } else {
                    find(&e.children, group)
                }
            })
        }
        find(&self.library, group).unwrap_or_else(|| group.to_string())
    }

    /// The text position at the top of line `line`: the first word on it, or on the next line
    /// that has words (blank lines have none).
    fn anchor_at(&self, line: usize) -> Anchor {
        let after = self.lines.iter().skip(line).find_map(|l| l.anchor);
        let before = || self.lines.iter().take(line).rev().find_map(|l| l.anchor);
        after.or_else(before).unwrap_or((0, 0))
    }

    /// The furthest the reader scrolls: until the last line is the top one, so a place near the
    /// end of a chapter (a bookmark, a match, the saved place) can be shown at the top too.
    fn max_scroll(&self) -> usize {
        self.lines.len().saturating_sub(1)
    }

    /// The line of the open chapter containing `anchor`.
    fn line_of(&self, anchor: Anchor) -> usize {
        line_of(self.lines.iter().map(|l| l.anchor), anchor)
    }

    /// The reading position: the pending one if the chapter hasn't been laid out yet, the word
    /// the view was placed on if it hasn't been scrolled since, else the first word on screen.
    fn current_anchor(&self) -> Anchor {
        if let Some(a) = self.pending_anchor {
            return a;
        }
        match self.placed {
            Some((scroll, a)) if scroll == self.scroll => a,
            _ => self.anchor_at(self.scroll),
        }
    }

    /// The book, chapter and position being read; None outside the reader.
    fn reading_place(&self) -> Option<(String, i32, Anchor)> {
        let &topic = self.chapters.get(self.chapter).filter(|_| self.view == View::Reader)?;
        Some((self.book_group.clone(), topic, self.current_anchor()))
    }

    /// True while reading somewhere other than the place last saved.
    fn place_unsaved(&self) -> bool {
        self.reading_place().is_some_and(|p| self.saved_place.as_ref() != Some(&p))
    }

    /// Records the current book, chapter and position in the settings file. Only done while
    /// reading; failures are ignored since this happens in the background.
    fn save_place(&mut self) {
        let Some(place) = self.reading_place() else { return };
        if self.saved_place.as_ref() == Some(&place) {
            return;
        }
        let (book, topic, (paragraph, word)) = &place;
        self.settings.set("last_book", book);
        self.settings.set("last_topic", &topic.to_string());
        self.settings.set("last_paragraph", &paragraph.to_string());
        self.settings.set("last_word", &word.to_string());
        self.settings.remove("last_position"); // older versions stored a fraction
        let _ = self.settings.save();
        self.saved_place = Some(place);
    }

    /// The saved place, if it still exists in this title: (group, topic number, position).
    fn saved_place(&self) -> Option<(String, i32, Anchor)> {
        let group = self.title.group(self.settings.get("last_book")?)?;
        let topic: i32 = self.settings.get("last_topic")?.parse().ok()?;
        if topic < group.first || topic > group.last || self.title.topic(topic).is_none() {
            return None;
        }
        let num = |k: &str| self.settings.get(k).and_then(|v| v.parse().ok()).unwrap_or(0);
        Some((group.name.clone(), topic, (num("last_paragraph"), num("last_word"))))
    }

    /// Returns to the saved place (the `m` key).
    fn resume(&mut self) {
        let Some((group, topic, anchor)) = self.saved_place() else {
            self.status = Some(("No saved place yet; it's recorded as you read.".into(), false));
            return;
        };
        self.go_to(&group, topic, anchor);
    }

    /// Opens a book at a chapter, scrolled to a text position. Returns false if the book or
    /// chapter isn't in this title.
    fn go_to(&mut self, group: &str, topic: i32, anchor: Anchor) -> bool {
        let label = self.label_for(group);
        let Some(g) = self.title.group(group) else { return false };
        if topic < g.first || topic > g.last || self.title.topic(topic).is_none() {
            return false;
        }
        self.open_book(group, &label);
        let Some(index) = self.chapters.iter().position(|&t| t == topic) else { return false };
        self.open_chapter(index as i64);
        self.chapter_sel = index;
        self.pending_anchor = Some(anchor);
        // Highlight the book in the library so Esc lands on it.
        if let Some(i) = self.book_row(group) {
            self.row_sel = i;
        }
        true
    }

    /// The library row of a book, first opening any collapsed folders it is in.
    fn book_row(&mut self, group: &str) -> Option<usize> {
        /// Pushes onto `path` the folders holding the book, outermost first; false if not found.
        fn folders(entries: &[LibraryEntry], group: &str, path: &mut Vec<String>) -> bool {
            entries.iter().any(|e| {
                if e.kind != '+' {
                    return e.group.eq_ignore_ascii_case(group);
                }
                path.push(e.id.clone());
                if folders(&e.children, group, path) {
                    return true;
                }
                path.pop();
                false
            })
        }
        let mut path = Vec::new();
        if folders(&self.library, group, &mut path) {
            let mut opened = false;
            for id in &path {
                opened |= self.collapsed.remove(id);
            }
            if opened {
                self.rebuild_rows();
            }
        }
        self.rows.iter().position(|r| r.kind != '+' && r.group.eq_ignore_ascii_case(group))
    }

    /// Bookmarks of the open chapter whose line is on screen: (index in the list, screen row).
    fn visible_bookmarks(&self) -> Vec<(usize, usize)> {
        if self.view != View::Reader || self.chapters.is_empty() || self.lines.is_empty() {
            return Vec::new();
        }
        let topic = self.chapters[self.chapter];
        let mut out: Vec<(usize, usize)> = self
            .bookmarks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.topic == topic && b.book.eq_ignore_ascii_case(&self.book_group))
            .map(|(i, b)| (i, self.line_of(b.anchor)))
            .filter(|&(_, l)| l >= self.scroll && l < self.scroll + self.body_height)
            .map(|(i, l)| (i, l - self.scroll))
            .collect();
        out.sort_by_key(|&(_, row)| row);
        out
    }

    /// The text of the first line on screen that has some, minus page markers, for the list.
    fn excerpt(&self) -> String {
        const MAX: usize = 80;
        let text = self.lines.iter().skip(self.scroll).find_map(|l| {
            let t: String = l.runs.iter().filter(|r| !r.page_marker).map(|r| r.text.as_str()).collect();
            let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
            (!t.is_empty()).then_some(t)
        });
        let text = text.unwrap_or_default();
        if text.chars().count() > MAX {
            format!("{}…", text.chars().take(MAX).collect::<String>().trim_end())
        } else {
            text
        }
    }

    /// The `b` key while reading: removes the bookmark whose star is showing (the one nearest
    /// the top if there are several), or bookmarks the top of the screen.
    fn toggle_bookmark(&mut self) {
        if self.chapters.is_empty() {
            return;
        }
        if let Some(&(index, _)) = self.visible_bookmarks().first() {
            self.bookmarks.remove(index);
            self.status = Some(match bookmarks::save(&self.bookmarks) {
                Ok(()) => ("Bookmark removed".into(), false),
                Err(e) => (format!("Couldn't save bookmarks: {e}"), true),
            });
            return;
        }
        let mark = Bookmark {
            book: self.book_group.clone(),
            topic: self.chapters[self.chapter],
            anchor: self.current_anchor(),
            excerpt: self.excerpt(),
        };
        self.bookmarks.insert(0, mark);
        self.status = Some(match bookmarks::save(&self.bookmarks) {
            Ok(()) => ("Bookmark added; press b in the library to see your bookmarks".into(), false),
            Err(e) => (format!("Couldn't save bookmarks: {e}"), true),
        });
    }

    fn remove_bookmark(&mut self, index: usize) {
        if index >= self.bookmarks.len() {
            return;
        }
        self.bookmarks.remove(index);
        if let Err(e) = bookmarks::save(&self.bookmarks) {
            self.status = Some((format!("Couldn't save bookmarks: {e}"), true));
        }
    }

    /// Opens the bookmarks list with its books closed (unless there is only one).
    fn open_bookmarks(&mut self) {
        let order = bookmark_order(&self.library, &self.bookmarks);
        self.bookmark_tree = Tree::default();
        self.bookmark_tree.open_single(&bookmark_keys(&self.bookmarks, &order));
        self.overlay = Some(Overlay::Bookmarks);
    }

    fn open_bookmark(&mut self, index: usize) {
        let Some(b) = self.bookmarks.get(index).cloned() else { return };
        self.overlay = None;
        if !self.go_to(&b.book, b.topic, b.anchor) {
            self.status = Some(("That bookmark's book or chapter isn't in this title".into(), true));
        }
    }

    /// The 1-based line a bookmark is on when its chapter is shown `width` columns wide, matching
    /// the reader's footer. Chapter layouts are cached until a layout setting changes.
    fn bookmark_line_number(&mut self, b: &Bookmark, width: usize) -> usize {
        let key = (width, self.hide_page_markers, self.double_spacing);
        if self.anchor_cache.key != key {
            self.anchor_cache = AnchorCache { key, chapters: HashMap::new() };
        }
        let (title, hide, double) = (self.title, self.hide_page_markers, self.double_spacing);
        let anchors = self.anchor_cache.chapters.entry(b.topic).or_insert_with(|| {
            reader_lines(title, &title.text(b.topic), width, hide, double).into_iter().map(|l| l.anchor).collect()
        });
        line_of(anchors.iter().copied(), b.anchor) + 1
    }

    /// Opens the find prompt for the current screen: the library searches ticked books, the
    /// chapter list ticked chapters of its book, and the reader the chapter being read.
    fn open_find(&mut self) {
        match self.view {
            View::Library => {
                if self.find.scope != FindScope::Library || self.find.items.is_empty() {
                    fn books(entries: &[LibraryEntry], title: &Title, out: &mut Vec<FindItem>) {
                        for e in entries {
                            if e.kind != '+' {
                                if let Some(g) = title.group(&e.group) {
                                    let topics = (g.first..=g.last).filter(|&n| title.topic(n).is_some()).collect();
                                    out.push(FindItem { label: e.label.clone(), group: g.name.clone(), topics, checked: true });
                                }
                            }
                            books(&e.children, title, out);
                        }
                    }
                    let mut items = Vec::new();
                    books(&self.library, self.title, &mut items);
                    self.find.items = items;
                    self.find.sel = 0;
                    self.find.top = 0;
                }
                self.find.scope = FindScope::Library;
            }
            View::Chapters => {
                if self.find.scope != FindScope::Book || !self.find.book.eq_ignore_ascii_case(&self.book_group) {
                    self.find.items = self
                        .chapters
                        .iter()
                        .map(|&t| FindItem {
                            label: self.title.topic(t).map(chapter_label).unwrap_or_default(),
                            group: self.book_group.clone(),
                            topics: vec![t],
                            checked: true,
                        })
                        .collect();
                    self.find.sel = self.chapter_sel;
                    self.find.top = 0;
                    self.find.book = self.book_group.clone();
                }
                self.find.scope = FindScope::Book;
            }
            View::Reader => {
                self.find.scope = FindScope::Chapter;
                self.find.items.clear();
            }
        }
        self.find.message = None;
        self.find.query.cursor = self.find.query.len();
        self.overlay = Some(Overlay::Find);
    }

    /// Keys in the find prompt. Typing edits the query; arrows move through the checklist, Tab
    /// ticks the highlighted entry and moves down (Shift+Tab up), and Alt+letters set options.
    fn on_find_key(&mut self, k: KeyEvent) {
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        match k.code {
            KeyCode::Esc => {
                self.overlay = None;
                return;
            }
            KeyCode::Enter => return self.run_search(),
            _ => {}
        }
        let p = &mut self.find;
        let last = p.items.len().saturating_sub(1);
        match k.code {
            KeyCode::Up => p.sel = p.sel.saturating_sub(1),
            KeyCode::Down => p.sel = (p.sel + 1).min(last),
            KeyCode::PageUp => p.sel = p.sel.saturating_sub(10),
            KeyCode::PageDown => p.sel = (p.sel + 10).min(last),
            KeyCode::Tab | KeyCode::BackTab => {
                if let Some(item) = p.items.get_mut(p.sel) {
                    item.checked = !item.checked;
                }
                p.sel = if k.code == KeyCode::Tab { (p.sel + 1).min(last) } else { p.sel.saturating_sub(1) };
            }
            KeyCode::Char(c) if alt && !types_char(&k) => match c.to_ascii_lowercase() {
                'c' => p.opts.match_case = !p.opts.match_case,
                'w' => p.opts.whole_word = !p.opts.whole_word,
                'a' => {
                    let all = p.items.iter().all(|i| i.checked);
                    p.items.iter_mut().for_each(|i| i.checked = !all);
                }
                _ => {}
            },
            _ => {
                p.query.edit(&k);
            }
        }
        p.message = None;
    }

    /// Runs the prompt's search. A chapter search jumps to the first match at or after the top of
    /// the screen; others show the list of matches.
    fn run_search(&mut self) {
        let p = &self.find;
        if p.query.text.trim().is_empty() {
            self.find.message = Some("Type something to find".into());
            return;
        }
        let targets: Vec<(String, i32)> = match p.scope {
            FindScope::Chapter if !self.chapters.is_empty() => vec![(self.book_group.clone(), self.chapters[self.chapter])],
            FindScope::Chapter => Vec::new(),
            _ => p.items.iter().filter(|i| i.checked).flat_map(|i| i.topics.iter().map(|&t| (i.group.clone(), t))).collect(),
        };
        if targets.is_empty() {
            self.find.message = Some("Nothing is ticked to search in".into());
            return;
        }
        let (hits, truncated) = search::search(self.title, &targets, &p.query.text, p.opts);
        if hits.is_empty() {
            self.find.message = Some("No matches".into());
            return;
        }
        let scope = p.scope;
        let first = if scope == FindScope::Chapter {
            hits.iter().position(|h| self.line_of((h.start.0, h.start.1)) >= self.scroll).unwrap_or(0)
        } else {
            0
        };
        let mut tree = Tree::default();
        tree.open_single(&hit_keys(&hits));
        self.search = Some(SearchResults { scope, query: p.query.text.trim().to_string(), hits, truncated, current: 0, tree });
        if scope == FindScope::Chapter {
            self.overlay = None;
            self.go_to_hit(first);
        } else {
            self.overlay = Some(Overlay::Results);
        }
    }

    /// Shows match `i`: scrolls to it if it's in the open chapter and off screen, otherwise opens
    /// its chapter, keeping a couple of lines above it.
    fn go_to_hit(&mut self, i: usize) {
        let Some(s) = &mut self.search else { return };
        let Some(h) = s.hits.get(i).cloned() else { return };
        s.current = i;
        let progress = format!("Match {} of {}{}", i + 1, s.hits.len(), if s.truncated { "+" } else { "" });
        let then = if s.scope == FindScope::Chapter { "Esc ends search" } else { "f results" };
        let anchor = (h.start.0, h.start.1);
        let in_open_chapter = self.view == View::Reader
            && !self.lines.is_empty()
            && self.chapters.get(self.chapter) == Some(&h.topic)
            && self.book_group.eq_ignore_ascii_case(&h.group);
        if in_open_chapter {
            let line = self.line_of(anchor);
            if line < self.scroll || line >= self.scroll + self.body_height {
                self.scroll = line.saturating_sub(MATCH_CONTEXT);
                self.placed = None;
            }
        } else if self.go_to(&h.group, h.topic, anchor) {
            self.pending_context = MATCH_CONTEXT;
        }
        self.status = Some((format!("{progress} · n/N next/prev · {then}"), false));
    }

    /// The next (1) or previous (-1) match, wrapping around.
    fn next_match(&mut self, delta: isize) {
        let Some(s) = &self.search else { return };
        let n = s.hits.len() as isize;
        let i = (s.current as isize + delta).rem_euclid(n.max(1)) as usize;
        self.go_to_hit(i);
    }

    /// Highlights the last search's matches on screen; the current match stands out.
    fn highlight_matches(&self, f: &mut Frame, column: Rect, theme: &Theme) {
        let Some(s) = &self.search else { return };
        let Some(&topic) = self.chapters.get(self.chapter) else { return };
        let hits: Vec<(usize, &Hit)> = s
            .hits
            .iter()
            .enumerate()
            .filter(|(_, h)| h.topic == topic && h.group.eq_ignore_ascii_case(&self.book_group))
            .collect();
        if hits.is_empty() {
            return;
        }
        let other = Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED).patch(theme.link);
        let buf = f.buffer_mut();
        let mut paint = |row: usize, from: u16, to: u16, style: Style| {
            let to = to.min(column.width);
            if from < to {
                buf.set_style(Rect::new(column.x + from, column.y + row as u16, to - from, 1), style);
            }
        };
        for (row, line) in self.lines.iter().skip(self.scroll).take(self.body_height).enumerate() {
            for (wi, wp) in line.words.iter().enumerate() {
                let (para, word) = wp.anchor;
                for &(index, h) in &hits {
                    if para != h.start.0 || word < h.start.1 || word > h.last.1 {
                        continue;
                    }
                    let style = if index == s.current { theme.selected } else { other };
                    // Characters of the match within this word, then within the part on this line.
                    let lo = if word == h.start.1 { h.start.2 } else { 0 };
                    let hi = if word == h.last.1 { h.last.2 + 1 } else { usize::MAX };
                    let (part_lo, part_hi) = (usize::from(wp.offset), usize::from(wp.offset + wp.len));
                    let (a, b) = (lo.max(part_lo), hi.min(part_hi));
                    if a < b {
                        paint(row, wp.col + (a - part_lo) as u16, wp.col + (b - part_lo) as u16, style);
                    }
                    // A phrase continuing to the next word on this line covers the gap too.
                    if hi == usize::MAX && b == part_hi {
                        if let Some(next) = line.words.get(wi + 1) {
                            if next.anchor.0 == para && next.anchor.1 <= h.last.1 {
                                paint(row, wp.col + wp.len, next.col, style);
                            }
                        }
                    }
                }
            }
        }
    }

    fn render_find(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let width = usize::from(area.width).saturating_sub(4).clamp(56, 72);
        let list = !self.find.items.is_empty();
        let rows = 5 + if list { 1 + self.find.items.len() } else { 0 };
        let title = match self.find.scope {
            FindScope::Library => "Find in the library".to_string(),
            FindScope::Book => format!("Find in {}", self.book_label),
            FindScope::Chapter => "Find in this chapter".to_string(),
        };
        let hint = if list { "Enter find · ↑↓ PgUp PgDn Tab tick · Esc cancel" } else { "Enter find · Esc cancel" };
        let inner = Self::popup(f, area, theme, &title, hint, width, rows + 2);
        let muted = theme.popup.patch(theme.footer);
        let p = &mut self.find;

        p.query.render(f, row_rect(inner, 1), "  Find: ", theme.popup.patch(theme.header), theme.popup);
        if let Some(msg) = &p.message {
            f.render_widget(Paragraph::new(format!("        {msg}")).style(theme.popup.patch(theme.error)), row_rect(inner, 2));
        }

        let check = |on: bool| if on { "[x]" } else { "[ ]" };
        let options = Line::from(vec![
            Span::styled(format!("  {} Match case ", check(p.opts.match_case)), theme.popup),
            Span::styled("Alt+C", muted),
            Span::styled(format!("    {} Whole words ", check(p.opts.whole_word)), theme.popup),
            Span::styled("Alt+W", muted),
        ]);
        f.render_widget(Paragraph::new(options), row_rect(inner, 3));
        if !list {
            return;
        }

        let ticked = p.items.iter().filter(|i| i.checked).count();
        let heading = format!("  Search in: {ticked} of {} ticked   (Tab tick · Alt+A all/none)", p.items.len());
        f.render_widget(Paragraph::new(heading).style(muted), row_rect(inner, 5));
        let visible = usize::from(inner.height).saturating_sub(6).max(1);
        follow(p.sel, visible, &mut p.top);
        for (k, i) in (p.top..p.items.len()).take(visible).enumerate() {
            let item = &p.items[i];
            let style = if i == p.sel { theme.popup.patch(theme.selected) } else { theme.popup };
            let text = format!("  {} {}", check(item.checked), item.label);
            f.render_widget(Paragraph::new(text).style(style), row_rect(inner, 6 + k));
        }
    }

    fn render_results(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let Some(s) = &self.search else { return };
        let n = s.hits.len();
        let count = if n == 1 { "1 match".to_string() } else { format!("{n}{} matches", if s.truncated { "+" } else { "" }) };
        let title = format!("{count} for \"{}\"", s.query);
        let keys = hit_keys(&s.hits);
        let rows = s.tree.rows(&keys);
        let width = usize::from(area.width).saturating_sub(4).clamp(50, 90);
        let hint = "→ open · ← close · Enter go · Esc back to search";
        let inner = Self::popup(f, area, theme, &title, hint, width, rows.len() + 2);
        let text_width = usize::from(inner.width).saturating_sub(TREE_ITEM_INDENT + 1);
        let visible = usize::from(inner.height).max(1);
        let sel = s.tree.sel.min(rows.len().saturating_sub(1));
        let mut top = s.tree.top;
        follow(sel, visible, &mut top);
        for (k, &row) in rows.iter().enumerate().skip(top).take(visible) {
            let base = if k == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            let muted = if k == sel { base } else { base.patch(theme.footer) };
            let indent = " ".repeat(TREE_ITEM_INDENT);
            let line = match row {
                TreeRow::Item(i) => {
                    let mut spans = vec![Span::raw(indent)];
                    spans.extend(snippet_spans(&s.hits[i], text_width, muted, base));
                    Line::from(spans)
                }
                // The chapter's name, then as much of the match's snippet as fits.
                TreeRow::Single(i) => {
                    let name: String = self.chapter_name(s.hits[i].topic).chars().take(text_width / 2).collect();
                    let room = text_width.saturating_sub(name.chars().count() + 3);
                    let mut spans = vec![Span::raw(format!("{}{name} — ", " ".repeat(TREE_SINGLE_INDENT)))];
                    spans.extend(snippet_spans(&s.hits[i], room, muted, base));
                    Line::from(spans)
                }
                _ => Line::from(self.tree_group_text(&keys, &s.tree, row, usize::from(inner.width))),
            };
            f.render_widget(Paragraph::new(line).style(base), row_rect(inner, k - top));
        }
        if let Some(s) = &mut self.search {
            s.tree.sel = sel;
            s.tree.top = top;
        }
    }

    fn chapter_name(&self, topic: i32) -> String {
        self.title.topic(topic).map(chapter_label).unwrap_or_else(|| format!("Topic {topic}"))
    }

    /// The text of a book or chapter row in a grouped list, `width` columns wide: ▸ (closed) or
    /// ▾ (open), its name, and at the right how many entries it holds.
    fn tree_group_text(&self, keys: &[(&str, i32)], tree: &Tree, row: TreeRow, width: usize) -> String {
        let (name, count) = match row {
            TreeRow::Book { first, count } => (self.label_for(keys[first].0), count),
            TreeRow::Chapter { first, count } => (self.chapter_name(keys[first].1), count),
            TreeRow::Item(_) | TreeRow::Single(_) => return String::new(),
        };
        let mark = if tree.is_open(keys, row) { "▾" } else { "▸" };
        let lead = format!("{}{mark} ", " ".repeat(1 + 2 * row.depth()));
        let count = format!("{count}  ");
        let room = width.saturating_sub(lead.chars().count() + count.len() + 1);
        let name: String = name.chars().take(room).collect();
        let pad = width.saturating_sub(lead.chars().count() + name.chars().count() + count.len());
        format!("{lead}{name}{}{count}", " ".repeat(pad))
    }

    /// Keys in the data-folder prompt: Enter opens the folder (the app then switches to it), Esc
    /// goes back to the options menu.
    fn on_data_folder_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Esc => self.overlay = Some(Overlay::Options { sel: option_index(Opt::DataFolder) }),
            KeyCode::Enter => match open_data(&self.data_input.text) {
                Ok(data) => {
                    // This browser is dropped on the switch, so write down the reading place now.
                    self.save_place();
                    if let Err(e) = remember_data_folder(&mut self.settings, &data.1) {
                        self.status = Some((format!("Opened, but couldn't remember the folder: {e}"), true));
                    }
                    self.reload = Some(data);
                }
                Err(msg) => self.data_message = Some(msg),
            },
            _ => {
                self.data_input.edit(&k);
                self.data_message = None;
            }
        }
    }

    fn render_data_folder(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let width = usize::from(area.width).saturating_sub(4).clamp(56, 80);
        let inner = Self::popup(f, area, theme, "Data folder", "Enter open · Esc cancel", width, 7);
        self.data_input.render(f, row_rect(inner, 1), "  Folder: ", theme.popup.patch(theme.header), theme.popup);
        if let Some(msg) = &self.data_message {
            f.render_widget(Paragraph::new(format!("  {msg}")).style(theme.popup.patch(theme.error)), row_rect(inner, 2));
        }
        let help = "  The folder containing OBJ.aaa and CNT.IDX; ~ is your home folder.";
        f.render_widget(Paragraph::new(help).style(theme.popup.patch(theme.footer)), row_rect(inner, 4));
    }

    fn render_bookmarks(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let width = usize::from(area.width).saturating_sub(4).clamp(40, 80);
        let n = self.bookmarks.len();
        let title = if n == 0 { "Bookmarks".to_string() } else { format!("Bookmarks ({n})") };
        // Owned, as line numbers below need &mut self.
        let order = bookmark_order(&self.library, &self.bookmarks);
        let owned: Vec<(String, i32)> = order.iter().map(|&i| (self.bookmarks[i].book.clone(), self.bookmarks[i].topic)).collect();
        let keys: Vec<(&str, i32)> = owned.iter().map(|(b, t)| (b.as_str(), *t)).collect();
        let rows = self.bookmark_tree.rows(&keys);
        let height = if n == 0 { 3 } else { rows.len() };
        let hint = if n == 0 { "Esc close" } else { "→ open · ← close · Enter go · Del/r remove · Esc close" };
        let inner = Self::popup(f, area, theme, &title, hint, width, height + 2);
        if n == 0 {
            let msg = "  No bookmarks yet. Press b while reading to add one.";
            f.render_widget(Paragraph::new(msg).style(theme.popup.patch(theme.footer)), row_rect(inner, 1));
            return;
        }
        let visible = usize::from(inner.height).max(1);
        let text_width = usize::from(inner.width).saturating_sub(TREE_ITEM_INDENT + 2);
        // Line numbers as the reader would show them at this terminal width.
        let reader_width = self.reader_width(area.width);
        let sel = self.bookmark_tree.sel.min(rows.len().saturating_sub(1));
        let mut top = self.bookmark_tree.top;
        follow(sel, visible, &mut top);
        self.bookmark_tree.sel = sel;
        self.bookmark_tree.top = top;
        for (k, &row) in rows.iter().enumerate().skip(top).take(visible) {
            let base = if k == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            let Some(i) = row.entry() else {
                let text = self.tree_group_text(&keys, &self.bookmark_tree, row, usize::from(inner.width));
                f.render_widget(Paragraph::new(text).style(base), row_rect(inner, k - top));
                continue;
            };
            let b = self.bookmarks[order[i]].clone();
            let line = match self.title.topic(b.topic) {
                Some(_) => format!("line {}", self.bookmark_line_number(&b, reader_width)),
                None => String::new(),
            };
            // A chapter's only bookmark: the chapter's name and the line, as the excerpt mostly
            // repeats the chapter's title.
            if let TreeRow::Single(_) = row {
                let name: String = self.chapter_name(b.topic).chars().take(text_width.saturating_sub(line.len() + 2)).collect();
                let pad = text_width.saturating_sub(name.chars().count() + line.chars().count());
                let text = format!("{}{name}{}{line}  ", " ".repeat(TREE_SINGLE_INDENT), " ".repeat(pad + 2));
                f.render_widget(Paragraph::new(text).style(base), row_rect(inner, k - top));
                continue;
            }
            // Cut long excerpts at a word-ish boundary with an ellipsis.
            let room = text_width.saturating_sub(line.chars().count() + 4);
            let excerpt = if b.excerpt.chars().count() > room {
                let cut: String = b.excerpt.chars().take(room.saturating_sub(1)).collect();
                format!("{}…", cut.trim_end().trim_end_matches('…'))
            } else {
                b.excerpt.clone()
            };
            let excerpt = if excerpt.is_empty() { String::new() } else { format!("“{excerpt}”") };
            let pad = text_width.saturating_sub(excerpt.chars().count() + line.chars().count());
            let text = format!("{}{excerpt}{}{line}  ", " ".repeat(TREE_ITEM_INDENT), " ".repeat(pad));
            let muted = if k == sel { base } else { base.patch(theme.footer) };
            f.render_widget(Paragraph::new(text).style(muted), row_rect(inner, k - top));
        }
    }

    /// Opens a closed folder (an open one is left alone) or opens a book.
    fn expand_row(&mut self) {
        let Some(row) = self.rows.get(self.row_sel) else { return };
        if row.kind != '+' {
            self.open_row();
        } else if self.collapsed.remove(&row.id) {
            self.rebuild_rows();
        }
    }

    /// On a book, jumps to its folder; on an open folder, collapses it.
    fn collapse_row(&mut self) {
        let Some(row) = self.rows.get(self.row_sel) else { return };
        if row.kind == '+' && row.has_children && !self.collapsed.contains(&row.id) {
            self.collapsed.insert(row.id.clone());
            self.rebuild_rows();
            return;
        }
        let depth = row.depth;
        if let Some(parent) = (0..self.row_sel).rev().find(|&i| self.rows[i].depth < depth) {
            self.row_sel = parent;
        }
    }

    /// Opens chapter `index` of the open book; returns false if there is no such chapter.
    fn open_chapter(&mut self, index: i64) -> bool {
        let Ok(index) = usize::try_from(index) else { return false };
        let Some(&topic) = self.chapters.get(index) else { return false };
        self.chapter = index;
        self.paragraphs = self.title.text(topic);
        self.lines.clear();
        self.layout_width = None;
        self.scroll = 0;
        self.pending_anchor = None;
        self.pending_context = 0;
        self.placed = None;
        self.view = View::Reader;
        true
    }
}

/// Runs the app: finds the data (or asks for it), then the browser. Opening other data from the
/// options menu restarts the browser on it.
pub fn run() -> io::Result<()> {
    settings::move_old_config();
    let mut terminal = ratatui::init();
    // ratatui's panic hook restores the screen; mouse reporting must be switched off too, or
    // after a crash the shell fills with escape codes whenever the mouse moves.
    let restore_screen = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        restore_screen(info);
    }));
    let result = execute!(io::stdout(), EnableMouseCapture).and_then(|()| run_app(&mut terminal));
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

fn run_app(terminal: &mut DefaultTerminal) -> io::Result<()> {
    let settings = Settings::load();
    let mut data = data_search_folders(&settings)
        .filter_map(|f| library::locate_title(&f))
        .find_map(|loc| Title::open(&loc.title).ok().map(|t| (t, loc)));
    let mut status = None;
    loop {
        let (title, loc) = match data.take() {
            Some(d) => d,
            None => match locate_screen(terminal)? {
                Some(d) => d,
                None => return Ok(()),
            },
        };
        let library = library::load_library(&loc, &title);
        let mut browser = Browser::new(&title, &loc.title, library, Settings::load());
        if status.is_some() {
            browser.status = status.take();
        }
        match browse(terminal, &mut browser)? {
            Some(next) => {
                let opened = (format!("Opened {}", display_path(&next.1.title)), false);
                status = Some(browser.status.take().unwrap_or(opened));
                data = Some(next);
            }
            None => return Ok(()),
        }
    }
}

/// The browser's event loop. Returns other data to switch to, or None to quit.
fn browse(terminal: &mut DefaultTerminal, browser: &mut Browser) -> io::Result<Option<(Title, TitleLocation)>> {
    // When the last event that wasn't plain mouse movement came in.
    let mut last_event = Instant::now();
    let mut redraw = true;
    loop {
        if redraw {
            terminal.draw(|f| browser.render(f))?;
        }
        // Once the reading place has stayed put for a moment, save it.
        if browser.place_unsaved() && !event::poll(SAVE_PLACE_AFTER.saturating_sub(last_event.elapsed()))? {
            browser.save_place();
            continue;
        }
        let event = event::read()?;
        // Mouse movement is reported constantly but changes nothing on screen, so it neither
        // redraws nor delays saving the place.
        if let Event::Mouse(m) = event {
            if m.kind == MouseEventKind::Moved {
                browser.on_mouse(m);
                redraw = false;
                continue;
            }
        }
        redraw = true;
        last_event = Instant::now();
        match event {
            // Windows also reports key releases; only act on presses.
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if browser.on_key(k) {
                    return Ok(None);
                }
            }
            Event::Mouse(m) => browser.on_mouse(m),
            _ => {}
        }
        if let Some(next) = browser.reload.take() {
            return Ok(Some(next));
        }
    }
}

/// Shown when the data can't be found: asks for its folder until it opens (remembering the
/// choice) or the user quits with Esc.
fn locate_screen(terminal: &mut DefaultTerminal) -> io::Result<Option<(Title, TitleLocation)>> {
    let mut settings = Settings::load();
    let (themes, current) = load_themes(&settings);
    let theme = &themes[current];
    let searched: Vec<String> = data_search_folders(&settings).map(|p| display_path(&p)).collect();
    let mut input = TextInput::new(settings.get("data_folder").unwrap_or_default());
    let mut message: Option<String> = None;
    loop {
        terminal.draw(|f| {
            let area = f.area();
            if too_small(f, theme.base) {
                return;
            }
            f.render_widget(Block::new().style(theme.base), area);
            let [header, rule1, body, rule2, footer] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(area);
            let rule = "─".repeat(usize::from(area.width));
            f.render_widget(Paragraph::new(format!(" {APP_NAME} · Locate your ORC data")).style(theme.header), header);
            unofficial_tag(f, header, APP_NAME.len() + 24, theme);
            f.render_widget(Paragraph::new(rule.as_str()).style(theme.rule), rule1);
            f.render_widget(Paragraph::new(rule.as_str()).style(theme.rule), rule2);
            f.render_widget(Paragraph::new(" Enter open  Esc quit").style(theme.footer), footer);

            let width = usize::from(body.width).saturating_sub(4).min(MAX_PROSE_WIDTH);
            let column = Rect::new(body.x + 2, body.y + 1, width as u16, body.height.saturating_sub(1));
            let mut rows: Vec<(String, Style)> = Vec::new();
            let mut para = |text: &str, style: Style| {
                rows.extend(wrap_plain(text, width).into_iter().map(|l| (l, style)));
                rows.push((String::new(), style));
            };
            para(
                "ORC-TUI reads the data files from your own copy of the Objectivism Research CD-ROM, but couldn't find them.",
                Style::default(),
            );
            para(
                "Enter the location that contains OBJ.aaa and CNT.IDX, such as the CD-ROM drive or the folder they were copied to.  ORC-TUI remembers it for next time.",
                Style::default(),
            );
            let input_row = rows.len();
            rows.push((String::new(), Style::default()));
            rows.push((message.clone().unwrap_or_default(), theme.error));
            rows.push((String::new(), Style::default()));
            rows.push(("Looked in:".into(), theme.footer));
            rows.extend(searched.iter().map(|p| (format!("  {p}"), theme.footer)));
            for (i, (text, style)) in rows.iter().enumerate().take(usize::from(column.height)) {
                if i != input_row {
                    f.render_widget(Paragraph::new(text.as_str()).style(*style), row_rect(column, i));
                }
            }
            if input_row < usize::from(column.height) {
                input.render(f, row_rect(column, input_row), "Folder: ", theme.header, Style::default());
            }
        })?;
        if let Event::Key(k) = event::read()? {
            if k.kind != KeyEventKind::Press {
                continue;
            }
            let ctrl_c = k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL);
            match k.code {
                KeyCode::Esc => return Ok(None),
                _ if ctrl_c => return Ok(None),
                KeyCode::Enter => match open_data(&input.text) {
                    Ok(data) => {
                        let _ = remember_data_folder(&mut settings, &data.1);
                        return Ok(Some(data));
                    }
                    Err(msg) => message = Some(msg),
                },
                _ => {
                    input.edit(&k);
                    message = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{cut_end, data_search_folders, line_of, wrap_plain, Settings};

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
    fn searches_each_folder_once() {
        // The saved folder is also the current one, as when it was found there last time.
        let cwd = std::env::current_dir().unwrap();
        let mut settings = Settings::default();
        settings.set("data_folder", &cwd.to_string_lossy());
        let folders: Vec<_> = data_search_folders(&settings).collect();
        assert_eq!(folders[0], cwd);
        assert_eq!(folders.iter().filter(|&f| *f == cwd).count(), 1);
    }

    #[test]
    fn finds_the_line_holding_a_word() {
        // Paragraph 0 wraps over lines 0-1 (words 0-3 and 4-6), a blank line, then paragraph 1
        // whose long first word is hard-split over lines 3-4.
        let anchors = [Some((0, 0)), Some((0, 4)), None, Some((1, 0)), Some((1, 0)), Some((1, 1))];
        let at = |a| line_of(anchors.iter().copied(), a);
        assert_eq!(at((0, 0)), 0);
        assert_eq!(at((0, 3)), 0);
        assert_eq!(at((0, 5)), 1);
        assert_eq!(at((1, 0)), 3); // a split word: the line it starts on
        assert_eq!(at((1, 7)), 5);
        assert_eq!(at((9, 0)), 5); // past the end: the last line
    }

    #[test]
    fn wraps_words_and_splits_long_ones() {
        assert_eq!(wrap_plain("an unofficial third-party reader", 14), ["an unofficial", "third-party", "reader"]);
        assert_eq!(wrap_plain("Data: /media/cdrom/ORC/OBJ.aaa", 12), ["Data:", "/media/cdrom", "/ORC/OBJ.aaa"]);
        assert_eq!(wrap_plain("", 10), [""]);
    }
}

#[cfg(test)]
mod options_tests {
    use super::*;

    fn press(b: &mut Browser, code: KeyCode) {
        b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn select(b: &mut Browser, opt: Opt) {
        b.overlay = Some(Overlay::Options { sel: option_index(opt) });
    }

    fn on_row(b: &Browser, opt: Opt) -> bool {
        matches!(b.overlay, Some(Overlay::Options { sel }) if sel == option_index(opt))
    }

    #[test]
    fn arrows_change_values_and_never_close_the_menu() {
        let title = Title::empty();
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), Vec::new(), Settings::default());
        press(&mut b, KeyCode::Char('o'));
        assert!(on_row(&b, Opt::Theme));

        // Checkboxes toggle with either arrow.
        select(&mut b, Opt::Ruler);
        let ruler = b.ruler;
        press(&mut b, KeyCode::Right);
        assert_eq!(b.ruler, !ruler);
        press(&mut b, KeyCode::Left);
        assert_eq!(b.ruler, ruler);
        select(&mut b, Opt::HidePageMarkers);
        let hide = b.hide_page_markers;
        press(&mut b, KeyCode::Char('a'));
        assert_eq!(b.hide_page_markers, !hide);
        assert!(on_row(&b, Opt::HidePageMarkers), "← keeps the menu open");

        // Themes step both ways, wrapping round.
        select(&mut b, Opt::Theme);
        let (n, first) = (b.themes.len(), b.theme);
        press(&mut b, KeyCode::Left);
        assert_eq!(b.theme, (first + n - 1) % n);
        press(&mut b, KeyCode::Right);
        assert_eq!(b.theme, first);
        assert!(on_row(&b, Opt::Theme));

        // Rows that open something ignore ← and open with →; ← comes back.
        for opt in [Opt::DataFolder, Opt::About] {
            select(&mut b, opt);
            press(&mut b, KeyCode::Left);
            assert!(on_row(&b, opt));
        }
        press(&mut b, KeyCode::Right);
        assert!(matches!(b.overlay, Some(Overlay::About { from_options: true, .. })));
        press(&mut b, KeyCode::Left);
        assert!(on_row(&b, Opt::About));

        // Esc and o close it.
        press(&mut b, KeyCode::Esc);
        assert!(b.overlay.is_none());
        press(&mut b, KeyCode::Char('o'));
        press(&mut b, KeyCode::Char('o'));
        assert!(b.overlay.is_none());
    }
}

#[cfg(test)]
mod paging_tests {
    use super::*;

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
}

#[cfg(test)]
mod tree_tests {
    use super::*;

    const KEYS: [(&str, i32); 5] = [("A", 1), ("A", 1), ("A", 2), ("B", 7), ("B", 7)];

    #[test]
    fn opens_and_closes_like_the_library() {
        use TreeRow::*;
        let mut t = Tree::default();
        let (left, right, enter) = ((true, false, false), (false, true, false), (false, false, true));
        let key = |t: &mut Tree, (l, r, e)| t.on_key(&KEYS, l, r, e);
        assert_eq!(t.rows(&KEYS), [Book { first: 0, count: 3 }, Book { first: 3, count: 2 }], "books start closed");

        assert_eq!(key(&mut t, right), TreeKey::Stay);
        assert_eq!(t.rows(&KEYS)[1..3], [Chapter { first: 0, count: 2 }, Single(2)], "a lone entry stands for its chapter");
        assert_eq!(key(&mut t, right), TreeKey::Stay, "→ on an open book does nothing");
        assert_eq!(t.rows(&KEYS).len(), 4);
        t.sel = 1;
        key(&mut t, right);
        assert_eq!(t.rows(&KEYS)[2..4], [Item(0), Item(1)]);
        t.sel = 3;
        assert_eq!(key(&mut t, right), TreeKey::Go(1), "→ on an entry goes to it");
        assert_eq!(key(&mut t, enter), TreeKey::Go(1));

        // A chapter's only entry opens nothing: → goes to it and ← goes up to the book.
        t.sel = 4;
        assert_eq!(key(&mut t, right), TreeKey::Go(2));
        assert_eq!(key(&mut t, enter), TreeKey::Go(2));
        assert_eq!(t.selected_item(&KEYS), Some(2));
        key(&mut t, left);
        assert_eq!(t.sel, 0);
        t.sel = 3;

        // ← climbs: entry → its chapter → closes it → its book → closes it → leaves.
        key(&mut t, left);
        assert_eq!(t.sel, 1);
        key(&mut t, left);
        assert!(t.chapters.is_empty());
        assert_eq!(t.sel, 1);
        key(&mut t, left);
        assert_eq!(t.sel, 0);
        key(&mut t, left);
        assert!(t.books.is_empty());
        assert_eq!(key(&mut t, left), TreeKey::Leave);

        // Enter opens and closes.
        t.sel = 1;
        key(&mut t, enter);
        assert!(t.books.contains("B"));
        key(&mut t, enter);
        assert!(t.books.is_empty());
    }

    #[test]
    fn reveals_an_entry_and_opens_a_lone_book() {
        let mut t = Tree::default();
        t.reveal(&KEYS, 4);
        assert_eq!(t.rows(&KEYS)[t.sel], TreeRow::Item(4));
        assert_eq!(t.selected_item(&KEYS), Some(4));
        t.reveal(&KEYS, 2);
        assert_eq!(t.rows(&KEYS)[t.sel], TreeRow::Single(2));

        let mut t = Tree::default();
        t.open_single(&KEYS);
        assert!(t.books.is_empty(), "two books stay closed");
        t.open_single(&KEYS[..3]);
        assert!(t.books.contains("A") && t.chapters.is_empty(), "one book opens, but not one of two chapters");
        t.open_single(&KEYS[3..]);
        assert!(t.chapters.contains(&7), "a lone chapter opens too");
    }

    #[test]
    fn bookmarks_are_listed_in_library_order() {
        let book = |id: &str, group: &str| LibraryEntry { id: id.into(), kind: '1', group: group.into(), label: group.into(), children: vec![] };
        let library = vec![
            LibraryEntry { id: "1".into(), kind: '+', group: String::new(), label: "F".into(), children: vec![book("1.1", "WE"), book("1.2", "AS")] },
            book("2", "TF"),
        ];
        let mark = |book: &str, topic, anchor| Bookmark { book: book.into(), topic, anchor, excerpt: String::new() };
        // Newest first, as stored.
        let marks = [mark("TF", 9, (0, 0)), mark("AS", 5, (3, 0)), mark("WE", 2, (0, 0)), mark("AS", 5, (1, 4)), mark("AS", 4, (9, 9))];
        assert_eq!(bookmark_order(&library, &marks), [2, 4, 3, 1, 0]);
    }
}

#[cfg(test)]
mod mouse_tests {
    use super::*;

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

#[cfg(test)]
mod title_bar_tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn screen_row(b: &mut Browser, y: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(100, 20)).expect("test terminal");
        term.draw(|f| b.render(f)).expect("draw");
        let buf = term.backend().buffer();
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    #[test]
    fn title_bar_is_the_same_on_every_screen() {
        let title = Title::empty();
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), Vec::new(), Settings::default());
        b.status = None;
        let startup = screen_row(&mut b, 0);
        assert!(startup.contains(APP_NAME) && startup.contains(UNOFFICIAL.trim()), "{startup}");
        b.book_label = "Anthem".into();
        b.view = View::Chapters;
        assert_eq!(screen_row(&mut b, 0), startup);
    }

    #[test]
    fn narrow_windows_show_the_short_tag() {
        let title = Title::empty();
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), Vec::new(), Settings::default());
        for (width, tag) in [(100, Some(UNOFFICIAL)), (62, Some(UNOFFICIAL_SHORT)), (29, Some(UNOFFICIAL_SHORT)), (28, None)] {
            let mut term = Terminal::new(TestBackend::new(width, 20)).expect("test terminal");
            term.draw(|f| b.render(f)).expect("draw");
            let buf = term.backend().buffer();
            let row: String = (0..width).map(|x| buf[(x, 0)].symbol()).collect();
            match tag {
                Some(tag) => assert!(row.ends_with(tag), "{width}: {row:?}"),
                None => assert!(!row.contains("Unofficial"), "{width}: {row:?}"),
            }
        }
    }

    #[test]
    fn h_opens_the_help_and_the_footer_says_so() {
        let title = Title::empty();
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), Vec::new(), Settings::default());
        b.status = None;
        let footer = screen_row(&mut b, 19);
        assert!(footer.contains("h help") && !footer.contains("last place"), "{footer}");
        for close in [KeyCode::Char('h'), KeyCode::Esc, KeyCode::Char('q'), KeyCode::Left] {
            b.on_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { scroll: 0 })));
            assert!((0..20).any(|y| screen_row(&mut b, y).contains("Keys and mouse")));
            // Scrolls without leaving, then closes without quitting.
            b.on_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { scroll }) if scroll > 0));
            assert!(!b.on_key(KeyEvent::new(close, KeyModifiers::NONE)));
            assert!(b.overlay.is_none(), "{close:?} closes the help");
        }
    }

    #[test]
    fn ending_a_search_shows_the_usual_key_hints() {
        let title = Title::empty();
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), Vec::new(), Settings::default());
        b.view = View::Reader;
        b.search = Some(SearchResults {
            scope: FindScope::Chapter,
            query: "x".into(),
            hits: Vec::new(),
            truncated: false,
            current: 0,
            tree: Tree::default(),
        });
        b.status = Some(("Match 1 of 1".into(), false));
        b.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(b.search.is_none());
        assert!(b.status.is_none(), "no \"Search ended\" message");
        assert!(b.view == View::Reader, "the first Esc only ends the search");
    }
}

#[cfg(test)]
mod find_tests {
    use super::{expand_home, TextInput};
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn expands_the_home_folder() {
        let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = std::path::PathBuf::from(std::env::var_os(var).unwrap_or_default());
        assert_eq!(expand_home("~/ORC"), home.join("ORC"));
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("/mnt/cdrom"), std::path::PathBuf::from("/mnt/cdrom"));
        assert_eq!(expand_home("~user/x"), std::path::PathBuf::from("~user/x"));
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

/// Needs the ORC data, so it only runs when asked, given the folder holding OBJ.aaa and CNT.IDX:
/// `ORC_DATA=/path/to/ORC cargo test --release -- --ignored`.
#[cfg(test)]
mod tests_with_data {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    #[ignore]
    fn opening_data_from_options_saves_the_place_first() {
        let folder = PathBuf::from(std::env::var_os("ORC_DATA").expect("set ORC_DATA to the folder holding OBJ.aaa"));
        let loc = library::locate_title(&folder).expect("ORC data in ORC_DATA");
        let title = Title::open(&loc.title).expect("readable title");
        let mut b = Browser::new(&title, &loc.title, library::load_library(&loc, &title), Settings::default());
        let mut term = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
        // Open a chapter and scroll, then switch data before the place has been saved.
        for c in [KeyCode::End, KeyCode::Enter, KeyCode::Enter, KeyCode::PageDown] {
            b.on_key(key(c));
            term.draw(|f| b.render(f)).expect("draw");
        }
        assert!(b.view == View::Reader);
        assert!(b.place_unsaved());
        b.overlay = Some(Overlay::DataFolder);
        b.data_input = TextInput::new(&folder.to_string_lossy());
        b.on_key(key(KeyCode::Enter));
        assert!(b.reload.is_some());
        assert!(!b.place_unsaved());
        assert_eq!(b.settings.get("data_folder").map(PathBuf::from), loc.title.parent().map(Path::to_path_buf));
    }

    #[test]
    #[ignore]
    fn places_at_the_end_of_a_chapter_show_at_the_top() {
        let folder = PathBuf::from(std::env::var_os("ORC_DATA").expect("set ORC_DATA to the folder holding OBJ.aaa"));
        let loc = library::locate_title(&folder).expect("ORC data in ORC_DATA");
        let title = Title::open(&loc.title).expect("readable title");
        let mut b = Browser::new(&title, &loc.title, library::load_library(&loc, &title), Settings::default());
        let mut term = Terminal::new(TestBackend::new(110, 40)).expect("test terminal");
        let groups: Vec<String> = library_order(&b.library).into_keys().collect();
        let mut chapters = 0;
        for g in &groups {
            let Some(range) = title.group(g) else { continue };
            for topic in (range.first..=range.last).filter(|&t| title.topic(t).is_some()) {
                let lines = reader_lines(&title, &title.text(topic), 100, false, false);
                let Some(last) = lines.iter().rev().find_map(|l| l.anchor) else { continue };
                // A place on the last line opens with that line at the top, and stays the
                // reading place rather than moving up to the top of the last screenful.
                assert!(b.go_to(g, topic, last));
                term.draw(|f| b.render(f)).expect("draw");
                assert_eq!(b.scroll, b.line_of(last), "{g} {topic}");
                assert_eq!(b.current_anchor(), last, "{g} {topic}");
                // End scrolls until the last line is the top one: line N/N.
                b.on_key(key(KeyCode::End));
                term.draw(|f| b.render(f)).expect("draw");
                assert_eq!(b.scroll + 1, b.lines.len(), "{g} {topic}");
                chapters += 1;
            }
        }
        assert!(chapters >= 687, "{chapters} chapters checked");
    }

    #[test]
    #[ignore]
    fn every_screen_draws_in_small_windows() {
        let folder = PathBuf::from(std::env::var_os("ORC_DATA").expect("set ORC_DATA to the folder holding OBJ.aaa"));
        let loc = library::locate_title(&folder).expect("ORC data in ORC_DATA");
        let title = Title::open(&loc.title).expect("readable title");
        let mut b = Browser::new(&title, &loc.title, library::load_library(&loc, &title), Settings::default());
        // Bookmarks in two books: two in a chapter and one in the next, for the grouped list.
        fn books(entries: &[LibraryEntry], out: &mut Vec<String>) {
            for e in entries {
                if e.kind != '+' {
                    out.push(e.group.clone());
                }
                books(&e.children, out);
            }
        }
        let mut groups = Vec::new();
        books(&b.library, &mut groups);
        b.bookmarks = groups
            .iter()
            .filter_map(|g| title.group(g).map(|r| (g, r.first)))
            .take(2)
            .flat_map(|(g, first)| {
                [(first, 0), (first, 1), (first + 1, 0)].map(|(t, p)| Bookmark { book: g.clone(), topic: t, anchor: (p, 0), excerpt: "Excerpt".into() })
            })
            .collect();
        let (end, enter) = (key(KeyCode::End), key(KeyCode::Enter));
        let (right, down) = (key(KeyCode::Right), key(KeyCode::Down));
        let reader = vec![end, enter, enter];
        let reader_end = vec![end, enter, enter, end];
        let screens: Vec<(&str, Vec<KeyEvent>)> = vec![
            ("library", vec![]),
            ("options", vec![key(KeyCode::Char('o'))]),
            ("options, last entry", vec![key(KeyCode::Char('o')), end]),
            ("themes", vec![key(KeyCode::Char('t'))]),
            ("about", vec![key(KeyCode::Char('i'))]),
            ("help", vec![key(KeyCode::Char('h'))]),
            ("help at the end", vec![key(KeyCode::Char('h')), end]),
            ("bookmarks", vec![key(KeyCode::Char('b'))]),
            ("bookmarks opened", vec![key(KeyCode::Char('b')), right, down, right, down]),
            ("find", vec![key(KeyCode::Char('f'))]),
            ("results", vec![key(KeyCode::Char('f')), key(KeyCode::Char('x')), enter]),
            ("results opened", vec![key(KeyCode::Char('f')), key(KeyCode::Char('x')), enter, right, down, right, down]),
            ("chapters", vec![end, enter]),
            ("reader", reader.clone()),
            ("reader at the end", reader_end),
            ("reader match", [reader, vec![key(KeyCode::Char('f')), key(KeyCode::Char('e')), enter]].concat()),
            ("data folder", vec![key(KeyCode::Char('o')), key(KeyCode::Up), key(KeyCode::Up), enter]),
        ];
        // Around the "too small" limit, and a few ordinary sizes.
        let widths = [1, 2, 3, 10, 23, 24, 25, 30, 46, 80];
        let heights = [1, 2, 3, 5, 7, 8, 9, 10, 11, 12, 20];
        for (name, keys) in &screens {
            for (&w, &h) in widths.iter().flat_map(|w| heights.iter().map(move |h| (w, h))) {
                b.overlay = None;
                b.view = View::Library;
                b.search = None;
                // The query box keeps its text between finds; start each with an empty one.
                b.find.query = TextInput::default();
                b.row_sel = 0;
                let mut term = Terminal::new(TestBackend::new(w, h)).expect("test terminal");
                for k in std::iter::once(None).chain(keys.iter().map(Some)) {
                    if let Some(k) = k {
                        b.on_key(*k);
                    }
                    term.draw(|f| b.render(f)).unwrap_or_else(|e| panic!("{name} at {w}x{h}: {e}"));
                }
            }
        }
    }
}

