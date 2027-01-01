//! Tests of the app as a whole: drawing its screens and moving between them. What belongs to one feature
//! is tested in that feature's file.

use super::*;
use super::test_support::{browser, folder, screen_row};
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
    let book = |id: &str, label: &str| LibraryEntry { id: id.into(), kind: 'G', group: "G".into(), label: label.into(), children: vec![] };
    let long = "A very long book name ".repeat(6);
    let mut b = browser(&title, vec![folder("F", vec![book("F.1", "Anthem"), book("F.2", long.trim())])]);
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

/// Needs the ORC data, so it only runs when asked, given the folder holding OBJ.aaa and CNT.IDX:
/// `ORC_DATA=/path/to/ORC cargo test --release -- --ignored`.
mod with_data {
    use super::*;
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
