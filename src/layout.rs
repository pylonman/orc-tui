//! Word-wraps decoded paragraphs into styled lines for a fixed-width display.

use crate::orc::{Align, Paragraph, Span, Title};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum RunColor {
    #[default]
    Default,
    Red,
    Blue,
}

#[derive(Clone, Default, Debug)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Inside a link: its target (see `Title::link_target`).
    pub link: Option<u32>,
    /// Printed-edition page reference such as `<an_12>`.
    pub page_marker: bool,
    pub color: RunColor,
}

impl Run {
    fn plain(text: impl Into<String>) -> Run {
        Run { text: text.into(), ..Run::default() }
    }

    fn style(&self) -> RunStyle {
        RunStyle {
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            link: self.link,
            page_marker: self.page_marker,
            color: self.color,
        }
    }
}

/// How a `Run` looks, without its text.
#[derive(Clone, Copy, PartialEq, Default)]
struct RunStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    link: Option<u32>,
    page_marker: bool,
    color: RunColor,
}

impl RunStyle {
    fn run(self, text: String) -> Run {
        Run {
            text,
            bold: self.bold,
            italic: self.italic,
            underline: self.underline,
            link: self.link,
            page_marker: self.page_marker,
            color: self.color,
        }
    }
}

/// A piece of a word in one style: `at` in the text of `span`.
#[derive(Clone)]
struct Frag<'a> {
    span: &'a str,
    at: Range<usize>,
    style: RunStyle,
}

impl<'a> Frag<'a> {
    fn text(&self) -> &'a str {
        &self.span[self.at.clone()]
    }
}

/// A line being filled. Text that follows on in the paragraph is gathered in `next` and copied to the
/// line in one go. Copying each word on its own, first out of the paragraph and then to the line, made
/// layout take about twice as long in the Linux release: musl's memcpy is slow for such short copies.
#[derive(Default)]
struct Filling<'a> {
    line: TextLine,
    /// The line's words so far. `finish` copies them to the line, in a list of just the right size:
    /// they're the largest part of a laid-out chapter.
    words: Vec<WordPos>,
    /// The text of the span `next` is from, and where in it that is.
    span: &'a str,
    next: Range<usize>,
    style: RunStyle,
}

impl<'a> Filling<'a> {
    /// Adds part of a word, `at` in the text of `span`.
    fn push(&mut self, span: &'a str, at: Range<usize>, style: RunStyle) {
        if at.start == self.next.end && style == self.style && std::ptr::eq(span, self.span) && !self.next.is_empty() {
            self.next.end = at.end;
        } else {
            self.copy();
            (self.span, self.next, self.style) = (span, at, style);
        }
    }

    /// Adds the space before a word that starts at `at` in the text of `span`.
    fn space(&mut self, span: &'a str, at: usize, style: RunStyle) {
        if self.next.end + 1 == at
            && style == self.style
            && std::ptr::eq(span, self.span)
            && !self.next.is_empty()
            && span.as_bytes()[at - 1] == b' '
        {
            self.next.end = at;
            return;
        }
        self.copy();
        // Only carry link/underline styling across the gap when both sides have it;
        // otherwise the space is plain. It almost always extends the last run.
        match self.line.runs.last_mut() {
            Some(last) if last.style() == style || last.style() == RunStyle::default() => last.text.push(' '),
            _ => self.line.add_run(Run::plain(" ")),
        }
    }

    /// Copies the text gathered so far to the line.
    fn copy(&mut self) {
        if !self.next.is_empty() {
            self.line.push(&self.span[self.next.clone()], self.style);
            self.next = 0..0;
        }
    }

    /// The finished line, starting on `next` in its place.
    fn finish(&mut self, next: TextLine) -> TextLine {
        self.copy();
        self.line.words = self.words.to_vec();
        self.words.clear();
        std::mem::replace(&mut self.line, next)
    }
}

/// A place in a chapter's text that doesn't depend on how it's wrapped: a word of a paragraph.
/// Word indexes count hidden page markers too, so a position means the same text whether markers
/// are shown or not. Anchors order as the text does. The numbers are u32 to keep `WordPos` small, as
/// a long chapter has over 100,000 of them.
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
    pub anchor: Anchor,
    /// Column of the word's first character on this line.
    pub col: u16,
    /// Characters of the word that came before this line (a hard-split word continues).
    pub offset: u16,
    /// Characters of the word on this line.
    pub len: u16,
}

#[derive(Clone, Default, Debug)]
pub struct TextLine {
    pub runs: Vec<Run>,
    /// The first word on the line; None for blank lines.
    pub anchor: Option<Anchor>,
    /// Every word on the line, in order.
    pub words: Vec<WordPos>,
}

impl TextLine {
    pub fn is_blank(&self) -> bool {
        self.runs.is_empty()
    }

    fn width(&self) -> usize {
        self.runs.iter().map(|r| columns(&r.text)).sum()
    }

    /// Adds text to the end, to the last run if it's in the same style.
    fn push(&mut self, text: &str, style: RunStyle) {
        match self.runs.last_mut() {
            Some(last) if last.style() == style => last.text.push_str(text),
            _ => self.add_run(style.run(text.to_string())),
        }
    }

    /// Adds a run to the end. Most lines have just one, and a Vec would start with room for four.
    fn add_run(&mut self, run: Run) {
        if self.runs.capacity() == 0 {
            self.runs.reserve_exact(1);
        }
        self.runs.push(run);
    }
}

/// The word at character `offset` of a paragraph's text, numbered as an `Anchor` numbers them: the
/// word holding that character, or the next word if it falls between words.
pub fn word_at(para: &Paragraph, offset: usize) -> usize {
    let (mut word, mut in_word) = (0, false);
    for (i, ch) in para.spans.iter().flat_map(|s| s.text.chars()).enumerate() {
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
fn apply_page_markers(frags: &mut Vec<Frag>, begin: usize, width: &mut usize, hide: bool) -> bool {
    let chars: Vec<char> = frags[begin..].iter().flat_map(|f| f.text().chars()).collect();
    let ranges = page_marker_ranges(&chars);
    if ranges.is_empty() {
        return true;
    }
    let word = frags.split_off(begin);
    *width = 0;
    let mut n = 0;
    for f in word {
        let mut rest = f.text();
        let mut start = f.at.start;
        while !rest.is_empty() {
            // Up to where a marker starts or ends.
            let marker = ranges.iter().any(|&(a, b)| (a..b).contains(&n));
            let edge = ranges.iter().flat_map(|&(a, b)| [a, b]).find(|&e| e > n).unwrap_or(usize::MAX);
            let end = rest.char_indices().nth(edge - n).map_or(rest.len(), |(i, _)| i);
            let (text, after) = rest.split_at(end);
            let len = columns(text);
            n += len;
            rest = after;
            let at = start..start + text.len();
            start = at.end;
            if !(marker && hide) {
                *width += len;
                frags.push(Frag { span: f.span, at, style: RunStyle { page_marker: marker, ..f.style } });
            }
        }
    }
    frags.len() > begin
}

/// Splits paragraphs into words and their fragments.
#[derive(Default)]
struct WordSplitter {
    hide_page_markers: bool,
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

impl WordSplitter {
    /// The words of `para`, into `out`, and their fragments, into `pool` (both emptied first).
    fn words<'a>(title: &Title, para: &'a Paragraph, hide_page_markers: bool, out: &mut Vec<Word>, pool: &mut Vec<Frag<'a>>) {
        out.clear();
        pool.clear();
        let mut s = WordSplitter { hide_page_markers, ..WordSplitter::default() };
        for span in &para.spans {
            let style = style_for(title, span);
            let text = span.text.as_str();
            let bytes = text.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\n' {
                    s.finish(out, pool);
                    s.pending_break = true;
                    s.pending_space = false;
                    i += 1;
                    continue;
                }
                if is_word_break(char::from(bytes[i])) {
                    s.finish(out, pool);
                    s.pending_space = true;
                    i += 1;
                    continue;
                }
                // Copy the run of characters up to the next break or non-breaking space at once.
                // Word breaks are ASCII, so only other characters need decoding.
                let start = i;
                let mut chars = 0;
                let mut nbsp = false;
                while i < bytes.len() {
                    if bytes[i] < 0x80 {
                        if is_word_break(char::from(bytes[i])) {
                            break;
                        }
                        i += 1;
                    } else {
                        let c = text[i..].chars().next().unwrap_or_default();
                        if c == '\u{A0}' {
                            nbsp = true;
                            break;
                        }
                        i += c.len_utf8();
                    }
                    chars += 1;
                }
                if i > start {
                    s.fragment(pool, text, start..i, style);
                    s.width += chars;
                }
                if nbsp {
                    // A non-breaking space stays inside the word.
                    s.fragment(pool, " ", 0..1, style);
                    s.width += 1;
                    i += '\u{A0}'.len_utf8();
                }
            }
        }
        s.finish(out, pool);
    }

    /// Adds to the current word, or starts the next one.
    fn fragment<'a>(&mut self, pool: &mut Vec<Frag<'a>>, span: &'a str, at: Range<usize>, style: RunStyle) {
        if pool.len() == self.begin {
            self.space_before = std::mem::take(&mut self.pending_space);
            self.break_before = std::mem::take(&mut self.pending_break);
        }
        pool.push(Frag { span, at, style });
    }

    /// Ends the word being read. A word that disappears entirely (a hidden page marker) hands its
    /// leading space and line break on to the next word.
    fn finish(&mut self, out: &mut Vec<Word>, pool: &mut Vec<Frag>) {
        if pool.len() == self.begin {
            return;
        }
        let src = self.src;
        self.src += 1;
        // Few words hold a page marker.
        let kept = !pool[self.begin..].iter().any(|f| f.text().as_bytes().contains(&b'<'))
            || apply_page_markers(pool, self.begin, &mut self.width, self.hide_page_markers);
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
            self.pending_space |= self.space_before;
            self.pending_break |= self.break_before;
        }
        self.width = 0;
        self.space_before = false;
        self.break_before = false;
    }
}

/// Wraps paragraphs to `width` columns. Paragraphs are separated by one blank line (table rows
/// are kept together), indents are scaled to columns and centred paragraphs are centred. With
/// `hide_page_markers`, printed-edition page references are left out.
pub fn layout(title: &Title, paragraphs: &[Paragraph], width: usize, hide_page_markers: bool) -> Vec<TextLine> {
    let width = width.max(10);
    let mut lines: Vec<TextLine> = Vec::new();
    fn blank_line(lines: &mut Vec<TextLine>) {
        if lines.last().is_some_and(|l| !l.is_blank()) {
            lines.push(TextLine::default());
        }
    }

    let mut prev_table = false;
    // Reused from paragraph to paragraph.
    let (mut para_words, mut pool) = (Vec::new(), Vec::new());
    // The indent each of a paragraph's lines starts with.
    let mut indents: Vec<usize> = Vec::new();
    let mut cur = Filling::default();
    for (pi, para) in paragraphs.iter().enumerate() {
        WordSplitter::words(title, para, hide_page_markers, &mut para_words, &mut pool);
        if para_words.is_empty() {
            // Empty paragraphs (including ones that held only a hidden page marker) are vertical space.
            blank_line(&mut lines);
            prev_table = false;
            continue;
        }
        if !(para.table_row && prev_table) {
            blank_line(&mut lines);
        }
        prev_table = para.table_row;

        // Indents are in twips-like units; 180 units per column gives 2 columns for a 1/4" indent.
        let max_indent = (width / 2) as i32;
        let left = (para.left_indent / 180).clamp(0, max_indent);
        let first = (left + para.first_indent / 180).clamp(0, max_indent) as usize;
        let left = left as usize;

        // The indent run (which plain text merges into) starts with room for the line's text, so it
        // doesn't grow a piece at a time.
        let start_line = |indent: usize| {
            let mut l = TextLine::default();
            if indent > 0 {
                let mut text = String::with_capacity(width);
                text.extend(std::iter::repeat_n(' ', indent));
                l.add_run(Run::plain(text));
            }
            l
        };

        indents.clear();
        let para_start = lines.len();
        cur.line = start_line(first);
        cur.words.clear();
        let mut cur_width = first;
        let mut indent_now = first;

        for w in &para_words {
            if w.break_before {
                lines.push(cur.finish(start_line(left)));
                indents.push(indent_now);
                cur_width = left;
                indent_now = left;
            }
            let mut at_start = cur_width == indent_now;
            let need = usize::from(!at_start && w.space_before) + w.width;
            if !at_start && cur_width + need > width {
                lines.push(cur.finish(start_line(left)));
                indents.push(indent_now);
                cur_width = left;
                indent_now = left;
                at_start = true;
            }
            if !at_start && w.space_before {
                let f = &pool[w.frags.start];
                cur.space(f.span, f.at.start, f.style);
                cur_width += 1;
            }
            cur.line.anchor.get_or_insert(Anchor::new(pi, w.src));
            // Records where the word's (non-marker) characters land, line by line.
            let mut placed = 0;
            let mut pos: Option<WordPos> = None;
            let mut note = |pos: &mut Option<WordPos>, col: usize, n: usize, marker: bool| {
                if marker || n == 0 {
                    return;
                }
                let p = pos.get_or_insert(WordPos { anchor: Anchor::new(pi, w.src), col: col as u16, offset: placed as u16, len: 0 });
                p.len += n as u16;
                placed += n;
            };
            // A word of one fragment has its width already.
            let single = w.frags.len() == 1;
            for f in &pool[w.frags.clone()] {
                // Almost every fragment fits as it is.
                let len = if single { w.width } else { columns(f.text()) };
                if cur_width + len <= width {
                    note(&mut pos, cur_width, len, f.style.page_marker);
                    cur_width += len;
                    cur.push(f.span, f.at.clone(), f.style);
                    continue;
                }
                // Hard-split words longer than the line. Each new line starts at the indent, which
                // is at most half the width, so every pass places at least one character.
                let (mut at, mut len) = (f.at.clone(), len);
                while cur_width + len > width {
                    let room = width.saturating_sub(cur_width).min(len);
                    let mid = f.span[at.clone()].char_indices().nth(room).map_or(at.end, |(i, _)| at.start + i);
                    note(&mut pos, cur_width, room, f.style.page_marker);
                    if mid > at.start {
                        cur.push(f.span, at.start..mid, f.style);
                    }
                    (at.start, len) = (mid, len - room);
                    cur.words.extend(pos.take());
                    lines.push(cur.finish(start_line(left)));
                    indents.push(indent_now);
                    cur.line.anchor = Some(Anchor::new(pi, w.src));
                    cur_width = left;
                    indent_now = left;
                }
                note(&mut pos, cur_width, len, f.style.page_marker);
                cur_width += len;
                cur.push(f.span, at, f.style);
            }
            cur.words.extend(pos.take());
        }
        if cur_width > indent_now || lines.len() == para_start {
            lines.push(cur.finish(TextLine::default()));
            indents.push(indent_now);
        }

        if para.align == Align::Left {
            continue;
        }
        for (l, &indent) in lines[para_start..].iter_mut().zip(&indents) {
            // Re-pad from scratch: drop the indent and centre/right-align the text. The indent
            // run may have merged with plain text after it, so cut exactly its width.
            if indent > 0 {
                if let Some(first) = l.runs.first_mut() {
                    first.text.drain(..indent); // spaces, one byte each
                    if first.text.is_empty() {
                        l.runs.remove(0);
                    }
                }
            }
            let mut pad = width.saturating_sub(l.width());
            if para.align == Align::Center {
                pad /= 2;
            }
            if pad > 0 {
                l.runs.insert(0, Run::plain(" ".repeat(pad)));
            }
            for w in &mut l.words {
                w.col = (usize::from(w.col) + pad - indent) as u16;
            }
        }
    }
    while lines.last().is_some_and(TextLine::is_blank) {
        lines.pop();
    }
    let lead = lines.iter().take_while(|l| l.is_blank()).count();
    lines.drain(..lead);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `apply_page_markers` on a word of one fragment: whether anything is left, the width, and
    /// (text, is_page_marker) for each fragment.
    fn mark(text: &str, hide: bool) -> (bool, usize, Vec<(String, bool)>) {
        let mut frags = vec![Frag { span: text, at: 0..text.len(), style: RunStyle::default() }];
        let mut width = columns(text);
        let kept = apply_page_markers(&mut frags, 0, &mut width, hide);
        (kept, width, frags.iter().map(|f| (f.text().to_string(), f.style.page_marker)).collect())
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

    fn para(text: &str, align: Align, left_indent: i32) -> Paragraph {
        Paragraph { spans: vec![Span { text: text.into(), font: 0, link: None }], align, left_indent, ..Paragraph::default() }
    }

    /// Text is copied to a line a stretch at a time, which has to end wherever what's shown isn't what
    /// the paragraph holds: other gaps than one space, non-breaking spaces and page markers.
    #[test]
    fn stretches_of_text_end_where_what_is_shown_differs() {
        let shown = |p: &Paragraph, width, hide| -> Vec<Vec<(String, bool, Option<u32>)>> {
            let lines = layout(&Title::empty(), std::slice::from_ref(p), width, hide);
            lines.into_iter().map(|l| l.runs.into_iter().map(|r| (r.text, r.page_marker, r.link)).collect()).collect()
        };
        let run = |text: &str, marker, link| (text.to_string(), marker, link);

        let p = para("one  two\tthree four\u{A0}five <an_1> six<an_2>\nseven", Align::Left, 0);
        let first = vec![
            run("one two three four five ", false, None),
            run("<an_1>", true, None),
            run(" six", false, None),
            run("<an_2>", true, None),
        ];
        assert_eq!(shown(&p, 80, false), [first, vec![run("seven", false, None)]]);
        let hidden = ["one two three", "four five six", "seven"].map(|t| vec![run(t, false, None)]);
        assert_eq!(shown(&p, 13, true), hidden);

        // Spans in different styles, the gaps between them inside one or the other.
        let span = |text: &str, link| Span { text: text.into(), font: 0, link };
        let p = Paragraph { spans: vec![span("See ", None), span("Atlas  Shrugged", Some(1)), span(" now", None)], ..Paragraph::default() };
        assert_eq!(shown(&p, 80, false), [[run("See ", false, None), run("Atlas Shrugged", false, Some(1)), run(" now", false, None)]]);
    }

    #[test]
    fn finds_the_word_at_a_character() {
        // Words: Hello 0, world 1, "foo bar" 2 (a non-breaking space), <an_1> 3, next 4.
        let p = para("Hello  world\nfoo\u{A0}bar <an_1> next", Align::Left, 0);
        let at = |offset| word_at(&p, offset);
        assert_eq!([at(0), at(2), at(5), at(6), at(7)], [0, 0, 1, 1, 1], "in and after a word");
        assert_eq!([at(12), at(13), at(17)], [2, 2, 2], "after a line break, and past a non-breaking space");
        assert_eq!([at(21), at(27), at(28), at(99)], [3, 4, 4, 5], "a page marker, the word after it, past the end");
    }

    fn text_of(l: &TextLine) -> String {
        l.runs.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn long_words_are_split_to_fit() {
        // 64 characters with no spaces, as in Galt's speech; the indent is 2 columns.
        let long = "Faith—instinct—intuition—revelation—feeling—taste—urge—wish—whim";
        let lines = layout(&Title::empty(), &[para(&format!("{long} end"), Align::Left, 360)], 30, false);
        for l in &lines {
            assert!(l.width() <= 30, "{:?} is wider than 30 columns", text_of(l));
        }
        let joined: String = lines.iter().map(|l| text_of(l).trim_start().to_string()).collect();
        assert_eq!(joined, format!("{long} end"));
        let parts: Vec<(u16, u16)> =
            lines.iter().flat_map(|l| &l.words).filter(|w| w.anchor == Anchor::new(0, 0)).map(|w| (w.col, w.offset)).collect();
        assert_eq!(parts, [(2, 0), (2, 28), (2, 56)]);
        assert!(lines.iter().all(|l| l.anchor == Some(Anchor::new(0, 0))), "every piece starts at the long word");
    }

    #[test]
    fn centred_lines_drop_the_indent() {
        // Plain text merges with the indent run in front of it; centring must still remove it.
        let lines = layout(&Title::empty(), &[para("Chapter", Align::Center, 720)], 21, false);
        assert_eq!(text_of(&lines[0]), format!("{}Chapter", " ".repeat(7)));
        assert_eq!(lines[0].words[0].col, 7);
    }

    #[test]
    fn other_angle_brackets_are_left_alone() {
        for text in ["a<b", "<not a marker", "x<y-z>", "<a.b>"] {
            assert_eq!(mark(text, true), (true, columns(text), parts(&[(text, false)])), "{text}");
        }
    }
}
