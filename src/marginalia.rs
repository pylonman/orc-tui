//! Margin notes, stored as `marginalia.toml` next to `bookmarks.toml` in the config folder:
//!
//! ```toml
//! # Atlas Shrugged
//!
//! # Part One, Chapter I
//! [[note]]
//! book = "ATLASSHRUGGED"
//! topic = 19
//! paragraph = 12
//! word = 34
//! excerpt = "It began with a few lights."
//! pages = [
//!   "First line of the note\nSecond line",
//!   "A second page",
//! ]
//! ```
//!
//! The anchor (`topic`, `paragraph`, `word`) works as a bookmark's does (see `bookmarks`), and
//! `excerpt` is the start of its line, for reading the file by hand. `pages` holds the note's pages
//! in order, each a string with its line breaks escaped. An array on one line is read too, as
//! someone editing the file by hand might write it. Empty pages are dropped, and a note with no
//! text is skipped. A malformed note is turned into a comment at the end of the file. Notes are
//! written in reading order under comments naming their books and chapters; notes of books or
//! chapters the data doesn't have are kept.

use crate::bookmarks::{Place, PlaceFields};
use crate::settings::{self, quote, unquote, without_comment};
use std::io;
use std::ops::Range;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub place: Place,
    /// The start of the note's line.
    pub excerpt: String,
    /// The note's text, a page at a time; never empty.
    pub pages: Vec<String>,
}

pub fn path() -> Option<PathBuf> {
    settings::config_file("marginalia.toml")
}

/// Reads the strings of a TOML array from `text`, which starts inside the array, onto `out`.
/// Returns true if the array ends in `text`. Commas, brackets and `#` inside the quotes are the
/// note's text; anything else outside them sets `malformed`.
fn array_strings(text: &str, out: &mut Vec<String>, malformed: &mut bool) -> bool {
    let mut chars = text.char_indices();
    while let Some((start, c)) = chars.next() {
        match c {
            ']' => {
                *malformed |= !text[start + 1..].trim().is_empty();
                return true;
            }
            '"' => {
                let mut escaped = false;
                let end = chars.by_ref().find_map(|(i, c)| {
                    let closes = c == '"' && !escaped;
                    escaped = c == '\\' && !escaped;
                    closes.then_some(i)
                });
                // No closing quote: not a string, and nothing more on the line is.
                let Some(end) = end else {
                    *malformed = true;
                    return false;
                };
                out.push(unquote(&text[start..=end]));
            }
            c => *malformed |= c != ',' && !c.is_whitespace(),
        }
    }
    false
}

/// Parses the notes file format; notes with no text are skipped. Also returns the lines of each
/// malformed note: one with no book or topic, a number that isn't one, a page without its quotes,
/// or anything else that isn't part of a note.
fn parse(text: &str) -> (Vec<Note>, Vec<Range<usize>>) {
    #[derive(Default)]
    struct Partial {
        /// The line it starts on.
        start: usize,
        place: PlaceFields,
        excerpt: String,
        pages: Vec<String>,
        malformed: bool,
    }
    let (mut out, mut malformed) = (Vec::new(), Vec::new());
    let mut flush = |cur: Option<Partial>, end: usize| {
        let Some(mut e) = cur else { return };
        e.pages.retain(|p| !p.trim().is_empty());
        if e.pages.is_empty() && !e.malformed {
            return;
        }
        match e.place.place() {
            Some(place) if !e.malformed => out.push(Note { place, excerpt: e.excerpt, pages: e.pages }),
            _ => malformed.push(e.start..end),
        }
    };
    let mut cur: Option<Partial> = None;
    // Inside a `pages` array that goes on over more lines.
    let mut in_pages = false;
    for (n, line) in text.lines().map(|l| without_comment(l).trim()).enumerate() {
        if line.is_empty() {
            continue;
        }
        // Any heading starts a note, so a mistyped one doesn't spoil the note before it.
        if line == "[[note]]" || (line.starts_with('[') && !in_pages) || cur.is_none() {
            flush(cur.take(), n);
            cur = Some(Partial { start: n, malformed: line != "[[note]]", ..Partial::default() });
            in_pages = false;
            continue;
        }
        let Some(entry) = cur.as_mut() else { continue };
        if in_pages {
            in_pages = !array_strings(line, &mut entry.pages, &mut entry.malformed);
            continue;
        }
        match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
            Some((k, v)) if entry.place.read(k, v) => {}
            Some(("excerpt", v)) => entry.excerpt = unquote(v),
            Some(("pages", v)) if v.starts_with('[') => in_pages = !array_strings(&v[1..], &mut entry.pages, &mut entry.malformed),
            _ => entry.malformed = true,
        }
    }
    flush(cur, text.lines().count());
    (out, malformed)
}

/// Turns malformed notes in the notes file into comments (see `settings::set_aside`), before it's
/// loaded, and returns how many there were.
pub fn set_aside_malformed() -> io::Result<usize> {
    settings::set_aside(path(), |text| parse(text).1)
}

/// The notes file's text: the notes in reading order, by `book` (a book's place in the library,
/// which puts books it doesn't list last, and its name) then chapter, with a comment naming each
/// book and `chapter`.
fn format(notes: &[Note], book: impl Fn(&str) -> (usize, String), chapter: impl Fn(i32) -> String) -> String {
    let mut order: Vec<&Note> = notes.iter().collect();
    // Stable: notes at the same place keep their order.
    order.sort_by_cached_key(|n| (book(&n.place.book).0, n.place.book.clone(), n.place.topic, n.place.anchor));
    let mut text = String::from("# orc-tui margin notes\n");
    let mut last: Option<(&str, i32)> = None;
    for n in order {
        let p = &n.place;
        if last.map(|(b, _)| b) != Some(p.book.as_str()) {
            text.push_str(&format!("\n# {}\n", book(&p.book).1));
        }
        if last != Some((p.book.as_str(), p.topic)) {
            text.push_str(&format!("\n# {}\n", chapter(p.topic)));
        } else {
            text.push('\n');
        }
        text.push_str("[[note]]\n");
        text.push_str(&p.to_toml());
        text.push_str(&format!("excerpt = {}\npages = [\n", quote(&n.excerpt)));
        for page in &n.pages {
            text.push_str(&format!("  {},\n", quote(page)));
        }
        text.push_str("]\n");
        last = Some((p.book.as_str(), p.topic));
    }
    text
}

/// Writes all the notes to the file, replacing it, unless it couldn't be read when it was loaded.
/// See `format` for `book` and `chapter`.
pub fn save(notes: &[Note], book: impl Fn(&str) -> (usize, String), chapter: impl Fn(i32) -> String) -> io::Result<()> {
    settings::save_config(path(), &format(notes, book, chapter))
}

/// Loads the notes; none if there's no file yet. A file that can't be read is an error, and
/// `save` then leaves it alone.
pub fn load() -> io::Result<Vec<Note>> {
    Ok(parse(&settings::load_config(path())?).0)
}

/// The notes in the file, if it has changed since it was last loaded or saved here (see
/// `settings::config_changed`).
pub fn reload() -> io::Result<Option<Vec<Note>>> {
    if !settings::config_changed(path())? {
        return Ok(None);
    }
    set_aside_malformed()?;
    load().map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Anchor;

    fn note(book: &str, topic: i32, paragraph: usize, word: usize, pages: &[&str]) -> Note {
        Note {
            place: Place { book: book.into(), topic, anchor: Anchor::new(paragraph, word) },
            excerpt: String::new(),
            pages: pages.iter().map(|p| p.to_string()).collect(),
        }
    }

    /// The notes in `text`, none of them malformed.
    fn parsed(text: &str) -> Vec<Note> {
        let (notes, malformed) = parse(text);
        assert_eq!(malformed, [], "{text}");
        notes
    }

    #[test]
    fn reads_pages_over_several_lines() {
        let text = r#"# Atlas Shrugged

# Part One, Chapter I
[[note]]
book = "ATLAS"
topic = 1234
paragraph = 12
word = 0
excerpt = "Who is John Galt?"
pages = [
  "First line\nSecond line",   # a comment
  "A second page",
]

[[note]]
book = "ANTHEM"
topic = "3"
pages = [
  "Commas, [brackets], # and \"quotes\" are text"
]
"#;
        let mut atlas = note("ATLAS", 1234, 12, 0, &["First line\nSecond line", "A second page"]);
        atlas.excerpt = "Who is John Galt?".into();
        assert_eq!(parsed(text), [atlas, note("ANTHEM", 3, 0, 0, &["Commas, [brackets], # and \"quotes\" are text"]),]);
    }

    #[test]
    fn reads_pages_on_one_line() {
        let text = "[[note]]\nbook = \"TF\"\ntopic = 55\npages = [\"one\", \"two ]\"] # done\n";
        assert_eq!(parsed(text), [note("TF", 55, 0, 0, &["one", "two ]"])]);
        let text = "[[note]]\nbook = \"TF\"\ntopic = 55\npages = [\"a\",\n\"b\", \"c\"]\n";
        assert_eq!(parsed(text), [note("TF", 55, 0, 0, &["a", "b", "c"])]);
    }

    #[test]
    fn skips_notes_with_no_text() {
        let text = "[[note]]\nbook = \"TF\"\ntopic = 1\npages = [\"\", \" \\n \"]\n\n\
                    [[note]]\n\n\
                    [[note]]\nbook = \"TF\"\ntopic = 3\npages = [\"\", \"kept\", \"\"]\n";
        assert_eq!(parsed(text), [note("TF", 3, 0, 0, &["kept"])]);
    }

    /// Notes are written in reading order, books the library doesn't list last, under headings,
    /// and read back as they were.
    #[test]
    fn notes_are_written_in_reading_order_and_read_back() {
        let mut quoted = note("TF", 7, 3, 1, &["Quotes \" and \\ back\nslashes, [brackets], # hash", "two"]);
        quoted.excerpt = "The \"excerpt\"".into();
        let notes =
            vec![note("TF", 9, 0, 0, &["later chapter"]), quoted, note("LOST", 1, 0, 0, &["gone book"]), note("TF", 7, 1, 0, &["first"])];
        let book = |b: &str| match b {
            "TF" => (0, "The Fountainhead".to_string()),
            other => (usize::MAX, other.to_string()),
        };
        let text = format(&notes, book, |t| format!("Chapter {t}"));
        let headings: Vec<&str> = text.lines().filter(|l| l.starts_with('#')).collect();
        assert_eq!(headings, ["# orc-tui margin notes", "# The Fountainhead", "# Chapter 7", "# Chapter 9", "# LOST", "# Chapter 1"]);
        let read = parsed(&text);
        assert_eq!(read, [notes[3].clone(), notes[1].clone(), notes[0].clone(), notes[2].clone()]);
        assert!(text.contains("# Chapter 7\n[[note]]\nbook = \"TF\"\ntopic = 7\nparagraph = 1\nword = 0\nexcerpt = \"\"\npages = [\n  \"first\",\n]\n\n[[note]]"), "{text}");
    }

    /// An array left open ends at the next note rather than swallowing it.
    #[test]
    fn an_unfinished_array_ends_at_the_next_note() {
        let text = "[[note]]\nbook = \"A\"\ntopic = 1\npages = [\n\"one\",\n\
                    [[note]]\nbook = \"B\"\ntopic = 2\npages = [\"two\"]\n";
        assert_eq!(parsed(text), [note("A", 1, 0, 0, &["one"]), note("B", 2, 0, 0, &["two"])]);
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // One range of lines is meant.
    fn finds_malformed_notes() {
        let good = "[[note]]\nbook = \"B\"\ntopic = 2\npages = [\"two\"]\n";
        let place = "book = \"A\"\ntopic = 1\n";
        for bad in [
            "book = \"A\"\ntopic = 1O\npages = [\"a\"]\n".to_string(),
            "topic = 1\npages = [\"a\"]\n".to_string(),
            format!("{place}paragraph = 1x\npages = [\"a\"]\n"),
            format!("{place}pages = [\n\"a,\n\"b\",\n]\n"),
            format!("{place}pages = ['a']\n"),
            format!("{place}pages = [\"say \"hi\" twice\"]\n"),
            format!("{place}pages = [\"a\"], \"b\"]\n"),
            format!("{place}pages = \"a\"\n"),
            format!("{place}page = [\"a\"]\n"),
        ] {
            let two = note("B", 2, 0, 0, &["two"]);
            let end = 5 + bad.lines().count();
            assert_eq!(parse(&format!("{good}[[note]]\n{bad}{good}")), (vec![two.clone(), two], vec![4..end]), "{bad}");
        }
    }

    /// A malformed note becomes a comment that later saves keep, leaving the headings of others.
    #[test]
    fn malformed_notes_are_set_aside_and_kept() {
        let file = path().expect("config folder");
        std::fs::create_dir_all(file.parent().expect("config folder")).expect("config folder");
        let bad = "[[note]]\nbook = \"A\"\ntopic = 1O\npages = [\n  \"mine\",\n]\n";
        let good = "\n# Chapter 2\n[[note]]\nbook = \"B\"\ntopic = 2\npages = [\"two\"]\n";
        std::fs::write(&file, format!("{bad}{good}")).expect("write");
        assert_eq!(set_aside_malformed().expect("set aside"), 1);
        let aside = "\n# Entries ORC-TUI couldn't read:\n# [[note]]\n# book = \"A\"\n# topic = 1O\n# pages = [\n#   \"mine\",\n# ]\n";
        let read = || std::fs::read_to_string(&file).expect("read");
        assert_eq!(read(), format!("{good}{aside}"));
        assert_eq!(load().expect("loads"), [note("B", 2, 0, 0, &["two"])]);
        save(&[], |b| (0, b.to_string()), |t| t.to_string()).expect("saves");
        assert_eq!(read(), format!("# orc-tui margin notes\n{aside}"));
    }
}
