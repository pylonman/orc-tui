//! Bookmarks, stored as `bookmarks.toml` next to `settings.toml` in the config folder:
//!
//! ```toml
//! [[bookmark]]
//! book = "ATLASSHRUGGED"
//! topic = 19
//! paragraph = 12
//! word = 34
//! excerpt = "It began with a few lights. As a train of the Taggart line..."
//! ```
//!
//! `paragraph` and `word` locate the first word on screen in the chapter's text (see
//! `layout::Anchor`), so a bookmark lands on the same sentence at any window width and whether
//! page markers are shown or not. The list is kept newest first. Numbers in quotes, as files
//! written by earlier versions have them, are read too.

use crate::layout::Anchor;
use crate::settings::{self, quote, unquote, without_comment};
use std::io;
use std::path::PathBuf;

/// A place in the library: a book, a chapter of it and a word of that chapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The book's group name in the title.
    pub book: String,
    /// The chapter's topic number.
    pub topic: i32,
    pub anchor: Anchor,
}

impl Place {
    /// The place's lines in the bookmarks and notes files.
    pub fn to_toml(&self) -> String {
        format!(
            "book = {}\ntopic = {}\nparagraph = {}\nword = {}\n",
            quote(&self.book),
            self.topic,
            self.anchor.paragraph,
            self.anchor.word
        )
    }
}

/// A place being read from the bookmarks or notes file, a line at a time.
#[derive(Default)]
pub struct PlaceFields {
    book: Option<String>,
    topic: Option<i32>,
    paragraph: usize,
    word: usize,
}

impl PlaceFields {
    /// Takes the value `v` (as written, quoted or not) if `key` is one of a place's fields, and
    /// returns whether it was.
    pub fn read(&mut self, key: &str, v: &str) -> bool {
        match key {
            "book" => self.book = Some(unquote(v)),
            "topic" => self.topic = unquote(v).parse().ok(),
            "paragraph" => self.paragraph = unquote(v).parse().unwrap_or(0),
            "word" => self.word = unquote(v).parse().unwrap_or(0),
            _ => return false,
        }
        true
    }

    /// The place, if it has a book and a topic.
    pub fn place(self) -> Option<Place> {
        Some(Place { book: self.book?, topic: self.topic?, anchor: Anchor::new(self.paragraph, self.word) })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub place: Place,
    /// Start of the bookmarked line, to tell bookmarks apart in the list.
    pub excerpt: String,
}

pub fn path() -> Option<PathBuf> {
    settings::config_file("bookmarks.toml")
}

/// Parses the bookmarks file format; entries missing a book or topic are skipped.
fn parse(text: &str) -> Vec<Bookmark> {
    let mut out = Vec::new();
    let mut cur: Option<(PlaceFields, String)> = None;
    let mut flush = |cur: &mut Option<(PlaceFields, String)>| {
        if let Some((place, excerpt)) = cur.take() {
            out.extend(place.place().map(|place| Bookmark { place, excerpt }));
        }
    };
    for line in text.lines().map(|l| without_comment(l).trim()) {
        if line == "[[bookmark]]" {
            flush(&mut cur);
            cur = Some(Default::default());
            continue;
        }
        let (Some((place, excerpt)), Some((k, v))) = (cur.as_mut(), line.split_once('=')) else { continue };
        let k = k.trim();
        if !place.read(k, v) && k == "excerpt" {
            *excerpt = unquote(v);
        }
    }
    flush(&mut cur);
    out
}

fn format(bookmarks: &[Bookmark]) -> String {
    let mut text = String::from("# orc-tui bookmarks, newest first\n");
    for b in bookmarks {
        text.push_str("\n[[bookmark]]\n");
        text.push_str(&b.place.to_toml());
        text.push_str(&format!("excerpt = {}\n", quote(&b.excerpt)));
    }
    text
}

/// Loads the bookmarks; none if there's no file yet. A file that can't be read is an error, and
/// `save` then leaves it alone.
pub fn load() -> io::Result<Vec<Bookmark>> {
    Ok(parse(&settings::load_config(path())?))
}

pub fn save(bookmarks: &[Bookmark]) -> io::Result<()> {
    settings::save_config(path(), &format(bookmarks))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(book: &str, topic: i32, paragraph: usize, word: usize, excerpt: &str) -> Bookmark {
        Bookmark { place: Place { book: book.into(), topic, anchor: Anchor::new(paragraph, word) }, excerpt: excerpt.into() }
    }

    #[test]
    fn round_trip() {
        let list = vec![
            mark("ATLASSHRUGGED", 19, 12, 34, "It began with a \"few\" lights."),
            mark("ANTHEM", 3, 0, 0, ""),
            mark("TF", 55, 7, 1, "line one\nexcerpt = \"not a field\""),
        ];
        assert_eq!(parse(&format(&list)), list);
    }

    #[test]
    fn numbers_are_written_bare_and_read_either_way() {
        let text = format(&[mark("TF", 55, 7, 1, "")]);
        assert!(text.contains("topic = 55\nparagraph = 7\nword = 1\n"), "{text}");
        let quoted = "[[bookmark]]\nbook = \"TF\"\ntopic = \"55\"\nparagraph = \"7\"\nword = \"1\"\nexcerpt = \"\"\n";
        assert_eq!(parse(quoted), parse(&text));
    }

    #[test]
    fn skips_incomplete_entries() {
        let text = "[[bookmark]]\nbook = \"ANTHEM\"\n\n[[bookmark]] # TF\nbook = \"TF\"\ntopic = \"55\" # p. 55\nparagraph = \"7\"\n";
        assert_eq!(parse(text), [mark("TF", 55, 7, 0, "")]);
    }
}
