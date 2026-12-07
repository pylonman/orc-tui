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

    /// A run of `text` in this run's style.
    fn with_text(&self, text: String) -> Run {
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

    fn same_style(&self, o: &Run) -> bool {
        self.bold == o.bold
            && self.italic == o.italic
            && self.underline == o.underline
            && self.link == o.link
            && self.color == o.color
            && self.page_marker == o.page_marker
    }
}

/// A place in a chapter's text that doesn't depend on how it's wrapped: a word of a paragraph.
/// Word indexes count hidden page markers too, so a position means the same text whether markers
/// are shown or not. Anchors order as the text does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Anchor {
    /// Index of the paragraph in the chapter.
    pub paragraph: usize,
    /// Index of the word in the paragraph, as `is_word_break` splits them.
    pub word: usize,
}

impl Anchor {
    pub const fn new(paragraph: usize, word: usize) -> Anchor {
        Anchor { paragraph, word }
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

    /// Like `push`, copying the run (from a `Pool`).
    fn push_ref(&mut self, run: &Run) {
        match self.runs.last_mut() {
            Some(last) if last.same_style(run) => last.text.push_str(&run.text),
            _ => self.runs.push(run.clone()),
        }
    }

    fn push(&mut self, run: Run) {
        match self.runs.last_mut() {
            Some(last) if last.same_style(&run) => last.text.push_str(&run.text),
            _ => self.runs.push(run),
        }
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

fn style_for(title: &Title, span: &Span) -> Run {
    let f = title.font(span.font);
    let color = if f.b > 0x60 && f.r < 0x60 {
        RunColor::Blue
    } else if f.r > 0x60 && f.g < 0x60 && f.b < 0x60 {
        RunColor::Red
    } else {
        RunColor::Default
    };
    Run { text: String::new(), bold: f.bold, italic: f.italic, underline: f.underline, link: span.link, page_marker: false, color }
}

/// A word, which may change style part-way through (e.g. an italic title followed by "'s"):
/// its fragments are `Pool::runs[frags]`.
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

/// Marks the page markers in a word's fragments as such, or removes them when `hide` is set, and
/// updates `width`. Returns false when nothing is left of the word.
fn apply_page_markers(frags: &mut Vec<Run>, width: &mut usize, hide: bool) -> bool {
    if !frags.iter().any(|f| f.text.contains('<')) {
        return true;
    }
    let chars: Vec<(char, usize)> = frags.iter().enumerate().flat_map(|(fi, f)| f.text.chars().map(move |c| (c, fi))).collect();
    let plain: Vec<char> = chars.iter().map(|&(c, _)| c).collect();
    let ranges = page_marker_ranges(&plain);
    if ranges.is_empty() {
        return true;
    }
    let mut marked: Vec<Run> = Vec::new();
    for (i, &(c, fi)) in chars.iter().enumerate() {
        let marker = ranges.iter().any(|&(a, b)| (a..b).contains(&i));
        if marker && hide {
            continue;
        }
        let style = Run { page_marker: marker, ..frags[fi].with_text(String::new()) };
        match marked.last_mut() {
            Some(last) if last.same_style(&style) => last.text.push(c),
            _ => marked.push(Run { text: c.to_string(), ..style }),
        }
    }
    *width = marked.iter().map(|f| columns(&f.text)).sum();
    *frags = marked;
    !frags.is_empty()
}

/// The fragments of one paragraph's words, reused from paragraph to paragraph. Runs past `len`
/// are left over from longer paragraphs and keep their text's memory for the next words, so
/// splitting a paragraph into words rarely allocates.
#[derive(Default)]
struct Pool {
    runs: Vec<Run>,
    len: usize,
}

impl Pool {
    /// Adds an empty fragment in `style`.
    fn push_style(&mut self, style: &Run) {
        if let Some(r) = self.runs.get_mut(self.len) {
            let mut text = std::mem::take(&mut r.text);
            text.clear();
            *r = style.with_text(text);
        } else {
            self.runs.push(style.with_text(String::new()));
        }
        self.len += 1;
    }

    fn push(&mut self, run: Run) {
        if let Some(r) = self.runs.get_mut(self.len) {
            *r = run;
        } else {
            self.runs.push(run);
        }
        self.len += 1;
    }
}

/// Splits paragraphs into words, the fragments going into a `Pool`.
#[derive(Default)]
struct WordSplitter {
    hide_page_markers: bool,
    /// The word being read: where its fragments start in the pool, its width, and whether a space
    /// or a line break came before it.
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
    /// The words of `para`, into `out` (emptied first) and `pool`.
    fn words(title: &Title, para: &Paragraph, hide_page_markers: bool, out: &mut Vec<Word>, pool: &mut Pool) {
        out.clear();
        pool.len = 0;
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
                    s.fragment(pool, &style).push_str(&text[start..i]);
                    s.width += chars;
                }
                if nbsp {
                    // A non-breaking space stays inside the word.
                    s.fragment(pool, &style).push(' ');
                    s.width += 1;
                    i += '\u{A0}'.len_utf8();
                }
            }
        }
        s.finish(out, pool);
    }

    /// The text of the current word's last fragment, if it's in `style`, or of a new one.
    fn fragment<'p>(&mut self, pool: &'p mut Pool, style: &Run) -> &'p mut String {
        if pool.len == self.begin {
            self.space_before = std::mem::take(&mut self.pending_space);
            self.break_before = std::mem::take(&mut self.pending_break);
            pool.push_style(style);
        } else if !pool.runs[pool.len - 1].same_style(style) {
            pool.push_style(style);
        }
        &mut pool.runs[pool.len - 1].text
    }

    /// Ends the word being read. A word that disappears entirely (a hidden page marker) hands its
    /// leading space and line break on to the next word.
    fn finish(&mut self, out: &mut Vec<Word>, pool: &mut Pool) {
        if pool.len == self.begin {
            return;
        }
        let src = self.src;
        self.src += 1;
        // Few words hold a page marker; they are copied out, marked and put back.
        let frags = &pool.runs[self.begin..pool.len];
        let kept = !frags.iter().any(|f| f.text.contains('<')) || {
            let mut frags = frags.to_vec();
            let kept = apply_page_markers(&mut frags, &mut self.width, self.hide_page_markers);
            pool.len = self.begin;
            for f in frags {
                pool.push(f);
            }
            kept
        };
        if kept {
            out.push(Word {
                frags: self.begin..pool.len,
                width: self.width,
                space_before: self.space_before,
                break_before: self.break_before,
                src,
            });
            self.begin = pool.len;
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
    let (mut para_words, mut pool) = (Vec::new(), Pool::default());
    // The indent each of a paragraph's lines starts with.
    let mut indents: Vec<usize> = Vec::new();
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

        // A line starts with room for a typical line's words, and the indent run (which plain
        // text merges into) with room for the line's text, so neither grows a word at a time.
        let start_line = |indent: usize| {
            let mut l = TextLine { words: Vec::with_capacity(width / 6), ..TextLine::default() };
            if indent > 0 {
                let mut text = String::with_capacity(width);
                text.extend(std::iter::repeat_n(' ', indent));
                l.runs.push(Run::plain(text));
            }
            l
        };

        indents.clear();
        let para_start = lines.len();
        let mut cur = start_line(first);
        let mut cur_width = first;
        let mut indent_now = first;

        for w in &para_words {
            if w.break_before {
                lines.push(std::mem::replace(&mut cur, start_line(left)));
                indents.push(indent_now);
                cur_width = left;
                indent_now = left;
            }
            let mut at_start = cur_width == indent_now;
            let need = usize::from(!at_start && w.space_before) + w.width;
            if !at_start && cur_width + need > width {
                lines.push(std::mem::replace(&mut cur, start_line(left)));
                indents.push(indent_now);
                cur_width = left;
                indent_now = left;
                at_start = true;
            }
            if !at_start && w.space_before {
                // Only carry link/underline styling across the gap when both sides have it;
                // otherwise the space is plain. It almost always extends the last run.
                match cur.runs.last_mut() {
                    Some(last) if last.same_style(&pool.runs[w.frags.start]) || last.same_style(&Run::default()) => last.text.push(' '),
                    _ => cur.runs.push(Run::plain(" ")),
                }
                cur_width += 1;
            }
            cur.anchor.get_or_insert(Anchor::new(pi, w.src));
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
            for f in &pool.runs[w.frags.clone()] {
                // Almost every fragment fits as it is; skip the character copy below for those.
                let len = if single { w.width } else { columns(&f.text) };
                if cur_width + len <= width {
                    note(&mut pos, cur_width, len, f.page_marker);
                    cur_width += len;
                    cur.push_ref(f);
                    continue;
                }
                // Hard-split words longer than the line. Each new line starts at the indent, which
                // is at most half the width, so every pass places at least one character.
                let mut rest: Vec<char> = f.text.chars().collect();
                while cur_width + rest.len() > width {
                    let room = width.saturating_sub(cur_width).min(rest.len());
                    let head: String = rest.drain(..room).collect();
                    note(&mut pos, cur_width, room, f.page_marker);
                    if !head.is_empty() {
                        cur.push(f.with_text(head));
                    }
                    cur.words.extend(pos.take());
                    lines.push(std::mem::replace(&mut cur, start_line(left)));
                    indents.push(indent_now);
                    cur.anchor = Some(Anchor::new(pi, w.src));
                    cur_width = left;
                    indent_now = left;
                }
                note(&mut pos, cur_width, rest.len(), f.page_marker);
                cur_width += rest.len();
                cur.push(f.with_text(rest.into_iter().collect()));
            }
            cur.words.extend(pos.take());
        }
        if cur_width > indent_now || lines.len() == para_start {
            lines.push(cur);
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
        let mut frags = vec![Run::plain(text)];
        let mut width = columns(text);
        let kept = apply_page_markers(&mut frags, &mut width, hide);
        (kept, width, frags.into_iter().map(|f| (f.text, f.page_marker)).collect())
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
