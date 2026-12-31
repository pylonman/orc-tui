//! Finding text in chapters. Each paragraph is searched as its words joined by single spaces,
//! with page markers left out, so a phrase interrupted by a marker (`unfair <vi> to`) or a line
//! break still matches. Words are split with `layout::is_word_break`, as layout splits them, so a
//! match's position (paragraph, word, character) lines up with the words on screen.

use crate::layout::{is_word_break, page_marker_ranges, Anchor};
use crate::orc::{Chapter, Error, Title};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub match_case: bool,
    pub whole_word: bool,
}

/// A character in a chapter's text: a word, and a character of it counted with page markers
/// removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CharPos {
    pub anchor: Anchor,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub struct Hit {
    /// The book's group name in the title.
    pub book: Arc<str>,
    pub topic: i32,
    /// First and last characters of the match.
    pub start: CharPos,
    pub last: CharPos,
    /// The match with some text either side, and the match's character range within it.
    pub snippet: String,
    pub snippet_match: (usize, usize),
}

/// Searches keep at most this many matches.
pub const MAX_HITS: usize = 2000;
/// One more match than is kept is collected, to tell "exactly MAX_HITS" from "more".
const COLLECT: usize = MAX_HITS + 1;

/// A paragraph as searched: its words (page markers removed) joined by single spaces, as matched
/// (`hay`, case-folded unless matching case) and as written (`chars`), with the (word, character)
/// each character came from (`pos`). `fill_hay` builds only `hay`; `fill_positions` builds the
/// rest, only for the few paragraphs that match. Each thread reuses one for every paragraph, so
/// searching doesn't allocate per paragraph or per word, except for paragraphs with matches.
#[derive(Default)]
struct Searchable {
    chars: Vec<char>,
    pos: Vec<(usize, usize)>,
    hay: Vec<char>,
    /// The word being read.
    word: Vec<char>,
}

impl Searchable {
    /// Builds `hay`, reading the text's UTF-8 directly (ASCII needs no decoding).
    fn fill_hay(&mut self, text: &str, match_case: bool) {
        self.hay.clear();
        let (mut in_word, mut has_lt, mut added_space, mut word_start) = (false, false, false, 0);
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            let ch = if b < 0x80 {
                i += 1;
                let c = char::from(b);
                if is_word_break(c) {
                    if in_word {
                        if has_lt {
                            self.strip_page_markers(word_start, added_space);
                        }
                        in_word = false;
                        has_lt = false;
                    }
                    continue;
                }
                if match_case {
                    c
                } else {
                    c.to_ascii_lowercase()
                }
            } else {
                let c = text[i..].chars().next().unwrap_or('\u{FFFD}');
                i += c.len_utf8();
                if c == '\u{A0}' {
                    ' '
                } else {
                    fold(c, match_case)
                }
            };
            if !in_word {
                added_space = !self.hay.is_empty();
                if added_space {
                    self.hay.push(' ');
                }
                word_start = self.hay.len();
                in_word = true;
            }
            has_lt |= ch == '<';
            self.hay.push(ch);
        }
        if in_word && has_lt {
            self.strip_page_markers(word_start, added_space);
        }
    }

    /// Strips page markers from the word at `hay[word_start..]`; if nothing remains, also drops
    /// the space added before it (`added_space`). `hay` is already case-folded, whereas
    /// `add_word` strips before folding: the same, as long as no character folds to an ASCII
    /// letter or digit, and Windows-1252 has none that do (`fill_positions` checks in debug builds).
    fn strip_page_markers(&mut self, word_start: usize, added_space: bool) {
        let markers = page_marker_ranges(&self.hay[word_start..]);
        if markers.is_empty() {
            return;
        }
        let mut write = word_start;
        for i in 0..self.hay.len() - word_start {
            if markers.iter().any(|&(a, b)| (a..b).contains(&i)) {
                continue;
            }
            self.hay[write] = self.hay[word_start + i];
            write += 1;
        }
        if write == word_start && added_space {
            write -= 1;
        }
        self.hay.truncate(write);
    }

    /// Builds `chars` and `pos`, after `fill_hay`.
    fn fill_positions(&mut self, text: &str) {
        self.chars.clear();
        self.pos.clear();
        self.word.clear();
        // Split into words the way layout does. A non-breaking space is part of its word.
        let mut wi = 0;
        for ch in text.chars() {
            match ch {
                c if is_word_break(c) => {
                    if !self.word.is_empty() {
                        self.add_word(wi);
                        wi += 1;
                    }
                }
                '\u{A0}' => self.word.push(' '),
                c => self.word.push(c),
            }
        }
        if !self.word.is_empty() {
            self.add_word(wi);
        }
        debug_assert_eq!(self.hay.len(), self.chars.len(), "hay and chars line up");
    }

    /// Appends word number `wi`, read into `self.word`, without its page markers; a page marker
    /// on its own adds nothing. Empties `self.word`.
    fn add_word(&mut self, wi: usize) {
        let markers = page_marker_ranges(&self.word);
        let mut off = 0;
        for (i, &c) in self.word.iter().enumerate() {
            if markers.iter().any(|&(a, b)| (a..b).contains(&i)) {
                continue;
            }
            if off == 0 {
                if let Some(&(prev_word, prev_off)) = self.pos.last() {
                    self.chars.push(' ');
                    self.pos.push((prev_word, prev_off + 1));
                }
            }
            self.chars.push(c);
            self.pos.push((wi, off));
            off += 1;
        }
        self.word.clear();
    }
}

fn fold(c: char, match_case: bool) -> char {
    if match_case {
        c
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The query as matched: words separated by single spaces, case-folded unless matching case.
fn needle(query: &str, opts: Options) -> Vec<char> {
    query.split_whitespace().collect::<Vec<_>>().join(" ").chars().map(|c| fold(c, opts.match_case)).collect()
}

/// Start indexes of non-overlapping matches of `needle` in `hay`.
fn find_all(hay: &[char], needle: &[char], whole_word: bool) -> Vec<usize> {
    let mut out = Vec::new();
    if needle.is_empty() || needle.len() > hay.len() {
        return out;
    }
    let last_start = hay.len() - needle.len();
    let mut i = 0;
    while i <= last_start {
        // Skip to the next place the first character matches.
        match hay[i..=last_start].iter().position(|&c| c == needle[0]) {
            Some(p) => i += p,
            None => break,
        }
        let end = i + needle.len();
        let bounded = || {
            !whole_word
                || ((i == 0 || !is_word_char(hay[i - 1]) || !is_word_char(needle[0]))
                    && (end == hay.len() || !is_word_char(hay[end]) || !is_word_char(needle[needle.len() - 1])))
        };
        if hay[i..end] == *needle && bounded() {
            out.push(i);
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

/// The match at chars[start..end] with up to ~40 characters before and ~80 after, cut at spaces.
fn snippet(chars: &[char], start: usize, end: usize) -> (String, (usize, usize)) {
    let mut from = start.saturating_sub(40);
    if from > 0 {
        from = chars[from..start].iter().position(|&c| c == ' ').map_or(from, |p| from + p + 1);
    }
    let mut to = (end + 80).min(chars.len());
    if to < chars.len() {
        to = chars[end..to].iter().rposition(|&c| c == ' ').map_or(to, |p| end + p);
    }
    let lead = if from > 0 { "…" } else { "" };
    let tail = if to < chars.len() { "…" } else { "" };
    let shown = &chars[from..to];
    // The size it needs, so that it's allocated once: a common word has thousands of matches.
    let mut text = String::with_capacity(lead.len() + shown.iter().map(|c| c.len_utf8()).sum::<usize>() + tail.len());
    text.push_str(lead);
    text.extend(shown);
    text.push_str(tail);
    let offset = lead.chars().count() + (start - from);
    (text, (offset, offset + (end - start)))
}

/// Where in the needle two neighbouring ASCII letters or digits are, or None if it has none. Of several,
/// the pair with the least common letters: the fewer paragraphs have it, the fewer need a closer look.
fn rarest_pair(needle: &[char]) -> Option<usize> {
    const COMMON_FIRST: &str = "etaoinshrdlucmfwypvbgk";
    let rarity = |c: char| COMMON_FIRST.find(c.to_ascii_lowercase()).unwrap_or(COMMON_FIRST.len());
    let pairs = needle.windows(2).enumerate().filter(|(_, w)| w.iter().all(char::is_ascii_alphanumeric));
    pairs.max_by_key(|(_, w)| rarity(w[0]) + rarity(w[1])).map(|(i, _)| i)
}

/// Whether a paragraph could have a match for `needle`, going by its bytes: most can't, and needn't be
/// searched. `pair` is the needle's `rarest_pair`, and wherever the text has it, the rest of the needle is
/// compared from there, both ways. It ignores case even when matching case, which only means searching a
/// few more. No other character can stand for one of the pair: none in Windows-1252 folds to an ASCII
/// letter or digit.
fn may_match(text: &str, needle: &[char], pair: Option<usize>) -> bool {
    let Some(pair) = pair else { return true };
    let text = text.as_bytes();
    let (before, after) = (&needle[..pair], &needle[pair + 1..]);
    let [a, b] = [needle[pair], needle[pair + 1]].map(|c| c.to_ascii_lowercase() as u8);
    // Whether the pair could start with these two: it has both, or a page marker may be between them.
    // `| 0x20` makes ASCII letters lower case and leaves digits as they are.
    let pair_at = |x: u8, y: u8| (x | 0x20 == a) & ((y | 0x20 == b) | (y == b'<'));
    let needle_at =
        |i: usize| may_start_with(text[i + 1..].iter(), after.iter()) && may_start_with(text[..i].iter().rev(), before.iter().rev());
    let mut at = 0;
    // 32 places at a time without stopping, which the compiler turns into a few SIMD instructions.
    while let Some(chunk) = text[at..].first_chunk::<33>() {
        if (0..32).fold(false, |any, i| any | pair_at(chunk[i], chunk[i + 1]))
            && (0..32).any(|i| pair_at(chunk[i], chunk[i + 1]) && needle_at(at + i))
        {
            return true;
        }
        at += 32;
    }
    text[at..].windows(2).enumerate().any(|(i, w)| pair_at(w[0], w[1]) && needle_at(at + i))
}

/// Whether what's searched of `text` could start with `needle`. Any run of spaces, tabs and line breaks is
/// one space there. At a page marker, which isn't searched, or a character that isn't ASCII, it can't tell,
/// and says yes. Both reversed, it looks at the end of `text` instead.
fn may_start_with<'a>(text: impl Iterator<Item = &'a u8>, needle: impl Iterator<Item = &'a char>) -> bool {
    let mut text = text.map(|&b| char::from(b)).peekable();
    for n in needle {
        match text.next() {
            None => return false,
            Some(c) if !c.is_ascii() || c == '<' || c == '>' => return true,
            Some(c) if *n == ' ' && is_word_break(c) => while text.next_if(|&c| is_word_break(c)).is_some() {},
            Some(c) if c.eq_ignore_ascii_case(n) => {}
            Some(_) => return false,
        }
    }
    true
}

/// The first COLLECT matches in a chapter.
fn search_chapter(s: &mut Searchable, chapter: &Chapter, book: &str, topic: i32, needle: &[char], opts: Options) -> Vec<Hit> {
    let mut hits = Vec::new();
    let book: Arc<str> = book.into();
    let pair = rarest_pair(needle);
    for (pi, para) in chapter.paragraphs.iter().enumerate() {
        let text = chapter.paragraph_text(para);
        if !may_match(text, needle, pair) {
            continue;
        }
        s.fill_hay(text, opts.match_case);
        let found = find_all(&s.hay, needle, opts.whole_word);
        if found.is_empty() {
            continue;
        }
        s.fill_positions(text);
        for start in found {
            if hits.len() >= COLLECT {
                return hits;
            }
            let last = start + needle.len() - 1;
            let at = |i: usize| CharPos { anchor: Anchor::new(pi, s.pos[i].0), offset: s.pos[i].1 };
            let (snippet, snippet_match) = snippet(&s.chars, start, last + 1);
            hits.push(Hit { book: Arc::clone(&book), topic, start: at(start), last: at(last), snippet, snippet_match });
        }
    }
    hits
}

/// Searches use at most this many threads. With more, the time saved is too small to notice, and a busy
/// machine keeps more of its cores for other programs.
const MAX_THREADS: usize = 4;

/// Searches the given chapters, keeping their order. Chapters are decoded and searched on up to
/// MAX_THREADS cores, so a whole-library search stays quick. Returns the matches and whether there
/// were more than MAX_HITS (only the first MAX_HITS are returned). Fails, at the first chapter that
/// can't be read, only in reduced memory mode (see `Title::text`).
pub fn search(title: &Title, targets: &[(String, i32)], query: &str, opts: Options) -> Result<(Vec<Hit>, bool), Error> {
    let needle = needle(query, opts);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(MAX_THREADS);
    let failed = Mutex::new(None);
    let hits = in_order(targets.len(), threads, |i, (chapter, searchable): &mut (Chapter, Searchable)| {
        let (book, topic) = &targets[i];
        match title.text_into(*topic, chapter) {
            Ok(()) => Some(search_chapter(searchable, chapter, book, *topic, &needle, opts)),
            Err(e) => {
                failed.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(e);
                None
            }
        }
    });
    match failed.into_inner().unwrap_or_else(PoisonError::into_inner) {
        Some(e) => Err(e),
        None => Ok(cap(hits)),
    }
}

/// Runs `search_one` on items 0..count across `threads` threads and returns the matches in item
/// order. Threads take the next item as they finish one, so a run of long chapters doesn't hold
/// up a single thread while the others sit idle. Items are handed out in order, so the ones taken
/// are always a prefix; once that prefix has COLLECT matches, no later item can be among the
/// first MAX_HITS, and no more are started. Each thread has buffers of its own, which it passes to
/// `search_one` each time. `search_one` returns None to stop every thread, such as when a chapter
/// can't be read: no more items are started.
fn in_order<B: Default>(count: usize, threads: usize, search_one: impl Fn(usize, &mut B) -> Option<Vec<Hit>> + Sync) -> Vec<Hit> {
    let next = AtomicUsize::new(0);
    let found = AtomicUsize::new(0);
    let worker = || {
        let mut done = Vec::new();
        let mut buffers = B::default();
        while found.load(Relaxed) < COLLECT {
            let i = next.fetch_add(1, Relaxed);
            if i >= count {
                break;
            }
            let Some(hits) = search_one(i, &mut buffers) else {
                // The other threads check this before starting their next item.
                found.store(COLLECT, Relaxed);
                break;
            };
            found.fetch_add(hits.len(), Relaxed);
            done.push((i, hits));
        }
        done
    };
    let mut done: Vec<(usize, Vec<Hit>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads.clamp(1, count.max(1))).map(|_| scope.spawn(worker)).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    done.sort_unstable_by_key(|&(i, _)| i);
    done.into_iter().flat_map(|(_, hits)| hits).collect()
}

/// Keeps the first MAX_HITS matches; true if any were dropped.
fn cap(mut hits: Vec<Hit>) -> (Vec<Hit>, bool) {
    let truncated = hits.len() > MAX_HITS;
    hits.truncate(MAX_HITS);
    (hits, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orc::Paragraph;

    fn chapter(paragraphs: &[&str]) -> Chapter {
        let mut chapter = Chapter::default();
        for text in paragraphs {
            chapter.add(Paragraph::default(), &[(text, None)]);
        }
        chapter
    }

    fn pos(paragraph: usize, word: usize, offset: usize) -> CharPos {
        CharPos { anchor: Anchor::new(paragraph, word), offset }
    }

    fn find(text: &str, query: &str, opts: Options) -> Vec<Hit> {
        search_chapter(&mut Searchable::default(), &chapter(&[text]), "B", 1, &needle(query, opts), opts)
    }

    #[test]
    fn positions_are_words_and_characters() {
        let hits = find("I was unfair <vi>  to the ideals", "unfair to", Options::default());
        assert_eq!(hits.len(), 1, "matches across the page marker");
        // Words: I(0) was(1) unfair(2) <vi>(3) to(4): the marker's word index is still counted.
        assert_eq!((hits[0].start, hits[0].last), (pos(0, 2, 0), pos(0, 4, 1)));
        let hits = find("<nonfict_99>Americans are", "americans", Options::default());
        assert_eq!(hits[0].start, pos(0, 0, 0), "offsets skip a glued marker");
    }

    #[test]
    fn options() {
        let text = "Free men. Freedom is freely given; free!";
        assert_eq!(find(text, "free", Options::default()).len(), 4);
        assert_eq!(find(text, "free", Options { match_case: true, whole_word: false }).len(), 2);
        assert_eq!(find(text, "free", Options { match_case: false, whole_word: true }).len(), 2);
        assert_eq!(find(text, "Free", Options { match_case: true, whole_word: true }).len(), 1);
        assert_eq!(find("a   lot  of", "lot of", Options::default()).len(), 1, "spacing is normalised");
    }

    #[test]
    fn more_only_when_matches_were_dropped() {
        let count = |n: usize| {
            let (hits, truncated) = cap(find(&"a ".repeat(n), "a", Options::default()));
            (hits.len(), truncated)
        };
        assert_eq!(count(MAX_HITS - 1), (MAX_HITS - 1, false));
        assert_eq!(count(MAX_HITS), (MAX_HITS, false), "exactly the limit isn't \"2000+\"");
        assert_eq!(count(MAX_HITS + 1), (MAX_HITS, true));
        assert_eq!(count(MAX_HITS + 50), (MAX_HITS, true));
    }

    #[test]
    fn each_paragraph_starts_afresh() {
        // The buffers are reused between paragraphs; nothing may carry over into a shorter one.
        let text = chapter(&["alpha beta gamma delta", "beta", "<vi> beta"]);
        let opts = Options::default();
        let hits = search_chapter(&mut Searchable::default(), &text, "B", 1, &needle("beta", opts), opts);
        let found: Vec<_> = hits.iter().map(|h| (h.start, h.last, h.snippet.as_str())).collect();
        assert_eq!(
            found,
            [
                (pos(0, 1, 0), pos(0, 1, 3), "alpha beta gamma delta"),
                (pos(1, 0, 0), pos(1, 0, 3), "beta"),
                (pos(2, 1, 0), pos(2, 1, 3), "beta")
            ]
        );
    }

    /// A snippet is cut at spaces, with "…" at an end that's cut, and says where the match is in it.
    #[test]
    fn snippets_show_the_text_around_a_match() {
        let text = format!("{}one café\u{A0}bar two{}", "before ".repeat(20), " after".repeat(30));
        let hits = find(&text, "café bar", Options::default());
        let Hit { snippet, snippet_match: (from, to), .. } = &hits[0];
        assert_eq!(*snippet, format!("…{}one café bar two{}…", "before ".repeat(5), " after".repeat(12)));
        assert_eq!(snippet.chars().skip(*from).take(to - from).collect::<String>(), "café bar");
        // Nothing is cut from a short paragraph.
        assert_eq!(find("one café", "CAFÉ", Options::default())[0].snippet, "one café");
    }

    /// Searching a book on the CD finds matches in reading order, and says when there are too many.
    #[test]
    #[ignore]
    fn a_book_on_the_cd_is_searched() {
        let (_, title) = crate::orc::test_data();
        let book = title.group("ATLASSHRUGGED").expect("Atlas Shrugged");
        let targets: Vec<(String, i32)> = (book.first..=book.last).map(|t| (book.name.clone(), t)).collect();
        let (hits, more) = search(&title, &targets, "who is john galt", Options::default()).expect("search");
        assert!(hits.len() > 10 && !more, "{}", hits.len());
        assert!(hits.iter().all(|h| h.snippet.to_lowercase().contains("who is john galt")));
        assert!(hits.is_sorted_by_key(|h| (h.topic, h.start.anchor)));
        let (hits, more) = search(&title, &targets, "the", Options::default()).expect("search");
        assert_eq!((hits.len(), more), (MAX_HITS, true));
    }

    /// `may_match` must never pass over a paragraph that has a match, whatever is around or inside it.
    #[test]
    fn no_match_is_passed_over() {
        const TEXT: [&str; 20] =
            ["a", "b", "B", "ab", "Ba", "9", "x", "q", "é", "É", "“", "-", " ", "  ", "\n", "\t", "\u{A0}", "<vi>", "<", "<>"];
        const QUERY: [&str; 8] = ["a", "b", "A", "9", "é", "-", " ", "x"];
        let mut state = 0x2026_1224_u64;
        let mut below = |n: usize| {
            state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(0x1405_7B7E_F767_814F);
            (state >> 33) as usize % n
        };
        let mut s = Searchable::default();
        let (mut matched, mut passed_over) = (0, 0);
        for round in 0..100_000 {
            // Some texts fit in one step of the look, some take several.
            let text: String = (0..below([6, 60][round % 2])).map(|_| TEXT[below(TEXT.len())]).collect();
            let query: String = (0..1 + below(4)).map(|_| QUERY[below(QUERY.len())]).collect();
            let opts = Options { match_case: below(2) == 0, whole_word: false };
            let needle = needle(&query, opts);
            s.fill_hay(&text, opts.match_case);
            let found = !find_all(&s.hay, &needle, false).is_empty();
            let looked = may_match(&text, &needle, rarest_pair(&needle));
            assert!(looked || !found, "{query:?} is in {text:?}");
            matched += usize::from(found);
            passed_over += usize::from(!looked);
            // A piece of what's searched is always there to find.
            let hay = &s.hay;
            if !hay.is_empty() {
                let from = below(hay.len());
                let piece = &hay[from..(from + 2 + below(12)).min(hay.len())];
                assert!(may_match(&text, piece, rarest_pair(piece)), "{piece:?} is in {text:?}");
            }
        }
        assert!(matched > 10_000 && passed_over > 10_000, "{matched} matched, {passed_over} passed over");
    }

    /// The look goes 32 characters at a time: a match is seen wherever it falls against that.
    #[test]
    fn a_match_is_seen_at_every_position() {
        for len in 0..100 {
            for at in 0..=len {
                let text = format!("{}Ga{}", "x".repeat(at), "x".repeat(len - at));
                assert!(may_match(&text, &['g', 'a'], Some(0)), "{at} of {len}");
            }
            assert!(!may_match(&"x".repeat(len), &['g', 'a'], Some(0)));
        }
    }

    /// The rest of the query is compared too, both ways from the pair, or the paragraph is searched if a page
    /// marker or a character that isn't ASCII is in the way.
    #[test]
    fn the_whole_query_is_looked_for() {
        let looked = |text: &str| {
            let needle = needle("John Galt is", Options::default());
            may_match(text, &needle, rarest_pair(&needle))
        };
        for text in
            ["who JOHN \n Galt\tis?", "John <vi> Galt is", "John G<vi>alt is", "Jo<vi>hn Galt is", "John\u{A0}Galt is", "Joh\u{E9} Galt is"]
        {
            assert!(looked(text), "{text}");
        }
        for text in ["Galt", "John Galt", "Galt is", "Joan Galt is", "John Galt as", "John Galtis", "<vi> John and Galt is", "JohnGalt is"]
        {
            assert!(!looked(text), "{text}");
        }
    }

    /// Matches with something in the way of the pair looked for, or of the rest of the query.
    #[test]
    fn matches_are_found_past_what_interrupts_them() {
        for (text, query) in [
            ("individual rig<p1>hts", "individual rights"),
            ("a thought, a though individual rights", "individual rights"),
            ("ab <1> <2> cd", "ab cd"),
            ("ab<vi>\u{A0}cd", "ab cd"),
            ("Foo_Bar", "Foo_Bar"),
            ("x[ab]y", "[ab]"),
            ("me@ab", "e@ab"),
        ] {
            for match_case in [false, true] {
                assert_eq!(find(text, query, Options { match_case, whole_word: false }).len(), 1, "{query} in {text}");
            }
        }
    }

    /// The pair `may_match` looks for is ASCII, so no other character may match an ASCII letter. Only two
    /// in all of Unicode do, and Windows-1252, the encoding of the CD's text, has neither.
    #[test]
    fn only_ascii_matches_ascii() {
        let others: Vec<char> = ('\u{80}'..=char::MAX).filter(|&c| fold(c, false).is_ascii()).collect();
        assert_eq!(others, ['İ', '\u{212A}'], "a dotted capital I and the kelvin sign");
    }

    #[test]
    fn the_least_common_pair_is_looked_for() {
        let pair = |query: &str| {
            let needle = needle(query, Options::default());
            rarest_pair(&needle).map(|i| [needle[i], needle[i + 1]])
        };
        assert_eq!(pair("Galt"), Some(['g', 'a']));
        assert_eq!(pair("the Xerxes"), Some(['r', 'x']));
        assert_eq!(pair("1957"), Some(['5', '7']));
        // None: single letters, and letters with something else between them.
        assert_eq!([pair("a"), pair("I é a"), pair("é—x"), pair("")], [None; 4]);
    }

    #[test]
    fn threads_keep_order_and_the_cut_off() {
        let hit = |item: usize, k: usize| Hit {
            book: "".into(),
            topic: item as i32,
            start: pos(k, 0, 0),
            last: pos(k, 0, 0),
            snippet: String::new(),
            snippet_match: (0, 0),
        };
        let key = |hits: &[Hit]| hits.iter().map(|h| (h.topic, h.start.anchor.paragraph)).collect::<Vec<_>>();
        // (items, matches in item i): few matches, exactly MAX_HITS, and far more than MAX_HITS.
        for (case, count) in [40, 40, 50].into_iter().enumerate() {
            let matches = |i: usize| [i % 3, MAX_HITS / 40, 100 + i % 7][case];
            let one = |i: usize| (0..matches(i)).map(|k| hit(i, k)).collect::<Vec<_>>();
            let (expected, expected_more) = cap((0..count).flat_map(one).collect());
            for threads in [1, 3, 8] {
                let started = AtomicUsize::new(0);
                let (hits, more) = cap(in_order(count, threads, |i, (): &mut ()| {
                    started.fetch_add(1, Relaxed);
                    // Finish out of order.
                    std::thread::sleep(std::time::Duration::from_micros(((i * 37) % 11) as u64 * 100));
                    Some(one(i))
                }));
                assert_eq!(key(&hits), key(&expected), "{threads} threads");
                assert_eq!(more, expected_more);
                if expected_more {
                    assert!(started.load(Relaxed) < count, "stops once enough matches are found");
                }
            }
        }
    }

    #[test]
    fn a_failed_item_stops_every_thread() {
        for threads in [1, 3, 8] {
            let started = AtomicUsize::new(0);
            in_order(1000, threads, |i, (): &mut ()| {
                started.fetch_add(1, Relaxed);
                std::thread::sleep(std::time::Duration::from_micros(200));
                (i != 5).then(Vec::new)
            });
            // One thread stops at the failure. With more, each may start another item or two before
            // it sees it, or a few more if a busy machine holds up the failing thread before it
            // records it, so the bound is loose.
            let started = started.load(Relaxed);
            if threads == 1 {
                assert_eq!(started, 6);
            } else {
                assert!(started < 500, "{threads} threads started {started} of 1000 items");
            }
        }
    }

    #[test]
    fn snippets_mark_the_match() {
        let hits = find("one two three four five", "three", Options::default());
        let h = &hits[0];
        let marked: String = h.snippet.chars().skip(h.snippet_match.0).take(h.snippet_match.1 - h.snippet_match.0).collect();
        assert_eq!(marked, "three");
    }
}
