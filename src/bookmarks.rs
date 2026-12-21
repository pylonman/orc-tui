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
use crate::settings::{self, quote, unquote, without_comment, Problem};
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
    /// returns whether it was. A number that can't be read is a problem on line `line`.
    pub fn read(&mut self, key: &str, v: &str, line: usize, problem: &mut Problem) -> bool {
        fn number<T: std::str::FromStr>(key: &str, v: &str, line: usize, problem: &mut Problem) -> Option<T> {
            let n = unquote(v).parse().ok();
            if n.is_none() {
                problem.add(line, &format!("{key} isn't a number"));
            }
            n
        }
        match key {
            "book" => self.book = Some(unquote(v)),
            "topic" => self.topic = number(key, v, line, problem),
            "paragraph" => self.paragraph = number(key, v, line, problem).unwrap_or(0),
            "word" => self.word = number(key, v, line, problem).unwrap_or(0),
            _ => return false,
        }
        true
    }

    /// The place, if it has a book and a topic; without them, a problem with the entry that starts
    /// on line `line`.
    pub fn place(self, line: usize, problem: &mut Problem) -> Option<Place> {
        let (Some(book), Some(topic)) = (self.book, self.topic) else {
            problem.add(line, "no book or topic");
            return None;
        };
        Some(Place { book, topic, anchor: Anchor::new(self.paragraph, self.word) })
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

/// Parses the bookmarks file format. Entries missing a book or topic are skipped, and the first
/// thing that isn't understood is returned too, as saving would lose it.
fn parse(text: &str) -> (Vec<Bookmark>, Problem) {
    /// A bookmark being read, and the line it starts on.
    struct Partial {
        line: usize,
        place: PlaceFields,
        excerpt: String,
    }
    let (mut out, mut problem) = (Vec::new(), Problem::default());
    let mut flush = |cur: Option<Partial>, problem: &mut Problem| {
        let Some(Partial { line, place, excerpt }) = cur else { return };
        out.extend(place.place(line, problem).map(|place| Bookmark { place, excerpt }));
    };
    let mut cur: Option<Partial> = None;
    for (n, line) in (1..).zip(text.lines().map(|l| without_comment(l).trim())) {
        if line.is_empty() {
            continue;
        }
        if line == "[[bookmark]]" {
            flush(cur.take(), &mut problem);
            cur = Some(Partial { line: n, place: PlaceFields::default(), excerpt: String::new() });
            continue;
        }
        let (Some(entry), Some((k, v))) = (cur.as_mut(), line.split_once('=')) else {
            problem.add(n, "not part of a bookmark");
            continue;
        };
        match k.trim() {
            k if entry.place.read(k, v, n, &mut problem) => {}
            "excerpt" => entry.excerpt = unquote(v),
            k => problem.add(n, &format!("unknown name {k}")),
        }
    }
    flush(cur, &mut problem);
    (out, problem)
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
/// `save` then leaves it alone, as it does one with something in it that isn't understood, whose
/// other bookmarks are loaded.
pub fn load() -> io::Result<Vec<Bookmark>> {
    let (bookmarks, problem) = parse(&settings::load_config(path())?);
    problem.protect(path());
    Ok(bookmarks)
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
        assert_eq!(parse(&format(&list)), (list, Problem::default()));
    }

    #[test]
    fn numbers_are_written_bare_and_read_either_way() {
        let text = format(&[mark("TF", 55, 7, 1, "")]);
        assert!(text.contains("topic = 55\nparagraph = 7\nword = 1\n"), "{text}");
        let quoted = "[[bookmark]]\nbook = \"TF\"\ntopic = \"55\"\nparagraph = \"7\"\nword = \"1\"\nexcerpt = \"\"\n";
        assert_eq!(parse(quoted), parse(&text));
    }

    #[test]
    fn incomplete_entries_are_skipped_and_reported() {
        let text = "[[bookmark]]\nbook = \"ANTHEM\"\n\n[[bookmark]] # TF\nbook = \"TF\"\ntopic = \"55\" # p. 55\nparagraph = \"7\"\n";
        let (list, problem) = parse(text);
        assert_eq!(list, [mark("TF", 55, 7, 0, "")]);
        assert_eq!(problem, reported(1, "no book or topic"));
    }

    fn reported(line: usize, what: &str) -> Problem {
        let mut p = Problem::default();
        p.add(line, what);
        p
    }

    /// Whatever saving would lose or change is reported, with its line.
    #[test]
    fn what_isnt_understood_is_reported() {
        let entry = "[[bookmark]]\nbook = \"TF\"\ntopic = 5\n";
        for (text, line, what) in [
            ("[[bookmark]]\nbook = \"TF\"\ntopic = 1O\n".to_string(), 3, "topic isn't a number"),
            (format!("{entry}paragraph = x\n"), 4, "paragraph isn't a number"),
            (format!("{entry}word = -1\n"), 4, "word isn't a number"),
            (format!("{entry}note = \"mine\"\n"), 4, "unknown name note"),
            (format!("{entry}\n[[bookmrk]]\ntopic = 6\n"), 5, "not part of a bookmark"),
            (format!("book = \"TF\"\n{entry}"), 1, "not part of a bookmark"),
        ] {
            assert_eq!(parse(&text).1, reported(line, what), "{text}");
        }
    }

    /// A file with a mistake in it still gives its other bookmarks, but isn't written over.
    #[test]
    fn a_file_with_a_mistake_isnt_replaced() {
        let file = path().expect("config folder");
        std::fs::create_dir_all(file.parent().expect("config folder")).expect("config folder");
        let text = "[[bookmark]]\nbook = \"TF\"\ntopic = 1O\n\n[[bookmark]]\nbook = \"TF\"\ntopic = 5\n";
        std::fs::write(&file, text).expect("write");
        assert_eq!(load().expect("loads"), [mark("TF", 5, 0, 0, "")]);
        assert_eq!(settings::unreadable(), [("bookmarks.toml".to_string(), "line 3: topic isn't a number".to_string())]);
        save(&[]).expect_err("not replaced");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), text);
    }
}
