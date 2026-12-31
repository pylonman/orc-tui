//! The decoded text of a topic (chapter), as `Title::text` returns it: paragraphs made of runs of
//! text in one font. `record` builds them; layout, search and the reader use them.

use std::ops::Range;

/// A chapter's text, in one string. Its paragraphs, their spans and the lines it's laid out into only
/// say which part of it is theirs: a long chapter has thousands of each, and a string for every one
/// would take more time and memory.
pub struct Chapter {
    /// `SPACE`, then every paragraph's text, one after another with nothing between. '\n' marks a
    /// forced line break.
    pub text: String,
    /// Every paragraph's spans, in the order of their text.
    pub(super) spans: Vec<Span>,
    pub paragraphs: Vec<Paragraph>,
}

/// Where a chapter's text has a space that's no paragraph's, for lines to show in place of what the
/// paragraph has there: a tab, several spaces or a non-breaking space.
pub const SPACE: Range<u32> = 0..1;

impl Default for Chapter {
    fn default() -> Chapter {
        Chapter { text: " ".into(), spans: Vec::new(), paragraphs: Vec::new() }
    }
}

impl Chapter {
    /// Empties it, keeping the memory for the next chapter.
    pub(super) fn clear(&mut self) {
        self.text.truncate(SPACE.end as usize);
        self.spans.clear();
        self.paragraphs.clear();
    }

    pub fn spans(&self, para: &Paragraph) -> &[Span] {
        &self.spans[para.spans.start as usize..para.spans.end as usize]
    }

    pub fn paragraph_text(&self, para: &Paragraph) -> &str {
        let spans = self.spans(para);
        match (spans.first(), spans.last()) {
            (Some(first), Some(last)) => &self.text[first.start as usize..last.end as usize],
            _ => "",
        }
    }

    #[cfg(test)]
    pub fn span_text(&self, span: &Span) -> &str {
        &self.text[span.start as usize..span.end as usize]
    }

    /// Adds a paragraph of these spans, each its text and link.
    #[cfg(test)]
    pub fn add(&mut self, para: Paragraph, spans: &[(&str, Option<u32>)]) {
        let first = self.spans.len() as u32;
        for &(text, link) in spans {
            let start = self.text.len() as u32;
            self.text.push_str(text);
            self.spans.push(Span { start, end: self.text.len() as u32, font: 0, link });
        }
        self.paragraphs.push(Paragraph { spans: first..self.spans.len() as u32, ..para });
    }
}

/// A run of text in one font.
pub struct Span {
    /// Where its text is in the chapter's. A chapter is far too short to need more than a u32.
    pub start: u32,
    pub end: u32,
    pub font: u16,
    /// Inside a hotspot (cross-reference): its target, which `Title::link_target` looks up.
    pub link: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Default)]
pub struct Paragraph {
    /// Which of the chapter's spans are its own.
    pub spans: Range<u32>,
    pub align: Align,
    /// In the title's units (360 = 1/4 inch).
    pub left_indent: i32,
    /// Extra indent of the first line, may be negative.
    pub first_indent: i32,
    pub space_above: i32,
    /// Table cells joined into one row.
    pub table_row: bool,
}
