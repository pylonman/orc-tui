//! Word-wraps decoded paragraphs into styled lines for a fixed-width display.

use crate::orc::{Align, Chapter, Paragraph, Span, Title, SPACE};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum RunColor {
    #[default]
    Default,
    Red,
    Blue,
}

/// How text looks.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct RunStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Inside a link: its target (see `Title::link_target`).
    pub link: Option<u32>,
    /// Printed-edition page reference such as `<an_12>`.
    pub page_marker: bool,
    pub color: RunColor,
}

/// Text in one style: part of a word, or of a line.
#[derive(Clone, Copy)]
struct Run {
    /// Where it is in the chapter's text.
    start: u32,
    end: u32,
    style: RunStyle,
}

impl Run {
    fn text<'a>(&self, chapter: &'a Chapter) -> &'a str {
        &chapter.text[self.start as usize..self.end as usize]
    }

    fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// A place in a chapter's text that doesn't depend on how it's wrapped: a word of a paragraph.
/// Word indexes count hidden page markers too, so a position means the same text whether markers
/// are shown or not. Anchors order as the text does. The numbers are u32 as every line has one, and a
/// long chapter has 11,000 lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Anchor {
    /// Index of the paragraph in the chapter.
    pub paragraph: u32,
    /// Index of the word in the paragraph, as `is_word_break` splits them.
    pub word: u32,
}

impl Anchor {
    pub fn new(paragraph: usize, word: usize) -> Anchor {
        Anchor { paragraph: u32::try_from(paragraph).unwrap_or(u32::MAX), word: u32::try_from(word).unwrap_or(u32::MAX) }
    }
}

/// Whether `c` separates words: a space, a tab or a line break, but not a non-breaking space,
/// which keeps table cells and the like together. Layout, `word_at` and search all split words
/// with this, so a word number means the same word to each.
pub fn is_word_break(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n')
}

/// Where (part of) a word sits on a line, so search matches can be highlighted. Offsets count the
/// word's characters with page markers removed, the same text the search looks at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WordPos {
    /// Which word it is.
    pub place: Anchor,
    /// Column of the word's first character on this line.
    pub col: u16,
    /// Characters of the word that came before this line (a hard-split word continues).
    pub offset: u16,
    /// Characters of the word on this line.
    pub len: u16,
}

/// A line of a laid-out chapter, all of it from one paragraph.
#[derive(Clone, Default, Debug)]
pub struct TextLine {
    /// Which of the chapter's runs are its own.
    runs: Range<u32>,
    /// The first word on the line; None for blank lines.
    pub anchor: Option<Anchor>,
    /// Columns left empty before the first run.
    pub indent: u16,
}

impl TextLine {
    fn is_blank(&self) -> bool {
        self.runs.is_empty() && self.indent == 0
    }
}

/// What a chapter's layout depends on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutKey {
    /// Columns to wrap to.
    pub width: usize,
    /// Leaves out printed-edition page references.
    pub hide_page_markers: bool,
    /// Adds a blank line after every line of text, so paragraphs, already a blank line apart, get two.
    pub double_spacing: bool,
}

/// A chapter and the lines it's laid out in. The lines only say which parts of its text are on them, so
/// they mean nothing without it: here neither can be replaced on its own.
#[derive(Default)]
pub struct LaidOutChapter {
    chapter: Chapter,
    lines: Vec<TextLine>,
    /// What's on the lines, in order.
    runs: Vec<Run>,
    key: Option<LayoutKey>,
}

impl LaidOutChapter {
    /// A chapter still to be laid out: it has no lines yet.
    pub fn new(chapter: Chapter) -> LaidOutChapter {
        LaidOutChapter { chapter, ..LaidOutChapter::default() }
    }

    /// Lines with nothing on them but a place.
    #[cfg(test)]
    pub fn of_places(places: impl Iterator<Item = Option<Anchor>>) -> LaidOutChapter {
        LaidOutChapter { lines: places.map(|anchor| TextLine { anchor, ..TextLine::default() }).collect(), ..LaidOutChapter::default() }
    }

    /// Keeps the lines as they are when they're next drawn with these settings.
    #[cfg(test)]
    pub fn set_key(&mut self, key: LayoutKey) {
        self.key = Some(key);
    }

    /// Wraps the chapter into lines. Paragraphs are separated by one blank line (table rows are kept
    /// together), indents are scaled to columns and centred paragraphs are centred.
    pub fn lay_out(&mut self, title: &Title, key: LayoutKey) {
        let Filling { mut lines, mut runs, .. } = fill(title, &self.chapter, 0..self.chapter.paragraphs.len(), key, None);
        while lines.last().is_some_and(TextLine::is_blank) {
            lines.pop();
        }
        let lead = lines.iter().take_while(|l| l.is_blank()).count();
        lines.drain(..lead);
        if key.double_spacing {
            let mut spaced = Vec::with_capacity(lines.len() * 2);
            for line in lines {
                let blank = line.is_blank();
                spaced.push(line);
                if !blank {
                    spaced.push(TextLine::default());
                }
            }
            spaced.pop();
            lines = spaced;
        }
        // They're complete, so free the room kept for them to grow.
        lines.shrink_to_fit();
        runs.shrink_to_fit();
        (self.lines, self.runs, self.key) = (lines, runs, Some(key));
    }

    /// The settings it was last laid out for, or None if it hasn't been.
    pub fn key(&self) -> Option<LayoutKey> {
        self.key
    }

    pub fn chapter(&self) -> &Chapter {
        &self.chapter
    }

    pub fn lines(&self) -> &[TextLine] {
        &self.lines
    }

    /// The text on line `line`, in pieces that each have one style.
    pub fn runs(&self, line: usize) -> impl Iterator<Item = (&str, RunStyle)> {
        let own = self.lines.get(line).map_or(0..0, |l| l.runs.start as usize..l.runs.end as usize);
        self.runs[own].iter().map(|r| (r.text(&self.chapter), r.style))
    }

    /// Where the words on some of the lines are: each line that has any, with its words. Only highlighting
    /// needs them, for the lines on screen, so they aren't kept: a long chapter has over 100,000.
    pub fn words(&self, title: &Title, lines: Range<usize>) -> Vec<(usize, Vec<WordPos>)> {
        let Some(key) = self.key else { return Vec::new() };
        let mut out = Vec::new();
        // The paragraph last laid out, and the words on those of its lines still to come.
        let (mut paragraph, mut words) = (None, Vec::new().into_iter());
        for (n, line) in self.lines.iter().enumerate().take(lines.end).skip(lines.start) {
            let Some(at) = line.anchor.map(|a| a.paragraph) else { continue };
            if paragraph != Some(at) {
                paragraph = Some(at);
                // The first may have lines above these.
                let above = self.lines[..n].iter().rev().map(|l| l.anchor.map(|a| a.paragraph));
                let above = above.take_while(|p| p.is_none_or(|p| p == at)).flatten().count();
                words = self.words_by_line(title, at as usize, key).into_iter();
                words.by_ref().take(above).for_each(drop);
            }
            out.extend(words.next().map(|w| (n, w)));
        }
        out
    }

    /// Where the words of one paragraph are: a list for each of its lines that has an anchor.
    fn words_by_line(&self, title: &Title, paragraph: usize, key: LayoutKey) -> Vec<Vec<WordPos>> {
        fill(title, &self.chapter, paragraph..paragraph + 1, key, Some(Vec::new())).words.unwrap_or_default()
    }
}

/// The word at character `offset` of a paragraph's text, numbered as an `Anchor` numbers them: the
/// word holding that character, or the next word if it falls between words.
pub fn word_at(text: &str, offset: usize) -> usize {
    let (mut word, mut in_word) = (0, false);
    for (i, ch) in text.chars().enumerate() {
        let gap = is_word_break(ch);
        if i == offset {
            return if gap && in_word { word + 1 } else { word };
        }
        if gap && in_word {
            word += 1;
        }
        in_word = !gap;
    }
    word + usize::from(in_word)
}

/// A non-breaking space, in UTF-8.
const NBSP: &[u8] = "\u{A0}".as_bytes();

/// Number of terminal columns a string occupies (one per character).
pub fn columns(s: &str) -> usize {
    s.chars().count()
}

fn style_for(title: &Title, span: &Span) -> RunStyle {
    let f = title.font(span.font);
    let color = if f.b > 0x60 && f.r < 0x60 {
        RunColor::Blue
    } else if f.r > 0x60 && f.g < 0x60 && f.b < 0x60 {
        RunColor::Red
    } else {
        RunColor::Default
    };
    RunStyle { bold: f.bold, italic: f.italic, underline: f.underline, link: span.link, page_marker: false, color }
}

/// A word, which may change style part-way through (e.g. an italic title followed by "'s"):
/// its fragments are `frags` of the paragraph's.
struct Word {
    frags: Range<usize>,
    width: usize,
    space_before: bool,
    /// Forced line break ('\n') before this word.
    break_before: bool,
    /// Index of the word in the paragraph's source text.
    src: usize,
}

/// Finds page markers inside a word: the text carries page references to the printed editions
/// such as `<an_12>`, `<vi>`, `<nonfict_nonfict_1>` or an unlabelled `<>`. They are usually
/// separate words but can be glued to a neighbour ("worker—<vor_252>", "<nonfict_99>Americans").
/// Returns the char index ranges [start, end) of each marker.
pub fn page_marker_ranges(chars: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '<' {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            if j < chars.len() && chars[j] == '>' {
                out.push((i, j + 1));
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Marks the page markers in the last word's fragments (from `begin`) as such, or removes them when
/// `hide` is set, and updates `width`. Returns false when nothing is left of the word.
fn apply_page_markers(chapter: &Chapter, frags: &mut Vec<Run>, begin: usize, width: &mut usize, hide: bool) -> bool {
    let chars: Vec<char> = frags[begin..].iter().flat_map(|f| f.text(chapter).chars()).collect();
    let ranges = page_marker_ranges(&chars);
    if ranges.is_empty() {
        return true;
    }
    let word = frags.split_off(begin);
    *width = 0;
    let mut n = 0;
    for f in word {
        let mut rest = f.text(chapter);
        let mut start = f.start;
        while !rest.is_empty() {
            // Up to where a marker starts or ends.
            let marker = ranges.iter().any(|&(a, b)| (a..b).contains(&n));
            let edge = ranges.iter().flat_map(|&(a, b)| [a, b]).find(|&e| e > n).unwrap_or(usize::MAX);
            let (text, after) = rest.split_at(rest.char_indices().nth(edge - n).map_or(rest.len(), |(i, _)| i));
            let len = columns(text);
            n += len;
            rest = after;
            let end = start + text.len() as u32;
            if !(marker && hide) {
                *width += len;
                frags.push(Run { start, end, style: RunStyle { page_marker: marker, ..f.style } });
            }
            start = end;
        }
    }
    frags.len() > begin
}

/// Splits paragraphs into words and their fragments.
struct WordSplitter<'a> {
    chapter: &'a Chapter,
    hide_page_markers: bool,
    /// Whether the paragraph has a '<', so may have page markers. Few do.
    may_have_markers: bool,
    /// The word being read: where its fragments start among the paragraph's, its width, and
    /// whether a space or a line break came before it.
    begin: usize,
    width: usize,
    space_before: bool,
    break_before: bool,
    /// A space or line break seen since the last word, for the next one.
    pending_space: bool,
    pending_break: bool,
    /// The next word's index in the paragraph's source text.
    src: usize,
}

impl WordSplitter<'_> {
    /// The words of `para`, one of `chapter`'s, into `out`, and their fragments, into `pool` (both
    /// emptied first).
    fn words(title: &Title, chapter: &Chapter, para: &Paragraph, hide_page_markers: bool, out: &mut Vec<Word>, pool: &mut Vec<Run>) {
        out.clear();
        pool.clear();
        let mut s = WordSplitter {
            chapter,
            hide_page_markers,
            may_have_markers: chapter.paragraph_text(para).contains('<'),
            begin: 0,
            width: 0,
            space_before: false,
            break_before: false,
            pending_space: false,
            pending_break: false,
            src: 0,
        };
        for span in chapter.spans(para) {
            let style = style_for(title, span);
            let bytes = &chapter.text.as_bytes()[..span.end as usize];
            let mut i = span.start as usize;
            while i < bytes.len() {
                if is_word_break(char::from(bytes[i])) {
                    s.finish(out, pool);
                    let line_break = bytes[i] == b'\n';
                    s.pending_break |= line_break;
                    s.pending_space = !line_break;
                    i += 1;
                    continue;
                }
                // Up to the next break or non-breaking space, counting the bytes that start a character.
                let start = i;
                let mut chars = 0;
                while i < bytes.len() && !is_word_break(char::from(bytes[i])) && !bytes[i..].starts_with(NBSP) {
                    chars += usize::from(bytes[i] & 0xC0 != 0x80);
                    i += 1;
                }
                if i > start {
                    s.fragment(pool, start as u32..i as u32, style);
                    s.width += chars;
                }
                if bytes[i..].starts_with(NBSP) {
                    // A non-breaking space stays inside the word.
                    s.fragment(pool, SPACE, style);
                    s.width += 1;
                    i += NBSP.len();
                }
            }
        }
        s.finish(out, pool);
    }

    /// Adds to the current word, or starts the next one.
    fn fragment(&mut self, pool: &mut Vec<Run>, at: Range<u32>, style: RunStyle) {
        if pool.len() == self.begin {
            self.space_before = std::mem::take(&mut self.pending_space);
            self.break_before = std::mem::take(&mut self.pending_break);
        }
        pool.push(Run { start: at.start, end: at.end, style });
    }

    /// Ends the word being read. A word that disappears entirely (a hidden page marker) hands the line
    /// break before it on to the next word.
    fn finish(&mut self, out: &mut Vec<Word>, pool: &mut Vec<Run>) {
        if pool.len() == self.begin {
            return;
        }
        let src = self.src;
        self.src += 1;
        // Few words of the few paragraphs with a '<' have it.
        let may_be_marked = self.may_have_markers && pool[self.begin..].iter().any(|f| f.text(self.chapter).as_bytes().contains(&b'<'));
        let kept = !may_be_marked || apply_page_markers(self.chapter, pool, self.begin, &mut self.width, self.hide_page_markers);
        if kept {
            out.push(Word {
                frags: self.begin..pool.len(),
                width: self.width,
                space_before: self.space_before,
                break_before: self.break_before,
                src,
            });
            self.begin = pool.len();
        } else {
            self.pending_break |= self.break_before;
        }
        self.width = 0;
        self.space_before = false;
        self.break_before = false;
    }
}

/// The lines so far, and the one being filled. Its text is gathered in `next` for as long as it follows
/// on in the chapter's, so most lines are a single run.
struct Filling<'a> {
    chapter: &'a Chapter,
    lines: Vec<TextLine>,
    runs: Vec<Run>,
    /// Columns a line has, and how the paragraph's lines are aligned.
    width: usize,
    align: Align,
    /// The words on each line that has text, the one being filled last, if they're wanted
    /// (`LaidOutChapter::words`).
    words: Option<Vec<Vec<WordPos>>>,
    /// The line being filled: where its runs start in `runs`, its first word, its indent, and the
    /// column it's filled up to.
    first_run: usize,
    anchor: Option<Anchor>,
    indent: usize,
    col: usize,
    next: Run,
}

impl Filling<'_> {
    /// Adds part of a word, `len` characters.
    fn push(&mut self, run: Run, len: usize) {
        self.col += len;
        if run.start == self.next.end && run.style == self.next.style && !self.next.is_empty() {
            self.next.end = run.end;
        } else {
            self.end_run();
            self.next = run;
        }
    }

    /// Adds the space before a word that starts with `word`. Only a space between two parts in the same
    /// style, such as a link, has it too; otherwise it's plain.
    fn space(&mut self, word: &Run) {
        self.col += 1;
        let next = &mut self.next;
        // One space in the text, after what's gathered: the usual case.
        let follows = !next.is_empty() && next.end + 1 == word.start && self.chapter.text.as_bytes()[next.end as usize] == b' ';
        if follows && (next.style == word.style || next.style == RunStyle::default()) {
            next.end += 1;
            return;
        }
        self.end_run();
        let before = self.runs[self.first_run..].last().map(|r| r.style);
        let style = before.filter(|&s| s == word.style).unwrap_or_default();
        self.runs.push(Run { start: SPACE.start, end: SPACE.end, style });
    }

    /// Adds the text gathered so far to the line.
    fn end_run(&mut self) {
        if !self.next.is_empty() {
            self.runs.push(self.next);
            self.next.start = self.next.end;
        }
    }

    /// Adds a blank line, unless there's one already or no lines yet.
    fn blank_line(&mut self) {
        if self.lines.last().is_some_and(|l| !l.is_blank()) {
            self.lines.push(TextLine::default());
        }
    }

    /// Notes where a word, or the part of one on this line, is.
    fn add_word(&mut self, word: Option<WordPos>) {
        if let Some(line) = self.words.as_mut().and_then(|w| w.last_mut()) {
            line.extend(word);
        }
    }

    /// Starts a line `indent` columns in.
    fn start_line(&mut self, indent: usize) {
        self.first_run = self.runs.len();
        (self.indent, self.col) = (indent, indent);
        self.anchor = None;
        if let Some(words) = &mut self.words {
            words.push(Vec::new());
        }
    }

    /// Ends the line being filled. Centred and right-aligned text drops the paragraph's indent.
    fn end_line(&mut self) {
        self.end_run();
        let room = self.width.saturating_sub(self.col - self.indent);
        let indent = match self.align {
            Align::Left => self.indent,
            Align::Center => room / 2,
            Align::Right => room,
        };
        if let Some(words) = &mut self.words {
            for w in words.last_mut().into_iter().flatten() {
                w.col = (usize::from(w.col) - self.indent + indent) as u16;
            }
            if self.anchor.is_none() {
                words.pop();
            }
        }
        self.lines.push(TextLine { runs: self.first_run as u32..self.runs.len() as u32, anchor: self.anchor, indent: indent as u16 });
    }
}

/// Lays out some of a chapter's paragraphs, noting where each word is if `words` has a list for them.
fn fill<'a>(
    title: &Title,
    chapter: &'a Chapter,
    paragraphs: Range<usize>,
    key: LayoutKey,
    words: Option<Vec<Vec<WordPos>>>,
) -> Filling<'a> {
    let (width, hide_page_markers) = (key.width.max(10), key.hide_page_markers);
    let mut cur = Filling {
        chapter,
        lines: Vec::new(),
        runs: Vec::new(),
        width,
        align: Align::Left,
        words,
        first_run: 0,
        anchor: None,
        indent: 0,
        col: 0,
        next: Run { start: 0, end: 0, style: RunStyle::default() },
    };
    // About as many as there will be, to save most of the growing: a word is over 5 letters with its
    // space, and lines are rarely full.
    let len: usize = chapter.paragraphs[paragraphs.clone()].iter().map(|p| chapter.paragraph_text(p).len()).sum();
    let lines = len / width * 5 / 4 + paragraphs.len() * 2;
    cur.lines.reserve(lines);
    cur.runs.reserve(lines);
    let mut prev_table = false;
    // Reused from paragraph to paragraph.
    let (mut para_words, mut pool) = (Vec::new(), Vec::new());
    for pi in paragraphs {
        let para = &chapter.paragraphs[pi];
        WordSplitter::words(title, chapter, para, hide_page_markers, &mut para_words, &mut pool);
        if para_words.is_empty() {
            // Empty paragraphs (including ones that held only a hidden page marker) are vertical space.
            cur.blank_line();
            prev_table = false;
            continue;
        }
        if !(para.table_row && prev_table) {
            cur.blank_line();
        }
        prev_table = para.table_row;

        // Indents are in twips-like units; 180 units per column gives 2 columns for a 1/4" indent.
        let max_indent = (width / 2) as i32;
        let left = (para.left_indent / 180).clamp(0, max_indent);
        let first = (left + para.first_indent / 180).clamp(0, max_indent) as usize;
        let left = left as usize;
        cur.align = para.align;
        cur.start_line(first);

        for w in &para_words {
            if w.break_before {
                cur.end_line();
                cur.start_line(left);
            }
            if cur.col > cur.indent {
                if cur.col + usize::from(w.space_before) + w.width > width {
                    cur.end_line();
                    cur.start_line(left);
                } else if w.space_before {
                    cur.space(&pool[w.frags.start]);
                }
            }
            let anchor = Anchor::new(pi, w.src);
            cur.anchor.get_or_insert(anchor);
            // Records where the word's (non-marker) characters land, line by line.
            let mut placed = 0;
            let mut pos: Option<WordPos> = None;
            let mut note = |pos: &mut Option<WordPos>, col: usize, n: usize, marker: bool| {
                if marker || n == 0 {
                    return;
                }
                let p = pos.get_or_insert(WordPos { place: anchor, col: col as u16, offset: placed as u16, len: 0 });
                p.len += n as u16;
                placed += n;
            };
            // A word of one fragment has its width already.
            let single = w.frags.len() == 1;
            for f in &pool[w.frags.clone()] {
                let (mut f, mut len) = (*f, if single { w.width } else { columns(f.text(chapter)) });
                // Hard-split words longer than the line; almost every fragment fits as it is. Each new
                // line starts at the indent, which is at most half the width, so every pass places at
                // least one character.
                while cur.col + len > width {
                    let room = width.saturating_sub(cur.col).min(len);
                    let mid = f.text(chapter).char_indices().nth(room).map_or(f.end, |(i, _)| f.start + i as u32);
                    note(&mut pos, cur.col, room, f.style.page_marker);
                    if room > 0 {
                        cur.push(Run { end: mid, ..f }, room);
                    }
                    (f.start, len) = (mid, len - room);
                    cur.add_word(pos.take());
                    cur.end_line();
                    cur.start_line(left);
                    cur.anchor = Some(anchor);
                }
                note(&mut pos, cur.col, len, f.style.page_marker);
                cur.push(f, len);
            }
            cur.add_word(pos);
        }
        cur.end_line();
    }
    cur
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `apply_page_markers` on a word of one fragment: whether anything is left, the width, and
    /// (text, is_page_marker) for each fragment.
    fn mark(text: &str, hide: bool) -> (bool, usize, Vec<(String, bool)>) {
        let chapter = para(text, Align::Left, 0);
        let mut frags = vec![Run { start: SPACE.end, end: chapter.text.len() as u32, style: RunStyle::default() }];
        let mut width = columns(text);
        let kept = apply_page_markers(&chapter, &mut frags, 0, &mut width, hide);
        (kept, width, frags.iter().map(|f| (f.text(&chapter).to_string(), f.style.page_marker)).collect())
    }

    fn parts(p: &[(&str, bool)]) -> Vec<(String, bool)> {
        p.iter().map(|&(t, m)| (t.to_string(), m)).collect()
    }

    #[test]
    fn glued_markers_are_dimmed_separately() {
        assert_eq!(mark("<nonfict_99>Americans", false), (true, 21, parts(&[("<nonfict_99>", true), ("Americans", false)])));
        assert_eq!(mark("worker—<vor_252>", false), (true, 16, parts(&[("worker—", false), ("<vor_252>", true)])));
    }

    #[test]
    fn hiding_removes_only_the_marker() {
        assert_eq!(mark("<nonfict_99>Americans", true), (true, 9, parts(&[("Americans", false)])));
        for marker in ["<an_12>", "<vi>", "<nonfict_nonfict_1>", "<>"] {
            assert!(!mark(marker, true).0, "{marker} should disappear");
        }
        assert_eq!(mark("rights.<>", true), (true, 7, parts(&[("rights.", false)])));
    }

    /// A chapter of one paragraph.
    fn para(text: &str, align: Align, left_indent: i32) -> Chapter {
        let mut chapter = Chapter::default();
        chapter.add(Paragraph { align, left_indent, ..Paragraph::default() }, &[(text, None)]);
        chapter
    }

    /// A run points into the paragraph's text, so it has to end wherever what's shown isn't what the
    /// paragraph holds: other gaps than one space, non-breaking spaces and page markers.
    #[test]
    fn runs_end_where_what_is_shown_differs() {
        // Neighbours in the same style are joined here, as they look the same.
        let shown = |p: Chapter, width, hide_page_markers| -> Vec<Vec<(String, bool, Option<u32>)>> {
            let laid = laid_out(p, width, hide_page_markers);
            let joined = |line| {
                let mut out: Vec<(String, bool, Option<u32>)> = Vec::new();
                for (text, style) in laid.runs(line) {
                    match out.last_mut() {
                        Some(o) if (o.1, o.2) == (style.page_marker, style.link) => o.0.push_str(text),
                        _ => out.push((text.to_string(), style.page_marker, style.link)),
                    }
                }
                out
            };
            (0..laid.lines().len()).map(joined).collect()
        };
        let run = |text: &str, marker, link| (text.to_string(), marker, link);

        let p = || para("one  two\tthree four\u{A0}five <an_1> six<an_2>\nseven", Align::Left, 0);
        let first = vec![
            run("one two three four five ", false, None),
            run("<an_1>", true, None),
            run(" six", false, None),
            run("<an_2>", true, None),
        ];
        assert_eq!(shown(p(), 80, false), [first, vec![run("seven", false, None)]]);
        let hidden = ["one two three", "four five six", "seven"].map(|t| vec![run(t, false, None)]);
        assert_eq!(shown(p(), 13, true), hidden);
        // A line break before a hidden marker still counts.
        let p = para("one\n<an_1> two", Align::Left, 0);
        assert_eq!(shown(p, 80, true), [[run("one", false, None)], [run("two", false, None)]]);

        // Spans in different styles, the gaps between them inside one or the other.
        let mut p = Chapter::default();
        p.add(Paragraph::default(), &[("See ", None), ("Atlas  Shrugged", Some(1)), (" now", None)]);
        assert_eq!(shown(p, 80, false), [[run("See ", false, None), run("Atlas Shrugged", false, Some(1)), run(" now", false, None)]]);
    }

    #[test]
    fn finds_the_word_at_a_character() {
        // Words: Hello 0, world 1, "foo bar" 2 (a non-breaking space), <an_1> 3, next 4.
        let at = |offset| word_at("Hello  world\nfoo\u{A0}bar <an_1> next", offset);
        assert_eq!([at(0), at(2), at(5), at(6), at(7)], [0, 0, 1, 1, 1], "in and after a word");
        assert_eq!([at(12), at(13), at(17)], [2, 2, 2], "after a line break, and past a non-breaking space");
        assert_eq!([at(21), at(27), at(28), at(99)], [3, 4, 4, 5], "a page marker, the word after it, past the end");
    }

    fn laid_out(chapter: Chapter, width: usize, hide_page_markers: bool) -> LaidOutChapter {
        let mut laid = LaidOutChapter::new(chapter);
        laid.lay_out(&Title::empty(), LayoutKey { width, hide_page_markers, double_spacing: false });
        laid
    }

    fn texts(laid: &LaidOutChapter) -> Vec<String> {
        let text = |(n, l): (usize, &TextLine)| " ".repeat(l.indent.into()) + &laid.runs(n).map(|(t, _)| t).collect::<String>();
        laid.lines().iter().enumerate().map(text).collect()
    }

    /// One blank line between paragraphs, none between the rows of a table, and none at either end.
    #[test]
    fn paragraphs_are_a_blank_line_apart() {
        let mut chapter = Chapter::default();
        for (text, table_row) in [
            ("<an_1>", false),
            ("One", false),
            ("", false),
            ("Two", false),
            ("a 1", true),
            ("b 2", true),
            ("Three", false),
            ("<an_2>", false),
        ] {
            chapter.add(Paragraph { table_row, ..Paragraph::default() }, &[(text, None)]);
        }
        let mut laid = laid_out(chapter, 40, true);
        assert_eq!(texts(&laid), ["One", "", "Two", "", "a 1", "b 2", "", "Three"]);
        // Double spacing adds a blank line after each line of text.
        laid.lay_out(&Title::empty(), LayoutKey { width: 40, hide_page_markers: true, double_spacing: true });
        assert_eq!(texts(&laid), ["One", "", "", "Two", "", "", "a 1", "", "b 2", "", "", "Three"]);
    }

    /// A chapter's lines go with its text: laying it out again replaces them all, and a line it doesn't
    /// have has nothing on it.
    #[test]
    fn laying_out_again_replaces_the_lines() {
        let mut laid = LaidOutChapter::new(para("one two three four", Align::Left, 0));
        assert!(laid.lines().is_empty() && laid.key().is_none() && laid.words(&Title::empty(), 0..9).is_empty());
        for (width, lines) in [(80, vec!["one two three four"]), (10, vec!["one two", "three four"]), (13, vec!["one two three", "four"])] {
            let key = LayoutKey { width, ..LayoutKey::default() };
            laid.lay_out(&Title::empty(), key);
            assert_eq!((texts(&laid), laid.key()), (lines.iter().map(|l| l.to_string()).collect(), Some(key)));
        }
        assert_eq!(laid.runs(2).count(), 0);
        // Words 0 to 2 are on the first line, and 3 on the second.
        let words = |lines| -> Vec<(usize, Vec<u32>)> {
            let found = laid.words(&Title::empty(), lines);
            found.iter().map(|(n, w)| (*n, w.iter().map(|w| w.place.word).collect())).collect()
        };
        assert_eq!(words(0..9), [(0, vec![0, 1, 2]), (1, vec![3])]);
        assert_eq!((words(0..1), words(1..2)), (vec![(0, vec![0, 1, 2])], vec![(1, vec![3])]));
    }

    /// Accented letters and non-breaking spaces take a column each, however many bytes they are.
    #[test]
    fn width_is_counted_in_characters() {
        assert_eq!(texts(&laid_out(para("naïve café", Align::Left, 0), 10, false)), ["naïve café"]);
        assert_eq!(texts(&laid_out(para("a naïve café", Align::Left, 0), 11, false)), ["a naïve", "café"]);
        assert_eq!(texts(&laid_out(para("one\u{A0}two six", Align::Left, 0), 11, false)), ["one two six"]);
        assert_eq!(texts(&laid_out(para("six one\u{A0}two", Align::Left, 0), 10, false)), ["six", "one two"]);
    }

    #[test]
    fn long_words_are_split_to_fit() {
        // 64 characters with no spaces, as in Galt's speech; the indent is 2 columns.
        let long = "Faith—instinct—intuition—revelation—feeling—taste—urge—wish—whim";
        let chapter = para(&format!("{long} end"), Align::Left, 360);
        let laid = laid_out(chapter, 30, false);
        let texts = texts(&laid);
        for text in &texts {
            assert!(columns(text) <= 30, "{text:?} is wider than 30 columns");
        }
        let joined: String = texts.iter().map(|t| t.trim_start()).collect();
        assert_eq!(joined, format!("{long} end"));
        let words = laid.words(&Title::empty(), 0..texts.len());
        assert_eq!(words.len(), texts.len());
        let pieces: Vec<(u16, u16)> = words.iter().flat_map(|(_, w)| w).filter(|w| w.place.word == 0).map(|w| (w.col, w.offset)).collect();
        assert_eq!(pieces, [(2, 0), (2, 28), (2, 56)]);
        assert!(laid.lines().iter().all(|l| l.anchor == Some(Anchor::new(0, 0))), "every piece starts at the long word");
    }

    #[test]
    fn centred_and_right_aligned_lines_drop_the_indent() {
        for (align, col) in [(Align::Center, 7), (Align::Right, 14)] {
            let chapter = para("Chapter", align, 720);
            let laid = laid_out(chapter, 21, false);
            assert_eq!(texts(&laid), [format!("{}Chapter", " ".repeat(col))]);
            assert_eq!(usize::from(laid.words(&Title::empty(), 0..1)[0].1[0].col), col);
        }
    }

    #[test]
    fn other_angle_brackets_are_left_alone() {
        for text in ["a<b", "<not a marker", "x<y-z>", "<a.b>"] {
            assert_eq!(mark(text, true), (true, columns(text), parts(&[(text, false)])), "{text}");
        }
    }
}
