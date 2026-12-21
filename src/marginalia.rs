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
//! text is skipped. Anything else that isn't understood, such as a mistyped number, keeps the file
//! from being written over until it's fixed. Notes are written in reading order under comments naming their books and
//! chapters; notes of books or chapters the data doesn't have are kept.

use crate::bookmarks::{Place, PlaceFields};
use crate::settings::{self, quote, unquote, without_comment, Problem};
use std::io;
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
/// note's text; anything else outside them is a problem on line `line`.
fn array_strings(text: &str, out: &mut Vec<String>, line: usize, problem: &mut Problem) -> bool {
    let mut chars = text.char_indices();
    while let Some((start, c)) = chars.next() {
        match c {
            ']' => {
                if !text[start + 1..].trim().is_empty() {
                    problem.add(line, "text after the pages' ]");
                }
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
                    problem.add(line, "a page has no closing quote");
                    return false;
                };
                out.push(unquote(&text[start..=end]));
            }
            c if c == ',' || c.is_whitespace() => {}
            _ => problem.add(line, "text outside a page's quotes"),
        }
    }
    false
}

/// Parses the notes file format. Notes missing a book or topic, or with no text, are skipped, and
/// the first thing that isn't understood is returned too, as saving would lose it. A note with no
/// text has nothing to lose, so it's not a problem.
fn parse(text: &str) -> (Vec<Note>, Problem) {
    #[derive(Default)]
    struct Partial {
        /// The line the note starts on.
        line: usize,
        place: PlaceFields,
        excerpt: String,
        pages: Vec<String>,
    }
    let (mut out, mut problem) = (Vec::new(), Problem::default());
    let mut flush = |cur: Option<Partial>, problem: &mut Problem| {
        let Some(Partial { line, place, excerpt, mut pages }) = cur else { return };
        pages.retain(|p| !p.trim().is_empty());
        if !pages.is_empty() {
            out.extend(place.place(line, problem).map(|place| Note { place, excerpt, pages }));
        }
    };
    let mut cur: Option<Partial> = None;
    // Inside a `pages` array that goes on over more lines.
    let mut in_pages = false;
    for (n, line) in (1..).zip(text.lines().map(|l| without_comment(l).trim())) {
        if line.is_empty() {
            continue;
        }
        if line == "[[note]]" {
            flush(cur.take(), &mut problem);
            cur = Some(Partial { line: n, ..Partial::default() });
            in_pages = false;
            continue;
        }
        if let Some(entry) = cur.as_mut().filter(|_| in_pages) {
            in_pages = !array_strings(line, &mut entry.pages, n, &mut problem);
            continue;
        }
        let (Some(entry), Some((k, v))) = (cur.as_mut(), line.split_once('=')) else {
            problem.add(n, "not part of a note");
            continue;
        };
        match k.trim() {
            k if entry.place.read(k, v, n, &mut problem) => {}
            "excerpt" => entry.excerpt = unquote(v),
            "pages" => {
                if let Some(rest) = v.trim().strip_prefix('[') {
                    in_pages = !array_strings(rest, &mut entry.pages, n, &mut problem);
                } else {
                    problem.add(n, "pages isn't a list in [ ]");
                }
            }
            k => problem.add(n, &format!("unknown name {k}")),
        }
    }
    flush(cur, &mut problem);
    (out, problem)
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
/// `save` then leaves it alone, as it does one with something in it that isn't understood, whose
/// other notes are loaded.
pub fn load() -> io::Result<Vec<Note>> {
    let (notes, problem) = parse(&settings::load_config(path())?);
    problem.protect(path());
    Ok(notes)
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

    /// The notes in `text`, all of which is understood.
    fn parsed(text: &str) -> Vec<Note> {
        let (notes, problem) = parse(text);
        assert_eq!(problem, Problem::default(), "{text}");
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
        let text = "[[note]]\nbook = \"TF\"\ntopic = 1\npages = [\"\", \" \\n \"]\n\n[[note]]\n\n\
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

    /// Whatever saving would lose or change is reported, with its line, and the notes that are
    /// understood are still read.
    #[test]
    fn what_isnt_understood_is_reported() {
        let good = "[[note]]\nbook = \"B\"\ntopic = 2\npages = [\"two\"]\n";
        let place = "[[note]]\nbook = \"A\"\ntopic = 1\n";
        for (text, line, what) in [
            ("[[note]]\nbook = \"A\"\ntopic = 1O\npages = [\"a\"]\n".to_string(), 3, "topic isn't a number"),
            ("[[note]]\ntopic = 1\npages = [\"a\"]\n".to_string(), 1, "no book or topic"),
            (format!("{place}paragraph = 1x\npages = [\"a\"]\n"), 4, "paragraph isn't a number"),
            (format!("{place}pages = [\n\"a,\n\"b\",\n]\n"), 5, "a page has no closing quote"),
            (format!("{place}pages = ['a']\n"), 4, "text outside a page's quotes"),
            (format!("{place}pages = [\"say \"hi\" twice\"]\n"), 4, "text outside a page's quotes"),
            (format!("{place}pages = [\"a\"], \"b\"]\n"), 4, "text after the pages' ]"),
            (format!("{place}pages = \"a\"\n"), 4, "pages isn't a list in [ ]"),
            (format!("{place}page = [\"a\"]\n"), 4, "unknown name page"),
            (format!("{place}\n[note]\n"), 5, "not part of a note"),
        ] {
            let (notes, problem) = parse(&format!("{text}\n{good}"));
            let mut expected = Problem::default();
            expected.add(line, what);
            assert_eq!(problem, expected, "{text}");
            assert_eq!(notes.last(), Some(&note("B", 2, 0, 0, &["two"])), "{text}");
        }
    }

    /// A file with a mistake in it isn't written over.
    #[test]
    fn a_file_with_a_mistake_isnt_replaced() {
        let file = path().expect("config folder");
        std::fs::create_dir_all(file.parent().expect("config folder")).expect("config folder");
        let text = "[[note]]\nbook = \"A\"\ntopic = 1O\npages = [\"mine\"]\n";
        std::fs::write(&file, text).expect("write");
        assert_eq!(load().expect("loads"), []);
        assert_eq!(settings::unreadable(), [("marginalia.toml".to_string(), "line 3: topic isn't a number".to_string())]);
        save(&[], |b| (0, b.to_string()), |t| t.to_string()).expect_err("not replaced");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), text);
    }
}
