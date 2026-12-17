//! Margin notes, stored as `marginalia.toml` next to `bookmarks.toml` in the config folder:
//!
//! ```toml
//! [[note]]
//! book = "ATLASSHRUGGED"
//! topic = 19
//! paragraph = 12
//! word = 34
//! pages = [
//!   "First line of the note\nSecond line",
//!   "A second page",
//! ]
//! ```
//!
//! The anchor (`topic`, `paragraph`, `word`) works as a bookmark's does (see `bookmarks`). `pages`
//! holds the note's pages in order, each a string with its line breaks escaped. An array on one
//! line is read too, as someone editing the file by hand might write it. Empty pages are dropped,
//! and a note with no text is skipped.

use crate::bookmarks::Place;
use crate::layout::Anchor;
use crate::settings::{self, unquote, without_comment};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub place: Place,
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
        pages: Vec<String>,
    }
    let mut out = Vec::new();
    let mut cur: Option<Partial> = None;
    let mut flush = |cur: &mut Option<Partial>| {
        if let Some(Partial { book: Some(book), topic: Some(topic), paragraph, word, mut pages }) = cur.take() {
            pages.retain(|p| !p.trim().is_empty());
            if !pages.is_empty() {
                out.push(Note { place: Place { book, topic, anchor: Anchor::new(paragraph, word) }, pages });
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
        assert_eq!(
            parse(text),
            [
                note("ATLAS", 1234, 12, 0, &["First line\nSecond line", "A second page"]),
                note("ANTHEM", 3, 0, 0, &["Commas, [brackets], # and \"quotes\" are text"]),
            ]
        );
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

    /// An array left open ends at the next note rather than swallowing it.
    #[test]
    fn an_unfinished_array_ends_at_the_next_note() {
        let text = "[[note]]\nbook = \"A\"\ntopic = 1\npages = [\n\"one\",\n\
                    [[note]]\nbook = \"B\"\ntopic = 2\npages = [\"two\"]\n";
        assert_eq!(parse(text), [note("A", 1, 0, 0, &["one"]), note("B", 2, 0, 0, &["two"])]);
    }
}
