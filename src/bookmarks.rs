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
use std::fs;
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

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub place: Place,
    /// Start of the bookmarked line, to tell bookmarks apart in the list.
    pub excerpt: String,
}

pub fn path() -> Option<PathBuf> {
    Some(settings::config_dir()?.join("bookmarks.toml"))
}

/// Parses the bookmarks file format; entries missing a book or topic are skipped.
fn parse(text: &str) -> Vec<Bookmark> {
    #[derive(Default)]
    struct Partial {
        book: Option<String>,
        topic: Option<i32>,
        paragraph: usize,
        word: usize,
        excerpt: String,
    }
    let mut out = Vec::new();
    let mut cur: Option<Partial> = None;
    let mut flush = |cur: &mut Option<Partial>| {
        if let Some(Partial { book: Some(book), topic: Some(topic), paragraph, word, excerpt }) = cur.take() {
            out.push(Bookmark { place: Place { book, topic, anchor: Anchor::new(paragraph, word) }, excerpt });
        }
    };
    for line in text.lines().map(|l| without_comment(l).trim()) {
        if line == "[[bookmark]]" {
            flush(&mut cur);
            cur = Some(Partial::default());
            continue;
        }
        let (Some(entry), Some((k, v))) = (cur.as_mut(), line.split_once('=')) else { continue };
        let v = unquote(v);
        match k.trim() {
            "book" => entry.book = Some(v),
            "topic" => entry.topic = v.parse().ok(),
            "paragraph" => entry.paragraph = v.parse().unwrap_or(0),
            "word" => entry.word = v.parse().unwrap_or(0),
            "excerpt" => entry.excerpt = v,
            _ => {}
        }
    }
    flush(&mut cur);
    out
}

fn format(bookmarks: &[Bookmark]) -> String {
    let mut text = String::from("# orc-tui bookmarks, newest first\n");
    for b in bookmarks {
        text.push_str(&format!(
            "\n[[bookmark]]\nbook = {}\ntopic = {}\nparagraph = {}\nword = {}\nexcerpt = {}\n",
            quote(&b.place.book),
            b.place.topic,
            b.place.anchor.paragraph,
            b.place.anchor.word,
            quote(&b.excerpt)
        ));
    }
    text
}

/// Loads the bookmarks; a missing or unreadable file gives an empty list.
pub fn load() -> Vec<Bookmark> {
    path().and_then(|p| fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default()
}

pub fn save(bookmarks: &[Bookmark]) -> io::Result<()> {
    let path = path().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no config folder found"))?;
    settings::write_atomic(&path, &format(bookmarks))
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
