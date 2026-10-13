//! Word-wraps decoded paragraphs into styled lines for a fixed-width display.

use crate::title::{Align, Paragraph, Span, Title};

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
    pub link: bool,
    /// Printed-edition page reference such as `<an_12>`.
    pub page_marker: bool,
    pub color: RunColor,
}

impl Run {
    fn plain(text: impl Into<String>) -> Run {
        Run { text: text.into(), ..Run::default() }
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

/// A place in a chapter's text that doesn't depend on how it's wrapped: (paragraph index, word
/// index within the paragraph). Word indexes count hidden page markers too, so a position means
/// the same text whether markers are shown or not.
pub type Anchor = (usize, usize);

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
pub struct Line {
    pub runs: Vec<Run>,
    /// The first word on the line; None for blank lines.
    pub anchor: Option<Anchor>,
    /// Every word on the line, in order.
    pub words: Vec<WordPos>,
}

impl Line {
    pub fn is_blank(&self) -> bool {
        self.runs.is_empty()
    }

    fn width(&self) -> usize {
        self.runs.iter().map(|r| columns(&r.text)).sum()
    }

    fn push(&mut self, run: Run) {
        match self.runs.last_mut() {
            Some(last) if last.same_style(&run) => last.text.push_str(&run.text),
            _ => self.runs.push(run),
        }
    }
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

/// A word may change style part-way through (e.g. an italic title followed by "'s").
#[derive(Default)]
struct Word {
    frags: Vec<Run>,
    width: usize,
    space_before: bool,
    /// Forced line break ('\n') before this word.
    break_before: bool,
    /// Index of the word in the paragraph's source text.
    src: usize,
}

/// Finds page markers inside a word: the text carries page references to the printed editions
/// such as "<an_12>", "<vi>", "<nonfict_nonfict_1>" or an unlabelled "<>". They are usually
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

/// Marks the page markers in a word as such, or removes them when `hide` is set. Returns false
/// when nothing is left of the word.
fn apply_page_markers(word: &mut Word, hide: bool) -> bool {
    if !word.frags.iter().any(|f| f.text.contains('<')) {
        return true;
    }
    let chars: Vec<(char, usize)> =
        word.frags.iter().enumerate().flat_map(|(fi, f)| f.text.chars().map(move |c| (c, fi))).collect();
    let plain: Vec<char> = chars.iter().map(|&(c, _)| c).collect();
    let ranges = page_marker_ranges(&plain);
    if ranges.is_empty() {
        return true;
    }
    let mut frags: Vec<Run> = Vec::new();
    for (i, &(c, fi)) in chars.iter().enumerate() {
        let marker = ranges.iter().any(|&(a, b)| (a..b).contains(&i));
        if marker && hide {
            continue;
        }
        let style = Run { text: String::new(), page_marker: marker, ..word.frags[fi].clone() };
        match frags.last_mut() {
            Some(last) if last.same_style(&style) => last.text.push(c),
            _ => frags.push(Run { text: c.to_string(), ..style }),
        }
    }
    word.width = frags.iter().map(|f| columns(&f.text)).sum();
    word.frags = frags;
    !word.frags.is_empty()
}

fn words(title: &Title, para: &Paragraph, hide_page_markers: bool) -> Vec<Word> {
    let mut out = Vec::new();
    let mut cur = Word::default();
    let (mut pending_space, mut pending_break) = (false, false);

    // A word that disappears entirely (a hidden page marker) hands its leading space and line
    // break on to the next word.
    let mut src = 0;
    let finish = |cur: &mut Word, out: &mut Vec<Word>, pending_space: &mut bool, pending_break: &mut bool, src: &mut usize| {
        if cur.frags.is_empty() {
            return;
        }
        let mut w = std::mem::take(cur);
        w.src = *src;
        *src += 1;
        if apply_page_markers(&mut w, hide_page_markers) {
            out.push(w);
        } else {
            *pending_space |= w.space_before;
            *pending_break |= w.break_before;
        }
    };

    for span in &para.spans {
        let style = style_for(title, span);
        for ch in span.text.chars() {
            match ch {
                '\n' => {
                    finish(&mut cur, &mut out, &mut pending_space, &mut pending_break, &mut src);
                    pending_break = true;
                    pending_space = false;
                }
                ' ' | '\t' => {
                    finish(&mut cur, &mut out, &mut pending_space, &mut pending_break, &mut src);
                    pending_space = true;
                }
                _ => {
                    if cur.frags.is_empty() {
                        cur.space_before = pending_space;
                        cur.break_before = pending_break;
                        pending_space = false;
                        pending_break = false;
                    }
                    // A non-breaking space stays inside the word.
                    let ch = if ch == '\u{A0}' { ' ' } else { ch };
                    match cur.frags.last_mut() {
                        Some(last) if last.same_style(&style) => last.text.push(ch),
                        _ => cur.frags.push(Run { text: ch.to_string(), ..style.clone() }),
                    }
                    cur.width += 1;
                }
            }
        }
    }
    finish(&mut cur, &mut out, &mut pending_space, &mut pending_break, &mut src);
    out
}

/// Wraps paragraphs to `width` columns. Paragraphs are separated by one blank line (table rows
/// are kept together), indents are scaled to columns and centred paragraphs are centred. With
/// `hide_page_markers`, printed-edition page references are left out.
pub fn layout(title: &Title, paragraphs: &[Paragraph], width: usize, hide_page_markers: bool) -> Vec<Line> {
    let width = width.max(10);
    let mut lines: Vec<Line> = Vec::new();
    fn blank_line(lines: &mut Vec<Line>) {
        if lines.last().is_some_and(|l| !l.is_blank()) {
            lines.push(Line::default());
        }
    }

    let mut prev_table = false;
    for (pi, para) in paragraphs.iter().enumerate() {
        let para_words = words(title, para, hide_page_markers);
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

        let start_line = |indent: usize| {
            let mut l = Line::default();
            if indent > 0 {
                l.runs.push(Run::plain(" ".repeat(indent)));
            }
            l
        };

        // Each line with the indent it starts with.
        let mut out: Vec<(Line, usize)> = Vec::new();
        let mut cur = start_line(first);
        let mut cur_width = first;
        let mut indent_now = first;

        for w in para_words {
            if w.break_before {
                out.push((std::mem::replace(&mut cur, start_line(left)), indent_now));
                cur_width = left;
                indent_now = left;
            }
            let mut at_start = cur_width == indent_now;
            let need = usize::from(!at_start && w.space_before) + w.width;
            if !at_start && cur_width + need > width {
                out.push((std::mem::replace(&mut cur, start_line(left)), indent_now));
                cur_width = left;
                indent_now = left;
                at_start = true;
            }
            if !at_start && w.space_before {
                // Only carry link/underline styling across the gap when both sides have it.
                let mut space = Run { text: " ".into(), ..w.frags[0].clone() };
                if !cur.runs.last().is_some_and(|r| r.same_style(&space)) {
                    space = Run::plain(" ");
                }
                cur.push(space);
                cur_width += 1;
            }
            cur.anchor.get_or_insert((pi, w.src));
            // Records where the word's (non-marker) characters land, line by line.
            let mut placed = 0;
            let mut pos: Option<WordPos> = None;
            let mut note = |pos: &mut Option<WordPos>, col: usize, n: usize, marker: bool| {
                if marker || n == 0 {
                    return;
                }
                let p = pos.get_or_insert(WordPos { anchor: (pi, w.src), col: col as u16, offset: placed as u16, len: 0 });
                p.len += n as u16;
                placed += n;
            };
            for f in &w.frags {
                if f.page_marker {
                    // A marker inside a word ("wordA<an_12>wordB") takes up columns but isn't
                    // counted, so the text after it starts a new position, after the marker.
                    cur.words.extend(pos.take());
                }
                // Almost every fragment fits as it is; skip the character copy below for those.
                let len = columns(&f.text);
                if cur_width + len <= width {
                    note(&mut pos, cur_width, len, f.page_marker);
                    cur_width += len;
                    cur.push(f.clone());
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
                        cur.push(Run { text: head, ..f.clone() });
                    }
                    cur.words.extend(pos.take());
                    out.push((std::mem::replace(&mut cur, start_line(left)), indent_now));
                    cur.anchor = Some((pi, w.src));
                    cur_width = left;
                    indent_now = left;
                }
                note(&mut pos, cur_width, rest.len(), f.page_marker);
                cur_width += rest.len();
                cur.push(Run { text: rest.into_iter().collect(), ..f.clone() });
            }
            cur.words.extend(pos.take());
        }
        if cur_width > indent_now || out.is_empty() {
            out.push((cur, indent_now));
        }

        for (mut l, indent) in out {
            if para.align != Align::Left {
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
            lines.push(l);
        }
    }
    while lines.last().is_some_and(Line::is_blank) {
        lines.pop();
    }
    let lead = lines.iter().take_while(|l| l.is_blank()).count();
    lines.drain(..lead);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str) -> Word {
        Word { frags: vec![Run::plain(text)], width: columns(text), ..Word::default() }
    }

    /// (text, is_page_marker) for each fragment.
    fn parts(w: &Word) -> Vec<(&str, bool)> {
        w.frags.iter().map(|f| (f.text.as_str(), f.page_marker)).collect()
    }

    #[test]
    fn glued_markers_are_dimmed_separately() {
        let mut w = word("<nonfict_99>Americans");
        assert!(apply_page_markers(&mut w, false));
        assert_eq!(parts(&w), [("<nonfict_99>", true), ("Americans", false)]);

        let mut w = word("worker—<vor_252>");
        assert!(apply_page_markers(&mut w, false));
        assert_eq!(parts(&w), [("worker—", false), ("<vor_252>", true)]);
    }

    #[test]
    fn hiding_removes_only_the_marker() {
        let mut w = word("<nonfict_99>Americans");
        assert!(apply_page_markers(&mut w, true));
        assert_eq!(parts(&w), [("Americans", false)]);
        assert_eq!(w.width, 9);

        for marker in ["<an_12>", "<vi>", "<nonfict_nonfict_1>", "<>"] {
            let mut w = word(marker);
            assert!(!apply_page_markers(&mut w, true), "{marker} should disappear");
        }
        let mut w = word("rights.<>");
        assert!(apply_page_markers(&mut w, true));
        assert_eq!(parts(&w), [("rights.", false)]);
    }

    fn para(text: &str, align: Align, left_indent: i32) -> Paragraph {
        Paragraph { spans: vec![Span { text: text.into(), font: 0, link: false }], align, left_indent, ..Paragraph::default() }
    }

    fn text_of(l: &Line) -> String {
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
        let parts: Vec<(u16, u16)> = lines.iter().flat_map(|l| &l.words).filter(|w| w.anchor == (0, 0)).map(|w| (w.col, w.offset)).collect();
        assert_eq!(parts, [(2, 0), (2, 28), (2, 56)]);
        assert!(lines.iter().all(|l| l.anchor == Some((0, 0))), "every piece starts at the long word");
    }

    #[test]
    fn centred_lines_drop_the_indent() {
        // Plain text merges with the indent run in front of it; centring must still remove it.
        let lines = layout(&Title::empty(), &[para("Chapter", Align::Center, 720)], 21, false);
        assert_eq!(text_of(&lines[0]), format!("{}Chapter", " ".repeat(7)));
        assert_eq!(lines[0].words[0].col, 7);
    }

    #[test]
    fn word_positions_cover_the_words_on_screen() {
        // Search highlights a match by painting the columns its WordPos entries give, so each
        // must cover exactly that word's characters as drawn, page markers left out.
        let texts = [
            "I was unfair <vi> to the ideals",
            "the <nonfict_99>Americans are worker—<vor_252> rights.<>",
            "wordA<an_12>wordB and x<vi>y<an_3>z then <>",
            "Faith—instinct—<an_12>intuition—revelation—feeling—taste—urge end",
        ];
        for text in texts {
            // The words as search numbers them, page markers removed.
            let visible: Vec<Vec<char>> = text
                .split_whitespace()
                .map(|w| {
                    let chars: Vec<char> = w.chars().collect();
                    let markers = page_marker_ranges(&chars);
                    chars.iter().enumerate().filter(|(i, _)| !markers.iter().any(|&(a, b)| (a..b).contains(i))).map(|(_, &c)| c).collect()
                })
                .collect();
            for (align, hide, width) in [(Align::Left, false, 30), (Align::Center, false, 40), (Align::Left, true, 30), (Align::Left, false, 16)] {
                let lines = layout(&Title::empty(), &[para(text, align, 360)], width, hide);
                let mut covered = vec![0; visible.len()];
                for l in &lines {
                    let screen: Vec<char> = text_of(l).chars().collect();
                    for wp in &l.words {
                        let (col, off, len) = (usize::from(wp.col), usize::from(wp.offset), usize::from(wp.len));
                        let drawn: String = screen.get(col..col + len).unwrap_or_default().iter().collect();
                        let word: String = visible[wp.anchor.1][off..off + len].iter().collect();
                        assert_eq!(drawn, word, "{text:?} at width {width}, hide {hide}: {:?}", text_of(l));
                        covered[wp.anchor.1] += len;
                    }
                }
                let expected: Vec<usize> = visible.iter().map(Vec::len).collect();
                assert_eq!(covered, expected, "{text:?}: every visible character has a position");
            }
        }
    }

    #[test]
    fn other_angle_brackets_are_left_alone() {
        for text in ["a<b", "<not a marker", "x<y-z>", "<a.b>"] {
            let mut w = word(text);
            assert!(apply_page_markers(&mut w, true));
            assert_eq!(parts(&w), [(text, false)], "{text}");
        }
    }
}
