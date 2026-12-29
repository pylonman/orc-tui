//! Decodes one text record of OBJ.aaa's |TOPIC (see `title`) into paragraphs: a paragraph
//! (record type 0x20) or a table row (0x23).
//!
//! LinkData1 holds a packed topic size and text length, then for a paragraph its settings
//! (`read_paragraph_info`) and a list of formatting commands, or for a table row the column
//! layout and settings and a command list for each cell. LinkData2, the text, is a series of
//! NUL-terminated strings, and the next one is added before each command.

use super::container::{err, u16_at, u32_at, Result};
use super::model::{Align, Chapter, Paragraph, Span};
use super::phrases::Text;

/// Decodes a record's LinkData1 (`commands`) and LinkData2 (`text`) into `out`, whose text is in `buf`
/// meanwhile.
///
/// With `mark`, a character of the expanded text, also returns where it lands: (index of its paragraph in
/// `out`, character in that paragraph).
pub(super) fn decode(
    commands: &[u8],
    text: Text,
    table: bool,
    out: &mut Chapter,
    buf: &mut Vec<u8>,
    mark: Option<usize>,
) -> Option<(usize, usize)> {
    let para = Paragraph { table_row: table, ..Paragraph::default() };
    let (text_start, first_span) = (buf.len(), out.spans.len());
    let mut d = Decoder { text, para, text_start, first_span, font: 0, link: None, table, out, buf, mark, marked: None };
    let mut c = Cursor { data: commands, pos: 0 };
    if d.decode(&mut c).is_err() {
        // Keep whatever was decoded, plus any remaining text, rather than losing the paragraph.
        while !d.text.at_end() {
            d.next_string();
            d.push(" ");
        }
        if !d.is_blank() {
            d.finish_paragraph();
        }
    }
    // Blank text after the last paragraph isn't one of its own.
    d.buf.truncate(d.text_start);
    d.out.spans.truncate(d.first_span);
    d.marked
}

/// Reads LinkData1. Its packed integers take 1 or 2 bytes (or 2 or 4): the first byte's low
/// bit picks the longer form, the value is the rest shifted right by one, and the signed ones
/// are biased by half their range.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Cursor<'_> {
    fn need(&self, n: usize) -> Result<()> {
        if self.data.len() - self.pos < n {
            return err("truncated topic record");
        }
        Ok(())
    }
    fn u8(&mut self) -> Result<u8> {
        self.need(1)?;
        self.pos += 1;
        Ok(self.data[self.pos - 1])
    }
    fn u16(&mut self) -> Result<u16> {
        self.need(2)?;
        self.pos += 2;
        Ok(u16_at(self.data, self.pos - 2))
    }
    fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32> {
        self.need(4)?;
        self.pos += 4;
        Ok(u32_at(self.data, self.pos - 4))
    }
    fn skip(&mut self, n: usize) -> Result<()> {
        self.need(n)?;
        self.pos += n;
        Ok(())
    }
    /// Whether the next packed integer takes its longer form.
    fn long_form(&self) -> Result<bool> {
        self.need(1)?;
        Ok(self.data[self.pos] & 1 != 0)
    }
    /// 2 or 4 bytes.
    fn packed_i32(&mut self) -> Result<i32> {
        if self.long_form()? {
            Ok((self.u32()? >> 1) as i32 - 0x4000_0000)
        } else {
            Ok(i32::from(self.u16()? >> 1) - 0x4000)
        }
    }
    /// 1 or 2 bytes.
    fn packed_u16(&mut self) -> Result<u16> {
        if self.long_form()? {
            Ok(self.u16()? >> 1)
        } else {
            Ok(u16::from(self.u8()? >> 1))
        }
    }
    /// 1 or 2 bytes.
    fn packed_i16(&mut self) -> Result<i16> {
        if self.long_form()? {
            Ok((self.u16()? >> 1) as i16 - 0x4000)
        } else {
            Ok(i16::from(self.u8()? >> 1) - 0x40)
        }
    }
}

/// Paragraph settings, which precede the formatting commands: u8 ?, u8 ?, u16 id, u16 flags,
/// then one value for each flag set, in bit order. OBJ.aaa uses only the flags in 0x0E77.
fn read_paragraph_info(c: &mut Cursor, para: &mut Paragraph) -> Result<()> {
    c.u8()?;
    c.u8()?;
    c.u16()?; // id
    let bits = c.u16()?;
    if bits & 0x0001 != 0 {
        c.packed_i32()?; // unknown
    }
    if bits & 0x0002 != 0 {
        para.space_above = c.packed_i16()?.into();
    }
    if bits & 0x0004 != 0 {
        c.packed_i16()?; // space below
    }
    if bits & 0x0008 != 0 {
        c.packed_i16()?; // line spacing
    }
    if bits & 0x0010 != 0 {
        para.left_indent = c.packed_i16()?.into();
    }
    if bits & 0x0020 != 0 {
        c.packed_i16()?; // right indent
    }
    if bits & 0x0040 != 0 {
        para.first_indent = c.packed_i16()?.into();
    }
    if bits & 0x0100 != 0 {
        c.skip(3)?; // border: flags byte + width
    }
    if bits & 0x0200 != 0 {
        // Tab stops: a count, then each stop's position, followed by its type if bit 0x4000
        // of the position is set.
        let n = c.packed_i16()?;
        for _ in 0..n {
            if c.packed_u16()? & 0x4000 != 0 {
                c.packed_u16()?;
            }
        }
    }
    para.align = if bits & 0x0800 != 0 {
        Align::Center
    } else if bits & 0x0400 != 0 {
        Align::Right
    } else {
        Align::Left
    };
    Ok(())
}

/// Builds paragraphs from one record: LinkData1's formatting commands, with the next
/// NUL-terminated string of LinkData2 added before each command.
struct Decoder<'a> {
    /// LinkData2.
    text: Text<'a>,
    /// The settings of the paragraph being built. Its text is already in `buf`, from `text_start` on,
    /// and its spans in `out`, from `first_span` on.
    para: Paragraph,
    text_start: usize,
    first_span: usize,
    /// Current font and hotspot (link target) state, applied to text as it is added.
    font: u16,
    link: Option<u32>,
    table: bool,
    out: &'a mut Chapter,
    buf: &'a mut Vec<u8>,
    /// A character to find, counted from the start of the next string, and once its string is reached,
    /// where it lands: (index in `out` of the paragraph being built, character in that paragraph).
    mark: Option<usize>,
    marked: Option<(usize, usize)>,
}

impl Decoder<'_> {
    /// Adds the next string of the record's text, in the current font.
    fn next_string(&mut self) {
        let start = self.buf.len();
        self.text.next_string(self.buf);
        if let Some(mark) = self.mark {
            let count = |from: usize| self.buf[from..].iter().filter(|&&b| b & 0xC0 != 0x80).count();
            let len = count(start);
            if mark <= len {
                self.marked = Some((self.out.paragraphs.len(), count(self.text_start) - len + mark));
                self.mark = None;
            } else {
                self.mark = Some(mark - len - 1);
            }
        }
        if self.buf.len() > start {
            self.extend_span(start);
        }
    }

    /// Adds text in the current font.
    fn push(&mut self, s: &str) {
        let start = self.buf.len();
        self.buf.extend_from_slice(s.as_bytes());
        self.extend_span(start);
    }

    /// Adds the text from `start` on to the last span, or to a new one if the font or link has changed.
    fn extend_span(&mut self, start: usize) {
        let (start, end) = (start as u32, self.buf.len() as u32);
        let (font, link) = (self.font, self.link);
        match self.out.spans[self.first_span..].last_mut() {
            Some(last) if last.font == font && last.link == link => last.end = end,
            _ => self.out.spans.push(Span { start, end, font, link }),
        }
    }

    /// True if the paragraph being built has no text but spaces and line breaks.
    fn is_blank(&self) -> bool {
        self.buf[self.text_start..].iter().all(|&b| b == b' ' || b == b'\n')
    }

    /// Ends the paragraph being built, leaving its settings for the next one.
    fn finish_paragraph(&mut self) {
        let spans = self.first_span as u32..self.out.spans.len() as u32;
        self.out.paragraphs.push(Paragraph { spans, ..self.para });
        (self.text_start, self.first_span) = (self.buf.len(), self.out.spans.len());
    }

    /// Runs commands up to and including 0xFF, the end of a paragraph's or table cell's list.
    fn run_command_list(&mut self, c: &mut Cursor) -> Result<()> {
        loop {
            self.next_string();
            match c.u8()? {
                0xFF => return Ok(()),
                0x80 => self.font = c.u16()?, // font change: index into |FONT's descriptors
                0x81 => self.push("\n"),      // line break
                0x82 => {
                    // end of paragraph
                    if self.table {
                        self.push(" ");
                    } else {
                        self.finish_paragraph();
                    }
                }
                0x83 => self.push("    "), // tab
                0x89 => self.link = None,  // end of hotspot
                0x8C => {
                    // An optional hyphen: where a word may be split if it's at the end of a line. The
                    // text before it already ends with the "-", which should show only if the word is
                    // split there. Lines here break only at spaces, so leave the "-" out: "ac-" 0x8C
                    // "complice" reads "accomplice". (Found by Quin Gillespie's libhlp:
                    // github.com/accessware/libhlp.)
                    if let Some(last) = self.out.spans[self.first_span..].last_mut() {
                        if last.start < last.end && self.buf.ends_with(b"-") {
                            self.buf.pop();
                            last.end -= 1;
                        }
                    }
                }
                0xE3 => self.link = Some(c.u32()?), // start of hotspot (cross-reference) and its target
                _ => return err("unknown formatting command"),
            }
        }
    }

    /// Decodes the record: LinkData1 is a packed topic size and text length, then for a
    /// paragraph its settings and command list, or for a table row the column layout and a
    /// settings and command list per cell.
    fn decode(&mut self, c: &mut Cursor) -> Result<()> {
        c.packed_i32()?; // topic size
        c.packed_u16()?; // text length
        if !self.table {
            read_paragraph_info(c, &mut self.para)?;
            self.run_command_list(c)?;
            if !self.is_blank() {
                self.finish_paragraph();
            }
            return Ok(());
        }

        let cols = c.u8()?;
        let kind = c.u8()?;
        if kind == 0 || kind == 2 {
            c.skip(2)?; // minimum table width
        }
        c.skip(usize::from(cols) * 4)?; // gap and width per column

        // Each row becomes one paragraph. The row takes its first cell's indent; per-cell
        // alignment (e.g. a right-aligned page-number column) doesn't apply to a joined line.
        let mut first_cell_indents = (0, 0);
        let mut prev_col: i32 = -1;
        loop {
            let col = i32::from(c.i16()?);
            if col == -1 {
                break;
            }
            c.skip(3)?; // unknown short + byte

            // A repeated column number is another paragraph in the same cell; a lower one
            // starts a new row.
            if col < prev_col {
                self.end_row(first_cell_indents);
            }
            let row_start = self.out.spans.len() == self.first_span;
            if col != prev_col && !self.is_blank() {
                self.push("\u{A0}\u{A0}\u{A0}"); // non-breaking, so the gap survives wrapping
            }
            read_paragraph_info(c, &mut self.para)?;
            if row_start {
                first_cell_indents = (self.para.left_indent, self.para.first_indent);
            }
            self.run_command_list(c)?;
            prev_col = col;
        }
        self.end_row(first_cell_indents);
        Ok(())
    }

    /// Ends a table row, indented like its first cell: (left, first-line) indents.
    fn end_row(&mut self, (left_indent, first_indent): (i32, i32)) {
        self.para.align = Align::Left;
        self.para.left_indent = left_indent;
        self.para.first_indent = first_indent;
        self.para.table_row = true;
        self.finish_paragraph();
    }
}

#[cfg(test)]
mod tests {
    use super::super::phrases::Phrases;
    use super::*;

    /// `decode`, with the text given as UTF-8 and nothing in it a phrase reference.
    fn decode(commands: &[u8], text: &str, table: bool, out: &mut Chapter, mark: Option<usize>) -> Option<(usize, usize)> {
        let byte = |c| match c {
            '\u{201C}' => 0x93,
            '\u{201D}' => 0x94,
            '\u{2014}' => 0x97,
            c => u8::try_from(c).expect("Latin-1"),
        };
        let src: Vec<u8> = text.chars().map(byte).collect();
        let mut buf = std::mem::take(&mut out.text).into_bytes();
        let marked = super::decode(commands, Text::new(&src, src.len(), &Phrases::default()), table, out, &mut buf, mark);
        out.text = String::from_utf8(buf).expect("UTF-8");
        marked
    }

    /// A record whose text is split by an optional hyphen (0x8C), as in "ac-" 0x8C "complice".
    #[test]
    fn optional_hyphen_is_left_out() {
        let commands = [
            0x00, 0x80, // topic size 0
            0x00, // text length 0
            0, 0, 0, 0, 0, 0,    // paragraph settings: none
            0x8C, // optional hyphen
            0xFF, // end of the command list
        ];
        let mut out = Chapter::default();
        decode(&commands, "ac-\0complice, self-made\0", false, &mut out, None);
        assert_eq!(text_of(&out), ["accomplice, self-made"]);

        // Only a hyphen is dropped, not whatever comes before it.
        out = Chapter::default();
        decode(&commands, "ac\0complice\0", false, &mut out, None);
        assert_eq!(text_of(&out), ["accomplice"]);

        // The same with a change to font 3 right after the hyphen.
        let commands = [0x00, 0x80, 0x00, 0, 0, 0, 0, 0, 0, 0x8C, 0x80, 0x03, 0x00, 0xFF];
        out = Chapter::default();
        decode(&commands, "ac-\0\0complice\0", false, &mut out, None);
        let spans: Vec<_> = out.spans.iter().map(|s| (out.span_text(s), s.font)).collect();
        assert_eq!(spans, [("ac", 0), ("complice", 3)]);

        // At the start of a paragraph it leaves the hyphen at the end of the one before alone.
        let commands = [0x00, 0x80, 0x00, 0, 0, 0, 0, 0, 0, 0x82, 0x8C, 0xFF];
        out = Chapter::default();
        decode(&commands, "self-\0\0made\0", false, &mut out, None);
        assert_eq!(text_of(&out), ["self-", "made"]);
    }

    fn text_of(out: &Chapter) -> Vec<&str> {
        out.paragraphs.iter().map(|p| out.paragraph_text(p)).collect()
    }

    /// Paragraph settings, a font change, a hotspot and its end, and two paragraphs.
    #[test]
    fn a_paragraph_record_decodes() {
        let commands = [
            0x00, 0x80, // topic size 0
            0x00, // text length 0
            0, 0, 0, 0, // two unknown bytes and the id
            0x12, 0x08, // flags: space above (0x02), left indent (0x10), centered (0x0800)
            0x8C, // space above: 0x8C >> 1 - 0x40 = 6
            0x94, // left indent: 0x94 >> 1 - 0x40 = 10
            0x80, 0x03, 0x00, // font 3
            0xE3, 0x2A, 0x00, 0x00, 0x00, // hotspot to 42
            0x89, // its end
            0x82, // end of paragraph
            0xFF,
        ];
        let mut out = Chapter::default();
        // Each command comes after the next string: an empty one before the hotspot starts.
        decode(&commands, "Who is \0\0John Galt\0?\0Next\0", false, &mut out, None);
        assert_eq!(text_of(&out), ["Who is John Galt?", "Next"]);
        let p = &out.paragraphs[0];
        assert!(matches!(p.align, Align::Center));
        assert_eq!((p.left_indent, p.space_above), (10, 6));
        let spans: Vec<_> = out.spans(p).iter().map(|s| (out.span_text(s), s.font, s.link)).collect();
        assert_eq!(spans, [("Who is ", 0, None), ("John Galt", 3, Some(42)), ("?", 3, None)]);
    }

    /// A table row of two cells becomes one paragraph, its cells kept apart by non-breaking spaces.
    #[test]
    fn a_table_row_decodes() {
        let cell = |col: u8| [col, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF];
        let mut commands = vec![
            0x00, 0x80, 0x00, // topic size, text length
            2, 1, // two columns, kind 1 (no minimum width)
            0, 0, 0, 0, 0, 0, 0, 0, // gap and width of each column
        ];
        commands.extend(cell(0));
        commands.extend(cell(1));
        commands.extend([0xFF, 0xFF]); // column -1: the end
        let mut out = Chapter::default();
        decode(&commands, "Part One\x009\0", true, &mut out, None);
        assert_eq!(text_of(&out), ["Part One\u{A0}\u{A0}\u{A0}9"]);
        assert!(out.paragraphs[0].table_row);

        // The row is indented as its first cell is: 10 here, where the second has 20.
        let cell = |col: u8, indent: u8| [col, 0x00, 0, 0, 0, 0, 0, 0, 0, 0x10, 0, indent, 0xFF];
        commands.truncate(13);
        commands.extend(cell(0, 0x94));
        commands.extend(cell(1, 0xA8));
        commands.extend([0xFF, 0xFF]);
        out = Chapter::default();
        decode(&commands, "Part One\x009\0", true, &mut out, None);
        assert_eq!(out.paragraphs[0].left_indent, 10);
    }

    /// A record cut short keeps what was decoded and the rest of its text.
    #[test]
    fn a_damaged_record_keeps_its_text() {
        let mut out = Chapter::default();
        // An unknown command after the first string.
        decode(&[0x00, 0x80, 0x00, 0, 0, 0, 0, 0, 0, 0x99], "one\0two\0", false, &mut out, None);
        assert_eq!(text_of(&out), ["onetwo "]);
        // No commands at all.
        out = Chapter::default();
        decode(&[], "text\0", false, &mut out, None);
        assert_eq!(text_of(&out), ["text "]);
        // Neither commands nor text: nothing.
        out = Chapter::default();
        decode(&[], "", false, &mut out, None);
        assert!(out.paragraphs.is_empty());
    }

    /// Records share the chapter's text: each paragraph gets its own part, and blank text after a
    /// record's last paragraph goes to none.
    #[test]
    fn records_follow_on_in_one_text() {
        let commands = [0x00, 0x80, 0x00, 0, 0, 0, 0, 0, 0, 0x82, 0x81, 0xFF]; // a paragraph, then a line break
        let mut out = Chapter::default();
        decode(&commands, "one\0 \0", false, &mut out, None);
        decode(&commands, "two\0\0three\0", false, &mut out, None);
        assert_eq!(text_of(&out), ["one", "two", "\nthree"]);
        assert_eq!((out.text.as_str(), out.spans.len()), (" onetwo\nthree", 3));
        // Emptied for the next chapter, it keeps only the space lines may show.
        out.clear();
        assert_eq!((out.text.as_str(), out.spans.len(), out.paragraphs.len()), (" ", 0, 0));
    }

    /// `mark` finds where a character of the text lands.
    #[test]
    fn a_marked_character_is_found() {
        let commands = [0x00, 0x80, 0x00, 0, 0, 0, 0, 0, 0, 0x82, 0xFF];
        let mut out = Chapter::default();
        // Character 5 is the "w" of "two", the second character of the second paragraph.
        assert_eq!(decode(&commands, "one\0two\0", false, &mut out, Some(5)), Some((1, 1)));
        // So is it when the characters before it take more than a byte each.
        out = Chapter::default();
        assert_eq!(decode(&commands, "“é”\0—wo\0", false, &mut out, Some(5)), Some((1, 1)));
    }
}
