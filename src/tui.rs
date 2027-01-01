//! Terminal browser: library (books) -> chapters -> reader, with popups over them. This file holds
//! the `Browser` state, draws the frame and runs the event loop; each feature lives in a submodule:
//! `browse` (library, chapter list, reader), `links` (following links), `input` (keys), `mouse`,
//! `find`, `bookmark_list`, `notes`, `note_entry` and `note_editor` (margin notes), `options` (menu and theme picker), `theme`
//! (colour themes), `help` (help and About), `locate` and `locate_screen` (finding the ORC data), `tree` (grouped
//! lists) and `widgets` (shared drawing helpers and the text box).

mod bookmark_list;
mod browse;
mod copy_screen;
mod find;
mod help;
mod input;
mod links;
mod locate;
mod locate_screen;
mod mouse;
mod note_editor;
mod note_entry;
mod note_list;
mod note_picker;
mod notes;
mod options;
mod shutdown;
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
use locate::{data_search_folders, on_disc, remember_data_folder, search_for_data};
use locate_screen::locate_screen;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::test_support::browser;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// Only another turn of the wheel the same way lets drawing one be skipped.
    #[test]
    fn queued_wheel_turns_are_told_apart() {
        use ratatui::crossterm::event::MouseButton;
        use MouseEventKind::{Down, Moved, ScrollDown, ScrollLeft, ScrollUp};
        let mouse = |kind, row| MouseEvent { kind, column: 5, row, modifiers: KeyModifiers::NONE };
        let same = |a, b| same_wheel_turn(mouse(a, 1), &Event::Mouse(mouse(b, 2)));
        assert!(same(ScrollDown, ScrollDown) && same(ScrollUp, ScrollUp));
        assert!(!same(ScrollDown, ScrollUp) && !same(ScrollUp, ScrollDown));
        for other in [Moved, Down(MouseButton::Left), ScrollLeft] {
            assert!(!same(ScrollDown, other) && !same(other, other), "{other:?}");
        }
        assert!(!same_wheel_turn(mouse(ScrollDown, 1), &Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))));
    }

    /// Removing a bookmark keeps one another window added, and a failed save changes nothing.
    #[test]
    fn bookmarks_from_another_window_are_kept() {
        let title = Title::empty();
        let mark = |topic| Bookmark { place: Place { book: "A".into(), topic, anchor: Anchor::default() }, excerpt: String::new() };
        let mut b = browser(&title, Vec::new());
        b.bookmarks = vec![mark(1), mark(2)];
        bookmarks::save(&b.bookmarks).expect("saves");
        // Another process adds one: written behind this window's back.
        let path = bookmarks::path().expect("config folder");
        let text = std::fs::read_to_string(&path).expect("read");
        std::fs::write(&path, format!("[[bookmark]]\nbook = \"A\"\ntopic = 3\n{text}")).expect("write");
        let press = |b: &mut Browser, code| b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        b.open_bookmarks();
        for code in [KeyCode::Right, KeyCode::Down, KeyCode::Delete] {
            press(&mut b, code);
        }
        assert_eq!(b.bookmarks, [mark(3), mark(2)]);
        assert_eq!(bookmarks::load().expect("loads"), b.bookmarks);
        // A folder where the file should be can't be read or replaced.
        std::fs::remove_file(&path).expect("remove");
        std::fs::create_dir(&path).expect("folder");
        press(&mut b, KeyCode::Delete);
        assert_eq!(b.bookmarks, [mark(3), mark(2)], "kept");
        assert!(b.status.as_ref().is_some_and(|s| s.error && s.text.starts_with("Couldn't save bookmarks")));
    }

    /// A malformed note is reported at startup and set aside, and new notes still save.
    #[test]
    fn a_malformed_note_doesnt_stop_saving() {
        let path = marginalia::path().expect("config folder");
        std::fs::create_dir_all(path.parent().expect("config folder")).expect("config folder");
        std::fs::write(&path, "[[note]]\nbook = \"A\"\ntopic = 1O\npages = [\"mine\"]\n").expect("write");
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        let status = b.status.as_ref().expect("a message");
        assert_eq!(status.text, "1 margin note couldn't be read; it's kept as a comment in marginalia.toml");
        let place = Place { book: "B".into(), topic: 2, anchor: Anchor::default() };
        b.notes.push(Note { place, excerpt: String::new(), pages: vec!["new".into()] });
        b.save_notes().expect("saves");
        assert_eq!(marginalia::load().expect("loads"), b.notes);
        assert!(std::fs::read_to_string(&path).expect("read").contains("# pages = [\"mine\"]"));
        // Said once: the next start has nothing to report.
        assert!(browser(&title, Vec::new()).status.is_none());
    }

    /// A notes file that can't be read is said so at startup, ahead of the reading-place hint.
    #[test]
    fn a_file_that_cant_be_read_is_reported() {
        let path = marginalia::path().expect("config folder");
        std::fs::create_dir_all(path.parent().expect("config folder")).expect("config folder");
        std::fs::write(&path, b"\xff").expect("write");
        let title = Title::empty();
        let b = browser(&title, Vec::new());
        let status = b.status.as_ref().expect("a message");
        assert!(status.error);
        assert_eq!(status.text, "Couldn't read marginalia.toml (it isn't UTF-8 text); it won't be changed until it's fixed");
        let two = [("bookmarks.toml".to_string(), "x".to_string()), ("marginalia.toml".to_string(), "y".to_string())];
        assert_eq!(
            unreadable_message(&two).as_deref(),
            Some("Couldn't read bookmarks.toml, marginalia.toml; they won't be changed until they're fixed")
        );
    }

    fn screen_row(b: &mut Browser, y: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(100, 24)).expect("test terminal");
        term.draw(|f| b.render(f)).expect("draw");
        let buf = term.backend().buffer();
        (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
    }

    fn draw_at(b: &mut Browser, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let mut term = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        term.draw(|f| b.render(f)).expect("draw");
        term.backend().buffer().clone()
    }

    /// The library and chapter list use the reader's centred column: the rows, their shading and
    /// the highlight stay inside it, and a long label is cut with "…" one column before its right
    /// edge.
    #[test]
    fn the_lists_use_the_readers_column() {
        let title = Title::empty();
        let book =
            |id: &str, label: &str| LibraryEntry { id: id.into(), kind: 'G', group: "G".into(), label: label.into(), children: vec![] };
        let long = "A very long book name ".repeat(6);
        let mut b = browser(&title, vec![super::test_support::folder("F", vec![book("F.1", "Anthem"), book("F.2", long.trim())])]);
        b.status = None;
        // Wide (the default): 100 columns, centred in 120, from x 10 to 109.
        let buf = draw_at(&mut b, 120, 24);
        let y = b.body_top;
        let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        assert_eq!(row.trim_end(), format!("{}▾ F", " ".repeat(11)), "the rows start in the column");
        let style = |x: u16| buf[(x, y)].style();
        assert_eq!(style(10), style(109), "the highlight fills the column");
        assert_ne!(style(9), style(10), "and stops at its left edge");
        assert_ne!(style(110), style(109), "and its right edge");
        // Narrow: 60 columns, from x 30 to 89. The long name is cut with "…", leaving x 89 free.
        b.prefs.text_width = 0;
        let buf = draw_at(&mut b, 120, 24);
        let y = b.body_top + 2;
        assert_eq!((buf[(88, y)].symbol(), buf[(89, y)].symbol()), ("…", " "));
        assert_eq!(buf[(31, y)].symbol(), " ", "a book is indented under its folder");
    }

    /// The ruler shows beside the library and the chapter list when it's on, as in the reader.
    #[test]
    fn the_ruler_shows_beside_the_lists() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.status = None;
        for (name, view, ruler) in [
            ("library", View::Library, false),
            ("library", View::Library, true),
            ("chapters", View::Chapters, false),
            ("chapters", View::Chapters, true),
        ] {
            (b.view, b.prefs.ruler) = (view, ruler);
            let buf = draw_at(&mut b, 120, 24);
            let y = b.body_top;
            let line = if ruler { "│" } else { " " };
            // The column runs from x 10 to 109; the ruler is one column outside each edge.
            assert_eq!((buf[(8, y)].symbol(), buf[(111, y)].symbol()), (line, line), "{name}, ruler {ruler}");
        }
        // The empty chapter list's message is in the column too.
        let buf = draw_at(&mut b, 120, 24);
        assert_eq!(buf[(12, b.body_top)].symbol(), "(");
    }

    #[test]
    fn the_title_bar_says_where_you_are() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.status = None;
        let library = screen_row(&mut b, 0);
        assert_eq!(library.trim(), LIBRARY_TITLE, "the library shows the app and that it's unofficial");
        assert!(library.trim().starts_with(APP_NAME));
        b.book.label = "Anthem".into();
        b.view = View::Chapters;
        let chapters = screen_row(&mut b, 0);
        assert_eq!(chapters.trim(), "Anthem", "a chapter list shows its book");
        let (before, after) = (chapters.len() - chapters.trim_start().len(), chapters.len() - chapters.trim_end().len());
        assert!(before.abs_diff(after) <= 1, "centred: {chapters:?}");
    }

    /// Below the smallest size there's only a note, and what was drawn before can't be clicked.
    #[test]
    fn a_window_below_the_smallest_size_shows_a_note() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.status = None;
        let (width, height) = widgets::MIN_SIZE;
        let text = |b: &mut Browser, width, height| draw_at(b, width, height).content().iter().map(|c| c.symbol()).collect::<String>();
        let clickable = |b: &Browser| (0..height).any(|y| (0..width).any(|x| b.clicks.at(x, y).is_some()));
        for (small_width, small_height) in [(width - 1, height), (width, height - 1)] {
            assert!(text(&mut b, width, height).contains(LIBRARY_TITLE));
            assert!(clickable(&b), "the footer's keys");
            let shown = text(&mut b, small_width, small_height);
            assert!(shown.starts_with("Window too small for ORC-TUI (needs 75×24).") && !shown.contains('─'), "{shown}");
            assert!(!clickable(&b), "{small_width}x{small_height}");
        }
    }

    #[test]
    fn the_position_keeps_its_width_while_scrolling() {
        assert_eq!(position_text(2, 35, 1, 385), " 2/35  line   1/385");
        assert_eq!(position_text(2, 35, 10, 385), " 2/35  line  10/385");
        assert_eq!(position_text(35, 35, 385, 385), "35/35  line 385/385");
        assert_eq!(position_text(1, 1, 0, 0), "1/1  line 0/0", "a chapter with no text");
    }

    #[test]
    fn h_opens_the_help_and_the_footer_says_so() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.status = None;
        let footer = screen_row(&mut b, 23);
        assert!(footer.contains("h help") && !footer.contains("last place"), "{footer}");
        for close in [KeyCode::Char('h'), KeyCode::Esc, KeyCode::Char('q'), KeyCode::Backspace] {
            b.on_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: 0 })));
            assert!((0..24).any(|y| screen_row(&mut b, y).contains("Keys and mouse (1/4)")));
            // Right / PgDn turns pages without leaving; Left turns back without closing.
            b.on_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 1, scroll: 0 })));
            assert!((0..24).any(|y| screen_row(&mut b, y).contains("Keys and mouse (2/4)")));
            b.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 2, scroll: 0 })));
            assert!((0..24).any(|y| screen_row(&mut b, y).contains("Keys and mouse (3/4)")));
            b.on_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 3, scroll: 0 })));
            assert!((0..24).any(|y| screen_row(&mut b, y).contains("Keys and mouse (4/4)")));
            b.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
            b.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 1, scroll: 0 })));
            b.on_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: 0 })));
            // Left on page 1 stays open rather than closing.
            b.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: 0 })));
            assert!(!b.on_key(KeyEvent::new(close, KeyModifiers::NONE)));
            assert!(b.overlay.is_none(), "{close:?} closes the help");
        }
    }

    #[test]
    fn a_read_error_says_so_then_goes_to_the_locate_screen() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.read_failed("it has changed since it was opened");
        // Shown by the next frame, which may be the one that failed.
        let screen = (0..24).map(|y| screen_row(&mut b, y)).collect::<Vec<_>>().join("\n");
        assert!(matches!(b.overlay, Some(Overlay::DataLost { .. })));
        assert!(screen.contains("can no longer read the data file") && screen.contains("changed since it was opened"), "{screen}");
        // Keys that would act behind it don't.
        b.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(b.exit.is_none() && matches!(b.overlay, Some(Overlay::DataLost { .. })));
        for close in [KeyCode::Enter, KeyCode::Esc] {
            b.exit = None;
            assert!(!b.on_key(KeyEvent::new(close, KeyModifiers::NONE)), "{close:?} doesn't quit");
            assert!(matches!(b.exit, Some(Exit::DataLost)), "{close:?} goes to the locate screen");
        }
    }

    #[test]
    fn ending_a_search_shows_the_usual_key_hints() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        let search = || SearchResults {
            scope: FindScope::Chapter,
            query: "x".into(),
            hits: Vec::new(),
            truncated: false,
            current: 0,
            tree: Tree::default(),
        };
        // Esc and Backspace alike: the first press ends the search, the next goes up to the chapters.
        for key in [KeyCode::Esc, KeyCode::Backspace] {
            b.view = View::Reader;
            b.search = Some(search());
            b.status = Some(Status::info("Match 1 of 1"));
            b.on_key(KeyEvent::new(key, KeyModifiers::NONE));
            assert!(b.search.is_none(), "{key:?}");
            assert!(b.status.is_none(), "no \"Search ended\" message");
            assert!(b.view == View::Reader, "the first {key:?} only ends the search");
            b.on_key(KeyEvent::new(key, KeyModifiers::NONE));
            assert!(b.view == View::Chapters, "then {key:?} goes up to the chapter list");
        }
    }

    #[test]
    fn the_find_prompt_names_the_book_it_searches() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.view = View::Chapters;
        (b.book.group, b.book.label, b.book.chapters) = ("ANTHEM".into(), "Anthem".into(), vec![1, 2]);
        b.open_find();
        // Reading another book, then back to the prompt from the first book's matches.
        (b.book.group, b.book.label, b.view) = ("TF".into(), "The Fountainhead".into(), View::Reader);
        b.overlay = Some(Overlay::Find);
        assert!((0..24).any(|y| screen_row(&mut b, y).contains("Find in Anthem")));
    }

    #[test]
    fn tab_moves_the_find_prompt_between_the_text_the_options_and_the_checklist() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.view = View::Chapters;
        (b.book.group, b.book.label, b.book.chapters) = ("ANTHEM".into(), "Anthem".into(), vec![1, 2]);
        b.open_find();
        let mut press = |code: KeyCode, modifiers: KeyModifiers| {
            b.on_key(KeyEvent::new(code, modifiers));
            (0..24).map(|y| screen_row(&mut b, y)).collect::<Vec<_>>().join("\n")
        };
        let plain = KeyModifiers::NONE;
        // WASD types while the text box has the focus.
        for c in "wad".chars() {
            press(KeyCode::Char(c), plain);
        }
        // In the options, S moves down to "Whole word only" and Space ticks it.
        press(KeyCode::Tab, plain);
        press(KeyCode::Char('s'), plain);
        let screen = press(KeyCode::Char(' '), plain);
        assert!(screen.contains("[ ] Match case") && screen.contains("[x] Whole word only"), "{screen}");
        // In the checklist, S moves down, Space and A D tick, and nothing is typed.
        press(KeyCode::Tab, plain);
        for c in "s ad".chars() {
            press(KeyCode::Char(c), plain);
        }
        let screen = press(KeyCode::Char('w'), plain);
        assert!(screen.contains("1 of 2 ticked") && screen.contains("Find: wad "), "{screen}");
        assert!(screen.contains("[ ] Match case") && screen.contains("[x] Whole word only"), "{screen}");
        // Up from the top of the checklist goes round to the bottom, and down from the bottom of the
        // options round to the top.
        press(KeyCode::Up, plain);
        let screen = press(KeyCode::Char(' '), plain);
        assert!(screen.contains("2 of 2 ticked"), "{screen}");
        press(KeyCode::Char(' '), plain);
        press(KeyCode::BackTab, plain);
        press(KeyCode::Down, plain);
        let screen = press(KeyCode::Char(' '), plain);
        assert!(screen.contains("[x] Match case") && screen.contains("[x] Whole word only"), "{screen}");
        press(KeyCode::Char(' '), plain);
        press(KeyCode::Down, plain);
        press(KeyCode::Tab, plain);
        // Tab goes round to the text box, and Shift+Tab back the other way.
        press(KeyCode::Tab, plain);
        press(KeyCode::Char('a'), KeyModifiers::CONTROL);
        press(KeyCode::Char('x'), plain);
        press(KeyCode::BackTab, plain);
        press(KeyCode::BackTab, plain);
        let screen = press(KeyCode::Char('d'), plain);
        assert!(screen.contains("Find: xwad ") && screen.contains("1 of 2 ticked"), "{screen}");
        assert!(screen.contains("[ ] Whole word only"), "D unticked the highlighted option: {screen}");
    }
}

/// Needs the ORC data, so it only runs when asked, given the folder holding OBJ.aaa and CNT.IDX:
/// `ORC_DATA=/path/to/ORC cargo test --release -- --ignored`.
#[cfg(test)]
mod tests_with_data {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::PathBuf;
    use crate::layout::is_word_break;
    use crate::orc::books;
    use super::bookmark_list::library_order;
    use crate::layout::{LaidOutChapter, LayoutKey};
    use super::options::{option_index, Opt};
    use super::test_support::data_browser;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    #[ignore]
    fn opening_data_from_options_saves_the_place_first() {
        let (loc, title) = orc::test_data();
        let folder = loc.title.parent().expect("OBJ.aaa's folder");
        let mut b = data_browser(&loc, &title);
        let mut term = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
        // Open a chapter and scroll, then switch data before the place has been saved.
        for c in [KeyCode::End, KeyCode::Enter, KeyCode::Enter, KeyCode::PageDown] {
            b.on_key(key(c));
            term.draw(|f| b.render(f)).expect("draw");
        }
        assert!(b.view == View::Reader);
        assert!(b.reading_place().is_some() && b.saved_place != b.reading_place());
        b.overlay = Some(Overlay::DataFolder { input: TextInput::new(&folder.to_string_lossy()), message: None, on_cd: false });
        b.on_key(key(KeyCode::Enter));
        assert!(matches!(b.exit, Some(Exit::Open(_))));
        assert_eq!(b.saved_place, b.reading_place());
        assert_eq!(b.settings.data_folder().map(PathBuf::from).as_deref(), Some(folder));
    }

    #[test]
    #[ignore]
    fn the_place_is_saved_on_leaving_the_reader_not_while_reading() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        let mut term = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
        let file = crate::settings::path().expect("test config folder");
        // Open a chapter, scroll, go on to the next chapter and back through the jump history.
        for c in [KeyCode::End, KeyCode::Enter, KeyCode::Enter, KeyCode::PageDown, KeyCode::Right, KeyCode::Tab] {
            b.on_key(key(c));
            term.draw(|f| b.render(f)).expect("draw");
        }
        assert!(b.view == View::Reader);
        assert!(!file.exists(), "nothing written while reading");
        let place = b.reading_place().expect("reading");
        b.on_key(key(KeyCode::Esc));
        assert!(b.view == View::Chapters);
        let s = Settings::load();
        assert_eq!(s.get("last_place.topic"), Some(place.topic.to_string().as_str()));
        assert_eq!(s.get("last_place.paragraph"), Some(place.anchor.paragraph.to_string().as_str()));
    }

    #[test]
    #[ignore]
    fn reduced_memory_is_switched_from_the_options_menu() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        assert!(!b.prefs.reduced_memory && !title.reduced(), "off by default");
        b.overlay = Some(Overlay::Options { sel: option_index(Opt::ReducedMemory) });
        b.on_key(key(KeyCode::Enter));
        assert!(b.prefs.reduced_memory && title.reduced());
        assert_eq!(b.settings.get("ui.reduced_memory"), Some("true"));
        // Chapters still open, read from OBJ.aaa.
        b.overlay = None;
        for c in [KeyCode::End, KeyCode::Enter, KeyCode::Enter] {
            b.on_key(key(c));
        }
        assert!(b.view == View::Reader && !b.reader.text.chapter().paragraphs.is_empty());
        assert!(b.read_error.is_none());
        // A browser started with it on turns it on; and it turns off again.
        let settings = std::mem::take(&mut b.settings);
        let (_, title2) = orc::test_data();
        let mut b = Browser::new(&title2, &loc.title, Vec::new(), settings);
        assert!(title2.reduced());
        b.overlay = Some(Overlay::Options { sel: option_index(Opt::ReducedMemory) });
        b.on_key(key(KeyCode::Enter));
        assert!(!b.prefs.reduced_memory && !title2.reduced());
    }

    /// When OBJ.aaa can't be read: a failed jump leaves the reader where it was, and reduced
    /// memory that can't be turned on stays off without ending the session. Run on a copy, which
    /// is shortened, then deleted.
    #[test]
    #[ignore]
    fn failed_reads_leave_the_session_as_it_was() {
        let (loc, _) = orc::test_data();
        let dir = std::env::temp_dir().join(format!("orc-tui-failed-reads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let copy = dir.join("OBJ.aaa");
        std::fs::copy(&loc.title, &copy).expect("copy OBJ.aaa");
        let title = Title::open(&copy, false).expect("open the copy");
        let mut b = Browser::new(&title, &copy, orc::load_library(&loc, &title).expect("CNT.IDX"), Settings::default());
        for c in [KeyCode::End, KeyCode::Enter, KeyCode::Enter] {
            b.on_key(key(c));
        }
        let reading = (b.view == View::Reader, b.book.group.clone(), b.reader.chapter, b.reader.text.chapter().paragraphs.len());
        b.overlay = Some(Overlay::Options { sel: option_index(Opt::ReducedMemory) });
        b.on_key(key(KeyCode::Enter));
        assert!(title.reduced());
        b.overlay = None;
        // Shortened: going to another book's chapter fails and changes nothing.
        std::fs::OpenOptions::new().write(true).open(&copy).and_then(|f| f.set_len(1000)).expect("shorten");
        let other = b
            .library
            .entries
            .iter()
            .flat_map(|e| orc::books(std::slice::from_ref(e)))
            .find(|e| e.group != reading.1)
            .map(|e| e.group.clone());
        let other = other.expect("another book");
        let first = title.group(&other).expect("its group").first;
        assert!(!b.go_to(&other, first, Anchor::default()));
        assert_eq!((b.view == View::Reader, b.book.group.clone(), b.reader.chapter, b.reader.text.chapter().paragraphs.len()), reading);
        assert!(b.read_error.is_some() && b.reading_place().is_some(), "the place can still be saved");
        // Deleted, with the text in memory: reduced memory can't be turned on, and reading goes on.
        let copy2 = dir.join("copy2.aaa");
        std::fs::copy(&loc.title, &copy2).expect("copy again");
        let title2 = Title::open(&copy2, false).expect("open the second copy");
        std::fs::remove_file(&copy2).expect("delete");
        let mut b2 = Browser::new(&title2, &copy2, Vec::new(), Settings::default());
        b2.overlay = Some(Overlay::Options { sel: option_index(Opt::ReducedMemory) });
        b2.on_key(key(KeyCode::Enter));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!b2.prefs.reduced_memory && !title2.reduced() && b2.read_error.is_none());
        assert!(b2.status.as_ref().is_some_and(|s| s.error && s.text.starts_with("Couldn't turn on reduced memory")), "{:?}", b2.status);
        assert!(matches!(b2.overlay, Some(Overlay::Options { .. })), "the menu stays open");
    }

    #[test]
    #[ignore]
    fn places_at_the_end_of_a_chapter_show_at_the_top() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        let mut term = Terminal::new(TestBackend::new(110, 40)).expect("test terminal");
        let groups: Vec<String> = library_order(&b.library.entries).into_keys().collect();
        let mut chapters = 0;
        for g in &groups {
            let Some(range) = title.group(g) else { continue };
            for topic in (range.first..=range.last).filter(|&t| title.topic(t).is_some()) {
                let mut text = LaidOutChapter::new(title.text(topic).expect("text"));
                text.lay_out(&title, LayoutKey { width: 100, ..LayoutKey::default() });
                let Some(last) = text.lines().iter().rev().find_map(|l| l.anchor) else { continue };
                // A place on the last line opens with that line at the top, and stays the
                // reading place rather than moving up to the top of the last screenful.
                assert!(b.go_to(g, topic, last));
                term.draw(|f| b.render(f)).expect("draw");
                assert_eq!(b.reader.scroll, b.line_of(last), "{g} {topic}");
                assert_eq!(b.current_anchor(), last, "{g} {topic}");
                // End scrolls until the last line is the top one: line N/N.
                b.on_key(key(KeyCode::End));
                term.draw(|f| b.render(f)).expect("draw");
                assert_eq!(b.reader.scroll + 1, b.reader.text.lines().len(), "{g} {topic}");
                chapters += 1;
            }
        }
        assert!(chapters >= 687, "{chapters} chapters checked");
    }

    #[test]
    #[ignore]
    fn every_screen_draws_at_many_window_sizes() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        // Bookmarks in two books: two in a chapter and one in the next, for the grouped list.
        let groups: Vec<String> = books(&b.library.entries).map(|e| e.group.clone()).collect();
        b.bookmarks = groups
            .iter()
            .filter_map(|g| title.group(g).map(|r| (g, r.first)))
            .take(2)
            .flat_map(|(g, first)| {
                [(first, 0), (first, 1), (first + 1, 0)].map(|(topic, p)| Bookmark {
                    place: Place { book: g.clone(), topic, anchor: Anchor::new(p, 0) },
                    excerpt: "Excerpt".into(),
                })
            })
            .collect();
        // Margin notes in the same places, one with two pages and one long enough to wrap.
        let long = "A note long enough to wrap onto several lines of the margin. ".repeat(3);
        b.notes = b
            .bookmarks
            .iter()
            .enumerate()
            .map(|(i, m)| Note {
                place: m.place.clone(),
                excerpt: String::new(),
                pages: vec![long.clone(), format!("Page two of note {i}")],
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
            ("help page 2", vec![key(KeyCode::Char('h')), right]),
            ("help page 3", vec![key(KeyCode::Char('h')), right, right]),
            ("help page 4", vec![key(KeyCode::Char('h')), right, right, right]),
            ("help at the end", vec![key(KeyCode::Char('h')), end]),
            ("bookmarks", vec![key(KeyCode::Char('b'))]),
            ("bookmarks opened", vec![key(KeyCode::Char('b')), right, down, right, down]),
            ("find", vec![key(KeyCode::Char('f'))]),
            ("results", vec![key(KeyCode::Char('f')), key(KeyCode::Char('x')), enter]),
            ("results opened", vec![key(KeyCode::Char('f')), key(KeyCode::Char('x')), enter, right, down, right, down]),
            ("chapters", vec![end, enter]),
            ("bookmarks in a book", vec![end, enter, key(KeyCode::Char('b'))]),
            ("notes", vec![key(KeyCode::Char('m'))]),
            ("notes opened", vec![key(KeyCode::Char('m')), right, down, right, down]),
            ("notes in a book", vec![end, enter, key(KeyCode::Char('m'))]),
            ("notes, asking", vec![key(KeyCode::Char('m')), right, down, right, down, key(KeyCode::Delete)]),
            ("reader", reader.clone()),
            ("reader at the end", reader_end),
            ("reader, a note's page turned", [reader.clone(), vec![key(KeyCode::Char('+'))]].concat()),
            ("picking a note", [reader.clone(), vec![key(KeyCode::Char('M'))]].concat()),
            ("picking New note", [reader.clone(), vec![key(KeyCode::Char('M')), end]].concat()),
            ("picker, asking", [reader.clone(), vec![key(KeyCode::Char('M')), key(KeyCode::Delete)]].concat()),
            // With notes on screen M opens the picker, and End and Enter choose New note; without,
            // End does nothing and Enter chooses the line.
            ("writing a note", [reader.clone(), vec![key(KeyCode::Char('M')), end, enter, key(KeyCode::Char('x'))]].concat()),
            (
                "writing a note, asking",
                [reader.clone(), vec![key(KeyCode::Char('M')), end, enter, key(KeyCode::Char('x')), key(KeyCode::Esc)]].concat(),
            ),
            ("changing a note", [reader.clone(), vec![key(KeyCode::Char('M')), enter]].concat()),
            (
                "changing a note, asking",
                [reader.clone(), vec![key(KeyCode::Char('M')), enter, KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)]].concat(),
            ),
            ("reader match", [reader, vec![key(KeyCode::Char('f')), key(KeyCode::Char('e')), enter]].concat()),
            ("data folder", [vec![key(KeyCode::Char('o'))], vec![down; option_index(Opt::DataFolder)], vec![enter]].concat()),
        ];
        // Around the smallest size, and a few ordinary ones.
        let (min_width, min_height) = widgets::MIN_SIZE;
        let widths = [1, 24, min_width - 1, min_width, min_width + 1, 80, 120, 200];
        let heights = [1, 8, min_height - 1, min_height, min_height + 1, 30, 60];
        for (side, (name, keys)) in notes::Side::ALL.into_iter().flat_map(|side| screens.iter().map(move |s| (side, s))) {
            b.prefs.margin_notes = side;
            for (&w, &h) in widths.iter().flat_map(|w| heights.iter().map(move |h| (w, h))) {
                b.overlay = None;
                b.view = View::Library;
                b.search = None;
                // The query box keeps its text between finds; start each with an empty one.
                b.find.query = TextInput::default();
                b.library.sel = 0;
                let mut term = Terminal::new(TestBackend::new(w, h)).expect("test terminal");
                for k in std::iter::once(None).chain(keys.iter().map(Some)) {
                    if let Some(k) = k {
                        b.on_key(*k);
                    }
                    term.draw(|f| b.render(f)).unwrap_or_else(|e| panic!("{name} at {w}x{h}: {e}"));
                }
                // The footer's rule, so from the smallest size up the screens themselves are tested.
                let drawn = h > 1 && term.backend().buffer()[(0, h - 2)].symbol() == "─";
                assert_eq!(drawn, w >= min_width && h >= min_height, "{name} at {w}x{h}");
                if *name == "data folder" {
                    assert!(matches!(b.overlay, Some(Overlay::DataFolder { .. })), "{name} at {w}x{h}");
                }
            }
        }
    }

    /// Following a link, a bookmark or a search match while reading can be stepped back with Tab
    /// and forward again with Shift+Tab, pressing keys and drawing as the app does.
    #[test]
    #[ignore]
    fn tab_steps_back_through_jumps() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        let mut term = Terminal::new(TestBackend::new(100, 30)).expect("test terminal");
        let mut press = |b: &mut Browser, code, mods| {
            b.on_key(KeyEvent::new(code, mods));
            term.draw(|f| b.render(f)).expect("draw");
        };
        // The first book's index, and a link in it.
        let (group, index) = books(&b.library.entries)
            .find_map(|e| {
                let g = title.group(&e.group)?;
                let t = (g.first..=g.last).find(|&t| title.topic(t).is_some_and(|t| t.title.contains("Index")))?;
                Some((e.group.clone(), t))
            })
            .expect("a book with an index");
        assert!(b.go_to(&group, index, Anchor::default()));
        press(&mut b, KeyCode::Down, KeyModifiers::NONE);
        let start = b.reading_place().expect("reading");
        press(&mut b, KeyCode::Char('r'), KeyModifiers::NONE);
        press(&mut b, KeyCode::Enter, KeyModifiers::NONE);
        let landed = b.reading_place().expect("reading");
        assert_ne!(landed.topic, start.topic, "the link leads to another chapter");
        assert!(b.history.can_go_back(), "following a link is recorded");

        press(&mut b, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(b.status, None, "Tab went back");
        assert_eq!(b.reading_place(), Some(start.clone()), "Tab returns to where the link was followed");
        press(&mut b, KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(b.status, None, "Shift+Tab went forward");
        assert_eq!(b.reading_place().map(|p| p.topic), Some(landed.topic), "Shift+Tab returns to the link's page");
    }

    /// Tab remembers places reached from the library and chapter lists, and chapter turns, as
    /// well as jumps made while reading.
    #[test]
    #[ignore]
    fn tab_remembers_every_way_of_arriving() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        let mut term = Terminal::new(TestBackend::new(100, 30)).expect("test terminal");
        let mut press = |b: &mut Browser, code| {
            b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
            term.draw(|f| b.render(f)).expect("draw");
        };
        let groups: Vec<String> = books(&b.library.entries).map(|e| e.group.clone()).collect();
        let first_topic = |group: &str| {
            let g = title.group(group).expect("book");
            (g.first..=g.last).find(|&t| title.topic(t).is_some()).expect("a chapter")
        };
        let (first, second) = (&groups[0], &groups[1]);

        // Reading the first book a few lines down, then off to the library.
        assert!(b.go_to(first, first_topic(first), Anchor::default()));
        for _ in 0..3 {
            press(&mut b, KeyCode::Down);
        }
        let read = b.reading_place().expect("reading");
        press(&mut b, KeyCode::Esc);
        assert!(b.view == View::Chapters, "Esc goes up a level, like Backspace");
        press(&mut b, KeyCode::Esc);
        assert!(b.view == View::Library);

        // A bookmark in another book, opened from the library's list.
        let mark = Place { book: second.clone(), topic: first_topic(second), anchor: Anchor::default() };
        b.bookmarks = vec![Bookmark { place: mark.clone(), excerpt: String::new() }];
        press(&mut b, KeyCode::Char('b'));
        press(&mut b, KeyCode::End);
        press(&mut b, KeyCode::Enter);
        assert_eq!(b.reading_place(), Some(mark.clone()), "went to the bookmark");
        press(&mut b, KeyCode::Tab);
        assert_eq!(b.reading_place(), Some(read.clone()), "Tab goes back to the place read before the library");
        press(&mut b, KeyCode::BackTab);
        assert_eq!(b.reading_place(), Some(mark), "Shift+Tab goes forward to the bookmark");

        // A chapter opened from the chapter list, then a chapter turn.
        let chapter = b.reader.chapter;
        let at_mark = b.reading_place().expect("reading");
        press(&mut b, KeyCode::Backspace);
        assert!(b.view == View::Chapters);
        press(&mut b, KeyCode::Down);
        press(&mut b, KeyCode::Enter);
        assert_eq!(b.reader.chapter, chapter + 1, "opened the next chapter from the list");
        press(&mut b, KeyCode::Right);
        assert_eq!(b.reader.chapter, chapter + 2, "turned a chapter");
        press(&mut b, KeyCode::Tab);
        assert_eq!(b.reader.chapter, chapter + 1, "Tab undoes the chapter turn");
        press(&mut b, KeyCode::Tab);
        assert_eq!(b.reading_place(), Some(at_mark), "and then the chapter opened from the list");
        press(&mut b, KeyCode::Tab);
        assert_eq!(b.reading_place(), Some(read), "and then the bookmark");
        press(&mut b, KeyCode::Tab);
        assert_eq!(b.status, Some(Status::info("No earlier place")));
    }

    /// While reading, the title bar shows the book, the chapter's title and the position, right from
    /// the first frame after a chapter opens (the chapter is laid out before the title bar is drawn).
    #[test]
    #[ignore]
    fn the_title_bar_shows_the_book_chapter_and_position_while_reading() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        let mut term = Terminal::new(TestBackend::new(120, 30)).expect("test terminal");
        let group = books(&b.library.entries).next().expect("a book").group.clone();
        let g = title.group(&group).expect("book");
        let topic = (g.first..=g.last).find(|&t| title.topic(t).is_some()).expect("a chapter");
        assert!(b.go_to(&group, topic, Anchor::default()));
        let mut row = |b: &mut Browser| {
            term.draw(|f| b.render(f)).expect("draw");
            let buf = term.backend().buffer();
            (0..buf.area.width).map(|x| buf[(x, 0)].symbol()).collect::<String>()
        };
        let first = row(&mut b);
        let lines = b.reader.text.lines().len();
        assert!(lines > 0);
        let chapter = title.topic(topic).map(chapter_label).expect("a title");
        assert!(first.starts_with(&format!(" {}", b.book.label)), "the book on the left: {first:?}");
        assert!(first.contains(&chapter), "the chapter's title: {first:?}");
        let position = |line| position_text(1, b.book.chapters.len(), line, lines);
        let (at_first, at_last) = (position(1), position(b.max_scroll() + 1));
        assert!(first.ends_with(&format!(" {at_first} ")), "the position, at once: {first:?}");
        assert!(!first.contains(BOOKMARK_MARK));
        // Centred in the window, as the text is.
        let title_at = |row: &str| row.find(&chapter).map(|byte| row[..byte].chars().count());
        let centred = Some((120 - chapter.chars().count()) / 2);
        assert_eq!(title_at(&first), centred, "{first:?}");
        // A bookmark on screen puts the star before the position.
        b.on_key(KeyEvent::new(KeyCode::Char('B'), KeyModifiers::NONE));
        let marked = row(&mut b);
        assert!(marked.ends_with(&format!(" {BOOKMARK_MARK} {at_first} ")), "{marked:?}");
        assert_eq!(title_at(&marked), centred, "the star doesn't move the title: {marked:?}");
        // Nor does scrolling to the end.
        b.on_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        let last = row(&mut b);
        assert!(last.ends_with(&format!(" {at_last} ")), "{last:?}");
        assert_eq!(title_at(&last), centred, "{last:?}");
    }

    /// With the ruler on, a bookmarked line's star is drawn over the left ruler line.
    #[test]
    #[ignore]
    fn the_bookmark_star_shows_over_the_ruler() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        b.prefs.ruler = true;
        let group = books(&b.library.entries).next().expect("a book").group.clone();
        let g = title.group(&group).expect("book");
        let topic = (g.first..=g.last).find(|&t| title.topic(t).is_some()).expect("a chapter");
        assert!(b.go_to(&group, topic, Anchor::default()));
        let mut term = Terminal::new(TestBackend::new(120, 30)).expect("test terminal");
        term.draw(|f| b.render(f)).expect("draw");
        b.on_key(KeyEvent::new(KeyCode::Char('B'), KeyModifiers::NONE));
        term.draw(|f| b.render(f)).expect("draw");
        let buf = term.backend().buffer();
        // Wide: the text runs from x 10, so the ruler and the star are at x 8.
        let (top, bottom) = (b.body_top, b.body_top + b.body_height as u16 - 1);
        assert_eq!(buf[(8, top)].symbol(), BOOKMARK_MARK, "the star on the bookmarked line");
        assert_eq!(buf[(8, bottom)].symbol(), "│", "the ruler elsewhere");
    }

    /// While reading, B adds a bookmark (never removes one, since Caps Lock+b sends B), and b lists
    /// the book's bookmarks with the one on screen highlighted, so Del then removes it.
    #[test]
    #[ignore]
    fn b_lists_bookmarks_and_shift_b_adds_one() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        let mut term = Terminal::new(TestBackend::new(100, 30)).expect("test terminal");
        let mut press = |b: &mut Browser, code| {
            b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
            term.draw(|f| b.render(f)).expect("draw");
        };
        let group = books(&b.library.entries).next().expect("a book").group.clone();
        let g = title.group(&group).expect("book");
        let mut chapters = (g.first..=g.last).filter(|&t| title.topic(t).is_some());
        let (first, second) = (chapters.next().expect("a chapter"), chapters.next().expect("two chapters"));
        // Another bookmark in the same book, so the list has more than the one on screen.
        b.bookmarks =
            vec![Bookmark { place: Place { book: group.clone(), topic: second, anchor: Anchor::default() }, excerpt: String::new() }];
        assert!(b.go_to(&group, first, Anchor::default()));
        press(&mut b, KeyCode::Down);

        press(&mut b, KeyCode::Char('B'));
        assert_eq!(b.bookmarks.len(), 2);
        assert_eq!(b.status, Some(Status::info("Bookmark added; b lists this book's bookmarks")));
        let added = b.bookmarks[0].place.clone();
        assert_eq!(added.topic, first);
        // The list gives each bookmark's line, such as the chapter's last.
        let (lines, width) = (b.reader.text.lines().len(), b.reader.text.key().expect("laid out").width);
        let last = Place { anchor: b.reader.text.lines()[lines - 1].anchor.expect("text"), ..added.clone() };
        assert!(lines > 1);
        assert_eq!(b.place_line_number(&last, width), Some(lines));
        press(&mut b, KeyCode::Char('B'));
        assert_eq!(b.bookmarks.len(), 2, "B with a bookmark on screen leaves it in place");
        assert_eq!(b.status, Some(Status::info("Already bookmarked · b to manage")));

        press(&mut b, KeyCode::Char('b'));
        assert!(matches!(b.overlay, Some(Overlay::Bookmarks)));
        let order = b.listed_bookmarks();
        let keys = bookmark_list::bookmark_keys(&b.bookmarks, &order);
        let highlighted = b.bookmark_tree.selected_item(&keys).map(|i| b.bookmarks[order[i]].place.clone());
        assert_eq!(highlighted, Some(added.clone()), "the bookmark on screen starts highlighted");
        press(&mut b, KeyCode::Delete);
        assert_eq!(b.bookmarks.len(), 1);
        assert_eq!(b.bookmarks[0].place.topic, second, "Del removed the one on screen");
    }

    /// m lists the book's margin notes; Enter goes to one, and Tab comes back.
    #[test]
    #[ignore]
    fn m_lists_notes_and_enter_goes_to_one() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        (b.prefs.margin_notes, b.prefs.text_width) = (notes::Side::Right, 1);
        // Drawn before each key too, as the app is, so the notes on screen are known.
        let mut term = Terminal::new(TestBackend::new(120, 30)).expect("test terminal");
        let mut press = |b: &mut Browser, code| {
            term.draw(|f| b.render(f)).expect("draw");
            b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
            term.draw(|f| b.render(f)).expect("draw");
        };
        let group = books(&b.library.entries).next().expect("a book").group.clone();
        let g = title.group(&group).expect("book");
        let mut chapters = (g.first..=g.last).filter(|&t| title.topic(t).is_some());
        let (first, second) = (chapters.next().expect("a chapter"), chapters.next().expect("two chapters"));
        let note = |topic, page: &str| Note {
            place: Place { book: group.clone(), topic, anchor: Anchor::default() },
            excerpt: String::new(),
            pages: vec![page.into()],
        };
        b.notes = vec![note(second, "In the second chapter"), note(first, "In the first chapter")];
        assert!(b.go_to(&group, first, Anchor::default()));
        press(&mut b, KeyCode::Char('m'));
        assert!(matches!(b.overlay, Some(Overlay::Notes { .. })));
        let order = b.listed_notes();
        let keys = note_list::note_keys(&b.notes, &order);
        assert_eq!(b.note_tree.selected_item(&keys).map(|i| order[i]), Some(1), "the note on screen starts highlighted");
        press(&mut b, KeyCode::Down);
        press(&mut b, KeyCode::Enter);
        assert!(b.overlay.is_none());
        assert_eq!(b.book.chapters[b.reader.chapter], second);
        press(&mut b, KeyCode::Tab);
        assert_eq!(b.book.chapters[b.reader.chapter], first, "Tab comes back");
    }

    /// Follows every link as Enter does: each lands with its word on screen, and each page
    /// number in a book's index lands on the word just after that page's marker.
    #[test]
    #[ignore]
    fn every_link_lands_on_its_page() {
        let (loc, title) = orc::test_data();
        let mut b = data_browser(&loc, &title);
        let mut term = Terminal::new(TestBackend::new(100, 30)).expect("test terminal");
        let groups: Vec<String> = books(&b.library.entries).map(|e| e.group.clone()).collect();
        let (mut links, mut index_links) = (0, 0);
        for group in groups {
            let Some(g) = title.group(&group).cloned() else { continue };
            for topic in (g.first..=g.last).filter(|&t| title.topic(t).is_some()) {
                assert!(b.go_to(&group, topic, Anchor::default()));
                term.draw(|f| b.render(f)).expect("draw");
                let spots = b.reader.links.clone();
                let texts: Vec<String> = spots
                    .iter()
                    .map(|s| {
                        let line = |n: usize| {
                            let text = b.reader.text.runs(n).flat_map(|(t, _)| t.chars());
                            std::iter::repeat_n(' ', b.reader.text.lines()[n].indent.into()).chain(text).collect::<Vec<char>>()
                        };
                        s.parts.iter().flat_map(|p| line(p.line)[usize::from(p.col)..usize::from(p.col + p.width)].to_vec()).collect()
                    })
                    .collect();
                let index = title.topic(topic).is_some_and(|t| t.title.contains("Index"));
                for (i, text) in texts.iter().enumerate() {
                    // Back on the link's chapter, without laying it out again.
                    b.book.group.clone_from(&group);
                    b.reader.links.clone_from(&spots);
                    b.follow_link(i);
                    term.draw(|f| b.render(f)).expect("draw");
                    let landed = b.reader.landed.unwrap_or_else(|| panic!("{group} {topic}: {text:?} went nowhere"));
                    let line = b.line_of(landed);
                    assert!((b.reader.scroll..b.reader.scroll + b.body_height).contains(&line), "{group} {topic}: {text:?} off screen");
                    links += 1;
                    let page = text.trim();
                    if index && !page.is_empty() && page.bytes().all(|c| c.is_ascii_digit()) {
                        index_links += 1;
                        // Every word up to the landing one, which may start a paragraph.
                        let words: Vec<String> = b.reader.text.chapter().paragraphs[..=landed.paragraph as usize]
                            .iter()
                            .enumerate()
                            .flat_map(|(n, p)| {
                                let text = b.reader.text.chapter().paragraph_text(p);
                                let words: Vec<String> = text.split(is_word_break).filter(|w| !w.is_empty()).map(String::from).collect();
                                let keep = if n == landed.paragraph as usize { landed.word as usize + 1 } else { words.len() };
                                words.into_iter().take(keep)
                            })
                            .collect();
                        // The marker is the word before, or starts the word itself when nothing separates them.
                        let (before, word) = match words.as_slice() {
                            [.., before, word] => (before.as_str(), word.as_str()),
                            _ => ("", ""),
                        };
                        let marker = format!("_{page}>");
                        assert!(
                            before.ends_with(&marker) || word.starts_with('<') && word.contains(&marker),
                            "{group} {topic}: {page} landed on {before:?} {word:?}"
                        );
                    }
                }
            }
        }
        assert_eq!((links, index_links), (9_920, 9_341));
    }
}
