//! Terminal browser: library (books) -> chapters -> reader, with popups over them. This file holds
//! the `Browser` state, draws the frame and runs the event loop; each feature lives in a submodule:
//! `browse` (library, chapter list, reader), `links` (following links), `input` (keys), `mouse`,
//! `find`, `bookmark_list`, `notes`, `note_entry` and `note_editor` (margin notes), `options` (menu and theme picker), `theme`
//! (colour themes), `help` (help and About), `locate` (finding the ORC data), `tree` (grouped
//! lists) and `widgets` (shared drawing helpers and the text box).

mod bookmark_list;
mod browse;
mod copy_screen;
mod find;
mod help;
mod input;
mod links;
mod locate;
mod mouse;
mod note_editor;
mod note_entry;
mod note_list;
mod note_picker;
mod notes;
mod options;
mod shutdown;
#[cfg(test)]
mod tests;
mod theme;
mod tree;
mod widgets;

use crate::bookmarks::{self, Bookmark, Place};
use crate::layout::Anchor;
use crate::marginalia::{self, Note};
use crate::orc::{self, LibraryEntry, Title, TitleLocation};
use crate::settings::{self, Settings};
use ratatui::{DefaultTerminal, Frame};
use ratatui::crossterm::execute;
use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEvent, KeyEventKind, MouseEvent, MouseEventKind};
use ratatui::layout::{Alignment, Rect};
use ratatui::widgets::{Block, Clear, Paragraph};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::time::Duration;
use bookmark_list::{AnchorCache, BOOKMARK_MARK};
use browse::{chapter_label, Book, JumpHistory, Library, Reader};
use find::{FindPrompt, FindScope, SearchResults};
use locate::{data_search_folders, locate_screen, on_disc, remember_data_folder, search_for_data};
use mouse::{hint_keys, Clicks, MouseButtons};
use options::Prefs;
use tree::Tree;
use widgets::{dim_background, display_path, draw_frame, draw_title_bar, fit_hints, put_line, too_small, TextInput, TitleBar, LIBRARY_TITLE};

const APP_NAME: &str = "ORC-TUI";

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Library,
    Chapters,
    Reader,
}

/// A popup over the current screen. Each window keeps its state in its variant, so it starts afresh
/// when opened, except where the state outlasts the window: the find prompt remembers the last
/// search and the matches stay for n/N. The bookmarks list's open books and chapters, and the book
/// it is limited to, live in `Browser::bookmark_tree` and `Browser::bookmark_book` (drawing it needs
/// the rest of `Browser` too), reset whenever the list opens.
enum Overlay {
    /// The options menu, with the highlighted entry.
    Options { sel: usize },
    /// The theme picker. The highlighted theme is applied live and `original` is restored on
    /// cancel; `from_options` returns to the options menu when it closes.
    Themes { original: usize, top: usize, from_options: bool },
    /// The About dialog, scrolled by `scroll` lines; `from_options` returns to the options menu.
    About { scroll: usize, from_options: bool },
    /// The keyboard and mouse help: current page and vertical scroll (for short windows).
    Help { page: usize, scroll: usize },
    /// The bookmarks list (state in `Browser::bookmark_tree`).
    Bookmarks,
    /// The margin notes list (state in `Browser::note_tree` and `Browser::note_book`), and the
    /// note (in `Browser::notes`) it asks about deleting, if it does.
    Notes { deleting: Option<usize> },
    /// The find prompt (state in `Browser::find`).
    Find,
    /// The list of matches from the last search (state in `Browser::search`).
    Results,
    /// Choosing another data folder, from the options menu: the folder typed so far, and why the
    /// last one tried didn't open.
    DataFolder { input: TextInput, message: Option<String>, on_cd: bool },
    /// Where the data was found and why, shown once when it was found by searching (see
    /// `locate::found_reason`), with why data found before it wouldn't open (`failed`) and why the
    /// folder couldn't be remembered, if so.
    DataFound { source: orc::Source, failed: Option<String>, not_remembered: Option<String> },
    /// In reduced memory mode, OBJ.aaa couldn't be read, and why. Closing it goes to the locate
    /// screen (`Next::DataLost`).
    DataLost { why: String },
    /// A margin note being written or changed, over the reader.
    Note(Box<note_entry::NoteEntry>),
    /// The note picker: the highlighted entry (the notes on screen, then New note), and the note
    /// (in `Browser::notes`) the footer asks about deleting, if it does.
    NotePicker { sel: usize, deleting: Option<usize> },
}

/// A message shown in the footer in place of the key hints until the next key press.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Status {
    text: String,
    error: bool,
}

impl Status {
    fn info(text: impl Into<String>) -> Status {
        Status { text: text.into(), error: false }
    }

    fn error(text: impl Into<String>) -> Status {
        Status { text: text.into(), error: true }
    }
}

/// What the footer says at startup about config files that couldn't be read (`files`: name, why).
fn unreadable_message(files: &[(String, String)]) -> Option<String> {
    match files {
        [] => None,
        [(name, why)] => Some(format!("Couldn't read {name} ({why}); it won't be changed until it's fixed")),
        _ => {
            let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
            Some(format!("Couldn't read {}; they won't be changed until they're fixed", names.join(", ")))
        }
    }
}

/// What the footer says at startup about malformed entries just set aside in `file`.
fn set_aside_message(count: usize, what: &str, file: &str) -> Option<String> {
    match count {
        0 => None,
        1 => Some(format!("1 {what} couldn't be read; it's kept as a comment in {file}")),
        n => Some(format!("{n} {what}s couldn't be read; they're kept as comments in {file}")),
    }
}

struct Browser<'a> {
    title: &'a Title,
    /// OBJ.aaa, for the About dialog.
    title_path: String,
    /// The folder the data was opened from, shown and edited in the options menu.
    data_folder: String,
    /// The same, as a path, to tell whether it's on a CD.
    data_path: std::path::PathBuf,
    /// Leaving the browser, once the key or click is handled (quitting aside).
    exit: Option<Exit>,
    /// Why OBJ.aaa couldn't be read, in reduced memory mode, until the next frame shows it
    /// (`read_failed`).
    read_error: Option<String>,
    /// The last frame was only the note that the window is too small, so clicks do nothing.
    too_small: bool,
    /// Newest first.
    bookmarks: Vec<Bookmark>,
    /// The bookmarks list, grouped by book and chapter.
    bookmark_tree: Tree,
    /// The book the bookmarks list shows, when opened from a book's chapter list or reader; None
    /// for every book.
    bookmark_book: Option<String>,
    /// Places jumped away from while reading, for Tab (back) and Shift+Tab (forward).
    history: JumpHistory,
    /// The margin notes, as read from the notes file.
    notes: Vec<Note>,
    /// The page shown of each note that has been turned, by index into `notes`.
    note_pages: HashMap<usize, usize>,
    /// The notes list, grouped by book and chapter.
    note_tree: Tree,
    /// The book the notes list shows, when opened from a book's chapter list or reader; None for
    /// every book.
    note_book: Option<String>,
    find: FindPrompt,
    search: Option<SearchResults>,
    view: View,
    /// The window's width when last drawn, which says whether there's room for margin notes.
    screen_width: u16,
    body_height: usize,
    /// Screen row of the body's first line, for mouse clicks.
    body_top: u16,
    mouse: MouseButtons,
    /// What can be clicked where, as last drawn.
    clicks: Clicks,

    library: Library,
    book: Book,

    reader: Reader,
    anchor_cache: AnchorCache,

    prefs: Prefs,
    overlay: Option<Overlay>,
    settings: Settings,
    /// The reading place last written to the settings, so unchanged places aren't rewritten.
    saved_place: Option<Place>,
    status: Option<Status>,
    /// The footer's hints as last fitted. Kept while the keys and width stay the same, as they
    /// do from frame to frame.
    footer_hints: Option<FooterHints>,
}

struct FooterHints {
    keys: Vec<&'static str>,
    width: u16,
    text: String,
    /// Where the keys are in `text`, from `hint_keys`.
    targets: Vec<(usize, usize, KeyEvent)>,
}

impl<'a> Browser<'a> {
    fn new(title: &'a Title, title_path: &Path, library: Vec<LibraryEntry>, settings: Settings) -> Self {
        // Before loading. If it fails, the file is among the unreadable ones (see the status below).
        let aside = [
            set_aside_message(bookmarks::set_aside_malformed().unwrap_or(0), "bookmark", "bookmarks.toml"),
            set_aside_message(marginalia::set_aside_malformed().unwrap_or(0), "margin note", "marginalia.toml"),
        ];
        let mut b = Browser {
            title,
            title_path: display_path(title_path),
            data_folder: display_path(title_path.parent().unwrap_or(title_path)),
            data_path: title_path.parent().unwrap_or(title_path).to_path_buf(),
            exit: None,
            read_error: None,
            too_small: false,
            // A file that can't be read gives none, and isn't written over (see the status below).
            bookmarks: bookmarks::load().unwrap_or_default(),
            bookmark_tree: Tree::default(),
            bookmark_book: None,
            notes: marginalia::load().unwrap_or_default(),
            note_pages: HashMap::new(),
            note_tree: Tree::default(),
            note_book: None,
            history: JumpHistory::default(),
            find: FindPrompt::default(),
            search: None,
            library: Library { entries: library, ..Library::default() },
            view: View::Library,
            screen_width: 0,
            body_height: 20,
            body_top: 2,
            mouse: MouseButtons::default(),
            clicks: Clicks::default(),
            book: Book::default(),
            reader: Reader::default(),
            anchor_cache: AnchorCache::default(),
            prefs: Prefs::load(&settings),
            overlay: None,
            settings,
            saved_place: None,
            status: None,
            footer_hints: None,
        };
        b.rebuild_rows();
        if let Some(place) = b.saved_place() {
            let chapter = title.topic(place.topic).map(chapter_label).unwrap_or_default();
            b.status = Some(Status::info(format!("Press l to return to {} — {}", b.label_for(&place.book), chapter)));
        }
        let aside: Vec<String> = aside.into_iter().flatten().collect();
        if !aside.is_empty() {
            b.status = Some(Status::error(aside.join(" · ")));
        }
        // Said first: nothing is lost from such a file, but changes to it can't be saved.
        if let Some(why) = unreadable_message(&settings::unreadable()) {
            b.status = Some(Status::error(why));
        }
        // The title is opened in reduced memory mode when it's chosen (`Title::open`), which this
        // leaves as it is; one opened otherwise (in tests) is switched.
        if b.prefs.reduced_memory {
            if let Err(e) = title.set_reduced(true) {
                b.read_failed(e);
            }
        }
        b
    }

    /// OBJ.aaa couldn't be read (only in reduced memory mode): the next frame shows why, in the
    /// data-lost window. Things done while drawing can fail too, so it waits for the next frame
    /// rather than opening the window at once.
    fn read_failed(&mut self, why: impl std::fmt::Display) {
        self.read_error = Some(why.to_string());
    }

    fn render(&mut self, f: &mut Frame) {
        if let Some(why) = self.read_error.take() {
            self.overlay = Some(Overlay::DataLost { why });
        }
        let area = f.area();
        let theme = self.prefs.current_theme().clone();
        self.screen_width = area.width;
        // Also when the window is too small, so a click on the note saying so does nothing.
        self.clicks.clear();
        self.too_small = too_small(f, theme.base);
        if self.too_small {
            return;
        }
        let (header, body, footer) = draw_frame(f, &theme);
        self.body_height = usize::from(body.height).max(1);
        self.body_top = body.y;

        // The text column's width: the reader's, and the library's and chapter list's too.
        let width = self.reader_width(area.width);
        // While reading: whether a bookmarked line is on screen, and the position, for the title bar.
        let mut position = None;
        // What the title is centred on: while reading, the text; elsewhere the window, moved as far
        // as margin notes move the column.
        let mut title_column = shifted(header, self.notes_shift());
        let keys: Vec<&'static str> = match self.view {
            View::Library => {
                self.render_library(f, body, width, &theme);
                let mut keys = vec!["↑↓ move", "Enter open", "b bookmarks", "f find", "o options", "h help", "q quit"];
                if self.prefs.margin_notes != notes::Side::Off {
                    keys.insert(3, "m notes");
                }
                keys
            }
            View::Chapters => {
                self.render_chapters(f, body, width, &theme);
                let mut keys = vec!["↑↓ move", "Enter read", "Esc library", "b bookmarks", "f find", "o options", "h help", "q quit"];
                if self.prefs.margin_notes != notes::Side::Off {
                    keys.insert(4, "m notes");
                }
                keys
            }
            View::Reader => {
                let key = self.prefs.layout_key(width);
                if self.reader.text.key() != Some(key) {
                    self.relayout(key);
                }
                self.keep_note_on_screen();
                let (text, bookmark_shown) = self.render_reader(f, body, width, &theme);
                title_column = text;
                let (line, lines) = ((self.reader.scroll + 1).min(self.reader.text.lines().len()), self.reader.text.lines().len());
                position = Some((bookmark_shown, position_text(self.reader.chapter + 1, self.book.chapters.len(), line, lines)));
                match &self.search {
                    Some(s) if s.scope != FindScope::Chapter => {
                        vec!["↑↓ scroll", "n/N next/prev match", "f results", "Esc end search", "o options", "h help", "q quit"]
                    }
                    Some(_) => vec!["↑↓ scroll", "n/N next/prev match", "f refine", "Esc end search", "o options", "h help", "q quit"],
                    None => {
                        // Links get a hint only in chapters that have them.
                        let link = match self.selected_link() {
                            Some(_) => Some("Enter follow"),
                            None => (!self.reader.links.is_empty()).then_some("r link"),
                        };
                        let mut keys = vec!["↑↓ scroll", "←→ chapter"];
                        keys.extend(link);
                        if self.history.can_go_back() {
                            keys.push("Tab back");
                        }
                        if self.notes_side().is_some() {
                            keys.push("M note");
                        }
                        if self.note_pages_on_screen() {
                            keys.push("+/- note page");
                        }
                        keys.extend(["B bookmark", "f find", "Esc chapters", "o options", "h help", "q quit"]);
                        keys
                    }
                }
            }
        };
        // The title bar says where you are. It's drawn after the screen, which first lays out the
        // chapter and works out the position and whether a bookmark is on screen.
        {
            let chapter = match self.view {
                View::Reader => {
                    self.book.chapters.get(self.reader.chapter).and_then(|&t| self.title.topic(t)).map(chapter_label).unwrap_or_default()
                }
                _ => String::new(),
            };
            let star = format!("{BOOKMARK_MARK} ");
            let mut right = Vec::new();
            if let Some((shown, at)) = &position {
                // Without a star its room stays empty, so nothing moves when one scrolls into view.
                right.push(if *shown { (star.as_str(), theme.bookmark) } else { ("  ", theme.footer) });
                right.push((at.as_str(), theme.footer));
            }
            let bar = match self.view {
                View::Library => TitleBar::centred(LIBRARY_TITLE),
                View::Chapters => TitleBar::centred(&self.book.label),
                View::Reader => TitleBar { title: &chapter, left: &self.book.label, right: &right },
            };
            draw_title_bar(f.buffer_mut(), header, title_column, &bar, &theme);
        }
        let hints = footer;
        match &self.status {
            Some(status) => {
                let style = if status.error { theme.error } else { theme.footer };
                put_line(f.buffer_mut(), hints, &format!(" {}", status.text), style, Alignment::Left);
            }
            None => {
                if !self.footer_hints.as_ref().is_some_and(|h| h.width == hints.width && h.keys == keys) {
                    let text = fit_hints(&keys, usize::from(hints.width));
                    let targets = hint_keys(&text, "  ");
                    self.footer_hints = Some(FooterHints { keys, width: hints.width, text, targets });
                }
                if let Some(h) = &self.footer_hints {
                    self.clicks.add_keys(&h.targets, hints);
                    put_line(f.buffer_mut(), hints, &h.text, theme.footer, Alignment::Left);
                }
            }
        }
        // The note picker closes when a resize hides the notes or moves them all off screen, and
        // stops asking about deleting a note moved off.
        if let Some(Overlay::NotePicker { deleting, .. }) = self.overlay {
            let on_screen: Vec<usize> = self.notes_on_screen().iter().map(|b| b.note).collect();
            if self.notes_side().is_none() || on_screen.is_empty() {
                self.overlay = None;
            } else if deleting.is_some_and(|i| !on_screen.contains(&i)) {
                self.overlay = Some(Overlay::NotePicker { sel: 0, deleting: None });
            }
        }
        // Only an open window can be clicked, not the screen behind it.
        if self.overlay.is_some() {
            self.clicks.clear();
        }
        // The theme picker isn't dimmed: the screen behind it previews the theme.
        if self.overlay.as_ref().is_some_and(|o| !matches!(o, Overlay::Themes { .. })) {
            dim_background(f.buffer_mut(), &theme);
        }
        match self.overlay {
            Some(Overlay::Options { .. }) => self.render_options(f, area, &theme),
            Some(Overlay::Themes { .. }) => self.render_picker(f, area, &theme),
            Some(Overlay::About { .. }) => self.render_about(f, area, &theme),
            Some(Overlay::Help { .. }) => self.render_help(f, area, &theme),
            Some(Overlay::Bookmarks) => self.render_bookmarks(f, area, &theme),
            Some(Overlay::Notes { .. }) => self.render_notes(f, area, &theme),
            Some(Overlay::Find) => self.render_find(f, area, &theme),
            Some(Overlay::Results) => self.render_results(f, area, &theme),
            Some(Overlay::DataFolder { .. }) => self.render_data_folder(f, area, &theme),
            Some(Overlay::DataFound { .. }) => self.render_data_found(f, area, &theme),
            Some(Overlay::DataLost { .. }) => self.render_data_lost(f, area, &theme),
            Some(Overlay::Note(_)) => self.render_note(f, area, title_column, footer, &theme),
            Some(Overlay::NotePicker { .. }) => self.render_note_picker(f, title_column, footer, &theme),
            None => {}
        }
    }

    /// Draws an empty bordered popup centred in `area` and returns its inner area. The keys in
    /// the hint, in the bottom border, can be clicked.
    fn popup(&self, f: &mut Frame, area: Rect, title: &str, hint: &str, width: usize, height: usize) -> Rect {
        let theme = self.prefs.current_theme();
        let width = width.min(usize::from(area.width)) as u16;
        let height = height.min(usize::from(area.height).saturating_sub(2)).max(3).min(usize::from(area.height)) as u16;
        let rect = Rect::new(area.x + (area.width - width) / 2, area.y + (area.height - height) / 2, width, height);
        let block = Block::bordered().title(format!(" {title} ")).border_style(theme.popup_border).style(theme.popup);
        let inner = block.inner(rect);
        f.render_widget(Clear, rect);
        f.render_widget(block, rect);
        // Centred between the corners, as a centred block title would be.
        let hint = format!(" {hint} ");
        let room = rect.width.saturating_sub(2);
        let shown = (hint.chars().count() as u16).min(room);
        let at = Rect::new(rect.x + 1 + (room - shown) / 2, rect.bottom() - 1, shown, 1);
        f.render_widget(Paragraph::new(hint.as_str()), at);
        self.clicks.add_hints(&hint, " · ", at);
        inner
    }

    /// The book, chapter and position being read; None outside the reader.
    fn reading_place(&self) -> Option<Place> {
        let &topic = self.book.chapters.get(self.reader.chapter).filter(|_| self.view == View::Reader)?;
        Some(Place { book: self.book.group.clone(), topic, anchor: self.current_anchor() })
    }

    /// Records the current book, chapter and position in the settings file: on leaving the reader,
    /// quitting and switching data (`shutdown` saves it if the app is told to stop). Only done
    /// while reading; failures are ignored since this happens in the background.
    fn save_place(&mut self) {
        let Some(place) = self.reading_place() else { return };
        if self.saved_place.as_ref() == Some(&place) {
            return;
        }
        store_place(&mut self.settings, &place);
        let _ = self.settings.save();
        self.saved_place = Some(place);
    }

    /// The saved place, if it still exists in this title.
    fn saved_place(&self) -> Option<Place> {
        let group = self.title.group(self.settings.get("last_place.book")?)?;
        let topic: i32 = self.settings.get("last_place.topic")?.parse().ok()?;
        if topic < group.first || topic > group.last || self.title.topic(topic).is_none() {
            return None;
        }
        let num = |k: &str| self.settings.get(k).and_then(|v| v.parse().ok()).unwrap_or(0);
        Some(Place { book: group.name.clone(), topic, anchor: Anchor::new(num("last_place.paragraph"), num("last_place.word")) })
    }
}

/// `area` with its middle moved `shift` columns to the right (negative: to the left), by leaving out
/// twice as many on the other side.
fn shifted(area: Rect, shift: i32) -> Rect {
    let cut = u16::try_from(shift.unsigned_abs() * 2).unwrap_or(u16::MAX).min(area.width);
    let x = if shift > 0 { area.x + cut } else { area.x };
    Rect::new(x, area.y, area.width - cut, area.height)
}

/// The title bar's position: the chapter in the book and the line in the chapter. The numbers that
/// change are padded to the width of their totals, so the text keeps its width while scrolling.
fn position_text(chapter: usize, chapters: usize, line: usize, lines: usize) -> String {
    let (chapters, lines) = (chapters.to_string(), lines.to_string());
    format!("{chapter:>0$}/{chapters}  line {line:>1$}/{lines}", chapters.len(), lines.len())
}

/// Sets the `last_place` settings to `place`.
fn store_place(settings: &mut Settings, place: &Place) {
    settings.set("last_place.book", &place.book);
    settings.set("last_place.topic", &place.topic.to_string());
    settings.set("last_place.paragraph", &place.anchor.paragraph.to_string());
    settings.set("last_place.word", &place.anchor.word.to_string());
}

/// Runs the app: finds the data (or asks for it), then the browser. Opening other data from the
/// options menu restarts the browser on it.
pub fn run() -> io::Result<()> {
    let mut terminal = ratatui::init();
    // ratatui's panic hook restores the screen; mouse reporting must be switched off too, or
    // after a crash the shell fills with escape codes whenever the mouse moves.
    let restore_screen = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        restore_screen(info);
    }));
    shutdown::install();
    let result = execute!(io::stdout(), EnableMouseCapture).and_then(|()| run_app(&mut terminal));
    shutdown::set_place(None);
    let _ = execute!(io::stdout(), DisableMouseCapture);
    // Not `ratatui::restore`, which prints its error: printing to a terminal that has been closed
    // panics.
    let _ = ratatui::try_restore();
    result
}

fn run_app(terminal: &mut DefaultTerminal) -> io::Result<()> {
    // Read once. The locate screen and then each browser change and save them, and a browser
    // hands them back when it ends.
    let mut settings = Settings::load();
    let reduced = Prefs::load(&settings).reduced_memory;
    // Data on a CD is offered on the locate screen rather than opened, unless it was chosen before.
    let discs = orc::disc_folders();
    let folders = data_search_folders(&settings).filter(|(f, source)| source.is_none() || !on_disc(f, &discs));
    let search = search_for_data(folders, reduced);
    // Why data that was there wouldn't open: said where it's found instead, or by the locate screen.
    let mut failed = search.failed;
    // Found by searching rather than in the folder chosen before: remember it, and say where.
    let mut found_by = None;
    let mut data = search.found.map(|(title, loc, source)| {
        if let Some(source) = source {
            let not_remembered = remember_data_folder(&mut settings, &loc).err().map(|e| e.to_string());
            found_by = Some(Overlay::DataFound { source, failed: failed.take(), not_remembered });
        }
        (title, loc)
    });
    let mut status = None;
    loop {
        let (title, loc) = match data.take() {
            Some(d) => d,
            None => match locate_screen(terminal, &settings, failed.take())? {
                Some(d) => {
                    if let Err(e) = remember_data_folder(&mut settings, &d.1) {
                        status = Some(Status::error(format!("Opened, but couldn't remember the folder: {e}")));
                    }
                    d
                }
                None => return Ok(()),
            },
        };
        // Without CNT.IDX the library is empty, and the footer says why.
        let (library, no_library) = match orc::load_library(&loc, &title) {
            Ok(library) => (library, None),
            Err(e) => (Vec::new(), Some(Status::error(format!("Couldn't read CNT.IDX: {e}")))),
        };
        let mut browser = Browser::new(&title, &loc.title, library, std::mem::take(&mut settings));
        if let Some(status) = no_library.or(status.take()) {
            browser.status = Some(status);
        }
        if let Some(found) = found_by.take() {
            browser.overlay = Some(found);
        }
        let next = run_browser(terminal, &mut browser);
        // The terminal failed, most likely closed: save the place here too, as `shutdown` may not
        // get to it before the app ends.
        if next.is_err() {
            browser.save_place();
        }
        shutdown::set_place(None);
        let next = next?;
        settings = std::mem::take(&mut browser.settings);
        let browser_status = browser.status.take();
        // Done with this data's browser; the data itself may be opened again below.
        drop(browser);
        match next {
            Next::Open(next) => {
                let opened = Status::info(format!("Opened {}", display_path(&next.1.title)));
                status = Some(browser_status.unwrap_or(opened));
                data = Some(*next);
            }
            Next::Quit => return Ok(()),
            // The data is dropped with this loop's `title`, closing OBJ.aaa, and the locate
            // screen asks where it is, as on first launch.
            Next::DataLost => data = None,
        }
    }
}

/// Where the browser goes when it's left other than by quitting (`Browser::exit`).
enum Exit {
    /// Other data, opened from the options menu: the app switches to it.
    Open(Box<(Title, TitleLocation)>),
    /// Copy the CD the data is read from to this computer (Tab in Options › Data folder): the
    /// copy screen, and the copy if it's made.
    CopyCd,
    /// The data-lost window was closed: the locate screen.
    DataLost,
}

/// How the browser ends.
enum Next {
    Quit,
    /// Switch to other data, opened from the options menu or copied from the CD.
    Open(Box<(Title, TitleLocation)>),
    /// OBJ.aaa couldn't be read in reduced memory mode: ask where the data is.
    DataLost,
}

fn is_wheel(kind: MouseEventKind) -> bool {
    matches!(kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown)
}

/// Whether `next` turns the wheel the same way as `turn` does.
fn same_wheel_turn(turn: MouseEvent, next: &Event) -> bool {
    is_wheel(turn.kind) && matches!(next, Event::Mouse(m) if m.kind == turn.kind)
}

/// The browser's event loop, until it quits or switches to other data. Copying the CD (Tab in
/// Options › Data folder) happens on the way, and if it's cancelled or fails, the browser carries
/// on as it was.
fn run_browser(terminal: &mut DefaultTerminal, browser: &mut Browser) -> io::Result<Next> {
    let mut redraw = true;
    // An event read early, to see what follows a turn of the wheel.
    let mut waiting = None;
    loop {
        if std::mem::take(&mut redraw) {
            terminal.draw(|f| browser.render(f))?;
            // Drawing read a chapter that couldn't be read: draw again to say so.
            if browser.read_error.is_some() {
                redraw = true;
                continue;
            }
            // After drawing, which settles the position: what's saved if the app is told to stop.
            shutdown::set_place(browser.reading_place());
        }
        let next = match waiting.take() {
            Some(next) => next,
            None => event::read()?,
        };
        let quit = match next {
            Event::Key(k) if k.kind == KeyEventKind::Press => browser.on_key(k),
            // Mouse movement is reported constantly, and dragging does nothing, so they don't
            // redraw.
            Event::Mouse(m) if matches!(m.kind, MouseEventKind::Moved | MouseEventKind::Drag(_)) => {
                browser.on_mouse(m);
                continue;
            }
            Event::Mouse(m) => {
                let quit = browser.on_mouse(m);
                // A fast wheel turns quicker than a slow terminal draws, so of the turns waiting only the
                // last is drawn. Anything else is drawn first, a change of direction too: some windows
                // only stop at their last line when drawn.
                if is_wheel(m.kind) && event::poll(Duration::ZERO)? {
                    let next = event::read()?;
                    let same = same_wheel_turn(m, &next);
                    waiting = Some(next);
                    if same {
                        continue;
                    }
                }
                quit
            }
            Event::Resize(..) => false,
            // Nor do key releases (which Windows reports) or anything else.
            _ => continue,
        };
        redraw = true;
        if quit {
            return Ok(Next::Quit);
        }
        match browser.exit.take() {
            Some(Exit::Open(next)) => return Ok(Next::Open(next)),
            Some(Exit::DataLost) => {
                browser.save_place();
                return Ok(Next::DataLost);
            }
            Some(Exit::CopyCd) => {
                if let Some(copy) = browser.copy_the_cd(terminal)? {
                    return Ok(Next::Open(Box::new(copy)));
                }
            }
            None => {}
        }
    }
}

/// Helpers for the tests of this module and its submodules.
#[cfg(test)]
mod test_support {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    /// A browser with no data file behind it, for `Title::empty()` and a made-up library.
    pub(super) fn browser(title: &Title, library: Vec<LibraryEntry>) -> Browser<'_> {
        Browser::new(title, Path::new("OBJ.aaa"), library, Settings::default())
    }

    /// A browser on the CD's data, from `orc::test_data`.
    pub(super) fn data_browser<'a>(loc: &TitleLocation, title: &'a Title) -> Browser<'a> {
        Browser::new(title, &loc.title, orc::load_library(loc, title).expect("CNT.IDX"), Settings::default())
    }

    /// A folder of the library.
    pub(super) fn folder(id: &str, children: Vec<LibraryEntry>) -> LibraryEntry {
        LibraryEntry { id: id.into(), kind: '+', group: String::new(), label: id.into(), children }
    }

    /// Draws the screen, 100 by 24, and returns the text of row `y`.
    pub(super) fn screen_row(b: &mut Browser, y: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(100, 24)).expect("test terminal");
        term.draw(|f| b.render(f)).expect("draw");
        let buf = term.backend().buffer();
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }
}
