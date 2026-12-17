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
//! text is skipped. Notes are written in reading order under comments naming their books and
//! chapters; notes of books or chapters the data doesn't have are kept.

use crate::bookmarks::Place;
use crate::layout::Anchor;
use crate::settings::{self, quote, unquote, without_comment};
use std::fs;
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
    Some(settings::config_dir()?.join("marginalia.toml"))
}

/// Reads the strings of a TOML array from `text`, which starts inside the array, onto `out`.
/// Returns true if the array ends in `text`. Commas, brackets and `#` inside the quotes are the
/// note's text.
fn array_strings(text: &str, out: &mut Vec<String>) -> bool {
    let mut chars = text.char_indices();
    while let Some((start, c)) = chars.next() {
        match c {
            ']' => return true,
            '"' => {
                let mut escaped = false;
                let end = chars.by_ref().find_map(|(i, c)| {
                    let closes = c == '"' && !escaped;
                    escaped = c == '\\' && !escaped;
                    closes.then_some(i)
                });
                // No closing quote: not a string, and nothing more on the line is.
                let Some(end) = end else { return false };
                out.push(unquote(&text[start..=end]));
            }
            _ => {}
        }
    }
    false
}

/// Parses the notes file format; notes missing a book or topic, or with no text, are skipped.
fn parse(text: &str) -> Vec<Note> {
    #[derive(Default)]
    struct Partial {
        book: Option<String>,
        topic: Option<i32>,
        paragraph: usize,
        word: usize,
        excerpt: String,
        pages: Vec<String>,
    }
    let mut out = Vec::new();
    let mut cur: Option<Partial> = None;
    let mut flush = |cur: &mut Option<Partial>| {
        if let Some(Partial { book: Some(book), topic: Some(topic), paragraph, word, excerpt, mut pages }) = cur.take() {
            pages.retain(|p| !p.trim().is_empty());
            if !pages.is_empty() {
                out.push(Note { place: Place { book, topic, anchor: Anchor::new(paragraph, word) }, excerpt, pages });
            }
        }
    };
    // Inside a `pages` array that goes on over more lines.
    let mut in_pages = false;
    for line in text.lines().map(|l| without_comment(l).trim()) {
        if line == "[[note]]" {
            flush(&mut cur);
            cur = Some(Partial::default());
            in_pages = false;
            continue;
        }
        let Some(entry) = cur.as_mut() else { continue };
        if in_pages {
            in_pages = !array_strings(line, &mut entry.pages);
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "book" => entry.book = Some(unquote(v)),
            "topic" => entry.topic = unquote(v).parse().ok(),
            "paragraph" => entry.paragraph = unquote(v).parse().unwrap_or(0),
            "word" => entry.word = unquote(v).parse().unwrap_or(0),
            "excerpt" => entry.excerpt = unquote(v),
            "pages" => {
                if let Some(rest) = v.trim().strip_prefix('[') {
                    in_pages = !array_strings(rest, &mut entry.pages);
                }
            }
            _ => {}
        }
    }
    flush(&mut cur);
    out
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
        text.push_str(&format!(
            "[[note]]\nbook = {}\ntopic = {}\nparagraph = {}\nword = {}\nexcerpt = {}\npages = [\n",
            quote(&p.book),
            p.topic,
            p.anchor.paragraph,
            p.anchor.word,
            quote(&n.excerpt)
        ));
        for page in &n.pages {
            text.push_str(&format!("  {},\n", quote(page)));
        }
        text.push_str("]\n");
        last = Some((p.book.as_str(), p.topic));
    }
    text
}

/// Writes all the notes to the file, replacing it. See `format` for `book` and `chapter`.
pub fn save(notes: &[Note], book: impl Fn(&str) -> (usize, String), chapter: impl Fn(i32) -> String) -> io::Result<()> {
    let path = path().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no config folder found"))?;
    settings::write_atomic(&path, &format(notes, book, chapter))
}

/// Loads the notes; a missing or unreadable file gives none.
pub fn load() -> Vec<Note> {
    path().and_then(|p| fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(book: &str, topic: i32, paragraph: usize, word: usize, pages: &[&str]) -> Note {
        Note {
            place: Place { book: book.into(), topic, anchor: Anchor::new(paragraph, word) },
            excerpt: String::new(),
            pages: pages.iter().map(|p| p.to_string()).collect(),
        }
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
        assert_eq!(parse(text), [atlas, note("ANTHEM", 3, 0, 0, &["Commas, [brackets], # and \"quotes\" are text"]),]);
    }

    #[test]
    fn reads_pages_on_one_line() {
        let text = "[[note]]\nbook = \"TF\"\ntopic = 55\npages = [\"one\", \"two ]\"] # done\n";
        assert_eq!(parse(text), [note("TF", 55, 0, 0, &["one", "two ]"])]);
        let text = "[[note]]\nbook = \"TF\"\ntopic = 55\npages = [\"a\",\n\"b\", \"c\"]\n";
        assert_eq!(parse(text), [note("TF", 55, 0, 0, &["a", "b", "c"])]);
    }

    #[test]
    fn skips_notes_with_no_text_or_no_place() {
        let text = "[[note]]\nbook = \"TF\"\ntopic = 1\npages = [\"\", \" \\n \"]\n\n\
                    [[note]]\ntopic = 2\npages = [\"no book\"]\n\n\
                    [[note]]\nbook = \"TF\"\ntopic = 3\npages = [\"\", \"kept\", \"\"]\n";
        assert_eq!(parse(text), [note("TF", 3, 0, 0, &["kept"])]);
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
        let read = parse(&text);
        assert_eq!(read, [notes[3].clone(), notes[1].clone(), notes[0].clone(), notes[2].clone()]);
        assert!(text.contains("# Chapter 7\n[[note]]\nbook = \"TF\"\ntopic = 7\nparagraph = 1\nword = 0\nexcerpt = \"\"\npages = [\n  \"first\",\n]\n\n[[note]]"), "{text}");
    }

    /// An array left open ends at the next note rather than swallowing it.
    #[test]
    fn an_unfinished_array_ends_at_the_next_note() {
        let text = "[[note]]\nbook = \"A\"\ntopic = 1\npages = [\n\"one\",\n\
                    [[note]]\nbook = \"B\"\ntopic = 2\npages = [\"two\"]\n";
        assert_eq!(parse(text), [note("A", 1, 0, 0, &["one"]), note("B", 2, 0, 0, &["two"])]);
    }
}
