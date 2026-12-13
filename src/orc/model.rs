//! The decoded text of a topic (chapter), as `Title::text` returns it: paragraphs made of runs of
//! text in one font. `record` builds them; layout, search and the reader use them.

/// A run of text in one font. '\n' marks a forced line break.
#[derive(Clone)]
pub struct Span {
    pub text: String,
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

#[derive(Clone, Default)]
pub struct Paragraph {
    pub spans: Vec<Span>,
    pub align: Align,
    /// In the title's units (360 = 1/4 inch).
    pub left_indent: i32,
    /// Extra indent of the first line, may be negative.
    pub first_indent: i32,
    pub space_above: i32,
    /// Table cells joined into one row.
    pub table_row: bool,
}

impl Paragraph {
    /// True if the paragraph has no text but spaces and line breaks.
    pub fn is_blank(&self) -> bool {
        self.spans.iter().all(|s| s.text.bytes().all(|b| b == b' ' || b == b'\n'))
    }
}
