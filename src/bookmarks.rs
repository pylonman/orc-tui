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
use std::ops::Range;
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
    /// One of the numbers isn't a number.
    malformed: bool,
}

impl PlaceFields {
    /// Takes the value `v` (as written, quoted or not) if `key` is one of a place's fields, and
    /// returns whether it was.
    pub fn read(&mut self, key: &str, v: &str) -> bool {
        match key {
            "book" => self.book = Some(unquote(v)),
            "topic" => self.topic = Some(self.number(v)),
            "paragraph" => self.paragraph = self.number(v),
            "word" => self.word = self.number(v),
            _ => return false,
        }
        true
    }

    fn number<T: std::str::FromStr + Default>(&mut self, v: &str) -> T {
        unquote(v).parse().unwrap_or_else(|_| {
            self.malformed = true;
            T::default()
        })
    }

    /// The place, if it has a book and a topic and its numbers are numbers.
    pub fn place(self) -> Option<Place> {
        if self.malformed {
            return None;
        }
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

/// Parses the bookmarks file format. Also returns the lines of each malformed entry: one with no
/// book or topic, a number that isn't one, or anything else that isn't part of a bookmark.
fn parse(text: &str) -> (Vec<Bookmark>, Vec<Range<usize>>) {
    #[derive(Default)]
    struct Partial {
        /// The line it starts on.
        start: usize,
        place: PlaceFields,
        excerpt: String,
        malformed: bool,
    }
    let (mut out, mut malformed) = (Vec::new(), Vec::new());
    let mut flush = |cur: Option<Partial>, end: usize| {
        let Some(e) = cur else { return };
        match e.place.place() {
            Some(place) if !e.malformed => out.push(Bookmark { place, excerpt: e.excerpt }),
            _ => malformed.push(e.start..end),
        }
    };
    let mut cur: Option<Partial> = None;
    for (n, line) in text.lines().map(|l| without_comment(l).trim()).enumerate() {
        if line.is_empty() {
            continue;
        }
        // Any heading starts an entry, so a mistyped one doesn't spoil the entry before it.
        if line.starts_with('[') || cur.is_none() {
            flush(cur.take(), n);
            cur = Some(Partial { start: n, malformed: line != "[[bookmark]]", ..Partial::default() });
            continue;
        }
        let Some(entry) = cur.as_mut() else { continue };
        match line.split_once('=').map(|(k, v)| (k.trim(), v)) {
            Some((k, v)) if entry.place.read(k, v) => {}
            Some(("excerpt", v)) => entry.excerpt = unquote(v),
            _ => entry.malformed = true,
        }
    }
    flush(cur, text.lines().count());
    (out, malformed)
}

/// Turns malformed entries in the bookmarks file into comments (see `settings::set_aside`), before
/// it's loaded, and returns how many there were.
pub fn set_aside_malformed() -> io::Result<usize> {
    settings::set_aside(path(), |text| parse(text).1)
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
    Ok(parse(&settings::load_config(path())?).0)
}

/// The bookmarks in the file, if it has changed since it was last loaded or saved here (see
/// `settings::config_changed`).
pub fn reload() -> io::Result<Option<Vec<Bookmark>>> {
    if !settings::config_changed(path())? {
        return Ok(None);
    }
    set_aside_malformed()?;
    load().map(Some)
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
        assert_eq!(parse(&format(&list)), (list, vec![]));
    }

    #[test]
    fn numbers_are_written_bare_and_read_either_way() {
        let text = format(&[mark("TF", 55, 7, 1, "")]);
        assert!(text.contains("topic = 55\nparagraph = 7\nword = 1\n"), "{text}");
        let quoted = "[[bookmark]]\nbook = \"TF\"\ntopic = \"55\"\nparagraph = \"7\"\nword = \"1\"\nexcerpt = \"\"\n";
        assert_eq!(parse(quoted), parse(&text));
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // One range of lines is meant.
    fn finds_malformed_entries() {
        let text = "[[bookmark]]\nbook = \"ANTHEM\"\n\n[[bookmark]] # TF\nbook = \"TF\"\ntopic = \"55\" # p. 55\nparagraph = \"7\"\n";
        assert_eq!(parse(text), (vec![mark("TF", 55, 7, 0, "")], vec![0..3]));
        let good = "[[bookmark]]\nbook = \"TF\"\ntopic = 5\n";
        for bad in ["topic = 1O", "paragraph = x", "word = -1", "note = \"mine\"", "stray"] {
            let text = format!("{good}{bad}\n{good}");
            assert_eq!(parse(&text), (vec![mark("TF", 5, 0, 0, "")], vec![0..4]), "{bad}");
        }
        // A mistyped heading doesn't spoil the entries around it.
        let text = format!("{good}[[bookmrk]]\ntopic = 6\n{good}");
        assert_eq!(parse(&text), (vec![mark("TF", 5, 0, 0, ""); 2], vec![3..5]));
    }

    /// A malformed entry becomes a comment that later saves keep, and saving works. Taking the
    /// comment marks off, with the mistake fixed, brings it back.
    #[test]
    fn malformed_entries_are_set_aside_and_kept() {
        let file = path().expect("config folder");
        std::fs::create_dir_all(file.parent().expect("config folder")).expect("config folder");
        let read = || std::fs::read_to_string(&file).expect("read");
        let text = "# mine\n[[bookmark]]\nbook = \"A\"\ntopic = 1O\n\n[[bookmark]]\nbook = \"B\"\ntopic = 5\n";
        std::fs::write(&file, text).expect("write");
        assert_eq!(set_aside_malformed().expect("set aside"), 1);
        let aside = "\n# Entries ORC-TUI couldn't read:\n# [[bookmark]]\n# book = \"A\"\n# topic = 1O\n";
        assert_eq!(read(), format!("# mine\n\n[[bookmark]]\nbook = \"B\"\ntopic = 5\n{aside}"));
        assert_eq!(set_aside_malformed().expect("nothing more"), 0);
        let mut list = load().expect("loads");
        assert_eq!(list, [mark("B", 5, 0, 0, "")]);
        list.push(mark("C", 6, 0, 0, ""));
        for _ in 0..2 {
            save(&list).expect("saves");
            assert_eq!(read(), format(&list) + aside);
        }
        // Another one joins it.
        std::fs::write(&file, format!("[[bookmark]]\ntopic = 7\n{aside}")).expect("write");
        assert_eq!(set_aside_malformed().expect("set aside"), 1);
        assert!(read().ends_with(&format!("{aside}#\n# [[bookmark]]\n# topic = 7\n")), "{}", read());
        // Fixed by hand under the heading.
        let fixed = "# Entries ORC-TUI couldn't read:\n[[bookmark]]\nbook = \"A\"\ntopic = 10\n";
        std::fs::write(&file, fixed).expect("write");
        assert_eq!(set_aside_malformed().expect("fixed"), 0);
        let list = load().expect("loads");
        assert_eq!(list, [mark("A", 10, 0, 0, "")]);
        save(&list).expect("saves");
        assert_eq!(read(), format(&list));
    }
}
