//! Decodes the content of the Objectivism Research CD-ROM's OBJ.aaa: topic titles, paragraph text
//! with formatting, fonts and groups (books). Format notes are from decoding OBJ.aaa (|SYSTEM
//! minor version 27) and cover only what it contains.
//!
//! How a topic's (chapter's) text is stored:
//! 1. |TOPIC is a series of 4 KB blocks, each LZ77-compressed (`lz77`). Decompressed back to
//!    back they form `Title::stream`.
//! 2. The stream holds a linked list of records: a topic header (0x02) starts each topic and is
//!    followed by its paragraphs (0x20) and table rows (0x23).
//! 3. After a 21-byte header, a record holds LinkData1, its paragraph settings and formatting
//!    commands, and LinkData2, its text, in which common phrases are 2-byte references into
//!    |Phrases (`unphrase`).
//! 4. `Decoder` runs LinkData1's commands, taking the next NUL-terminated string of the text
//!    before each, and builds `Paragraph`s of styled `Span`s.

use crate::container::{err, i16_at, i32_at, u16_at, u32_at, DataFile, Error, Result};
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Copy, Default)]
pub struct FontInfo {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// A run of text in one font. '\n' marks a forced line break.
#[derive(Clone)]
pub struct Span {
    pub text: String,
    pub font: u16,
    /// Inside a hotspot (cross-reference).
    pub link: bool,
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
    pub fn is_empty(&self) -> bool {
        self.spans.iter().all(|s| s.text.chars().all(|c| c == ' ' || c == '\n'))
    }
}

pub struct Topic {
    pub number: i32,
    /// May be empty for hidden topics.
    pub title: String,
}

/// A group in OBJ.aaa: the set of topics making up one book.
#[derive(Clone)]
pub struct Group {
    pub name: String,
    /// Inclusive topic-number range.
    pub first: i32,
    pub last: i32,
}

/// A text record (0x20) or table row (0x23). `load_topics` has checked that both ranges are
/// inside `stream`.
struct Record {
    /// LinkData1 after the 21-byte header: paragraph attributes and formatting commands.
    commands: Range<usize>,
    /// LinkData2: the text, phrase-compressed, and its length once expanded.
    text: Range<usize>,
    text_len: usize,
    table: bool,
}

pub struct Title {
    /// |Phrases, which LinkData2 refers to (see `unphrase`). Windows-1252.
    phrases: Vec<Vec<u8>>,
    /// Indexed by the font number in formatting command 0x80.
    fonts: Vec<FontInfo>,
    /// All topic blocks decompressed back to back.
    stream: Vec<u8>,
    topics: Vec<Topic>,
    /// Topic number -> index into `topics`.
    topic_index: HashMap<i32, usize>,
    /// Each topic's text records, parallel to `topics`.
    topic_records: Vec<Vec<Record>>,
    groups: Vec<Group>,
}

/// Windows-1252 to UTF-8.
pub fn cp1252_to_string(bytes: &[u8]) -> String {
    let mut s = String::new();
    push_cp1252(&mut s, bytes);
    s
}

/// Appends Windows-1252 `bytes` to `out` as UTF-8.
fn push_cp1252(out: &mut String, bytes: &[u8]) {
    // 0x80-0x9F differ from Latin-1; 0 marks the five undefined positions.
    const HIGH: [u16; 32] = [
        0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019,
        0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
    ];
    out.extend(bytes.iter().map(|&c| match c {
        0x80..=0x9F => match HIGH[usize::from(c - 0x80)] {
            0 => '\u{FFFD}',
            v => char::from_u32(u32::from(v)).unwrap_or('\u{FFFD}'),
        },
        _ => char::from(c),
    }));
}

/// Zeck LZ77, as used for topic blocks and the phrase table. Flag bytes are read LSB first; a
/// set bit is a 2-byte back-reference (12-bit distance - 1, 4-bit length - 3).
fn lz77(src: &[u8], limit: usize) -> Vec<u8> {
    // Reserve the whole output up front. Every 17 input bytes (a flag byte and eight
    // back-references) expand to at most 144, so a corrupt `limit` can't reserve more than 9x.
    let mut out: Vec<u8> = Vec::with_capacity(limit.min(src.len().saturating_mul(9)));
    let mut i = 0;
    while i < src.len() && out.len() < limit {
        let flags = src[i];
        i += 1;
        for bit in 0..8 {
            if i >= src.len() || out.len() >= limit {
                break;
            }
            if flags & (1 << bit) != 0 {
                if i + 1 >= src.len() {
                    return out;
                }
                let token = u16_at(src, i);
                i += 2;
                let len = usize::from(token >> 12) + 3;
                let dist = usize::from(token & 0xFFF) + 1;
                if dist > out.len() {
                    return out; // corrupt; stop rather than read out of bounds
                }
                for _ in 0..len {
                    out.push(out[out.len() - dist]);
                }
            } else {
                out.push(src[i]);
                i += 1;
            }
        }
    }
    out.truncate(limit);
    out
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

impl Title {
    /// A title with no content: `open` fills one in, and tests lay out paragraphs with it.
    pub(crate) fn empty() -> Title {
        Title {
            phrases: Vec::new(),
            fonts: Vec::new(),
            stream: Vec::new(),
            topics: Vec::new(),
            topic_index: HashMap::new(),
            topic_records: Vec::new(),
            groups: Vec::new(),
        }
    }

    pub fn open(path: &Path) -> Result<Title> {
        let mut file = DataFile::open(path)?;
        let mut t = Title::empty();
        Title::check_system(&mut file)?;
        t.load_phrases(&mut file)?;
        t.load_fonts(&mut file)?;
        t.load_topics(&mut file)?;
        t.load_groups(&mut file)?;
        Ok(t)
    }

    pub fn topic(&self, number: i32) -> Option<&Topic> {
        self.topic_index.get(&number).map(|&i| &self.topics[i])
    }
    pub fn font(&self, index: u16) -> FontInfo {
        self.fonts.get(usize::from(index)).copied().unwrap_or_default()
    }
    /// Looks up `<NAME>.GRP`. Group names are case-insensitive.
    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.name.eq_ignore_ascii_case(name))
    }

    /// OBJ.aaa's |SYSTEM header: magic 0x036C, minor version 27 and flags 4 (topic blocks of
    /// 4 KB, LZ77-compressed).
    fn check_system(file: &mut DataFile) -> Result<()> {
        let sys = file.read("|SYSTEM")?;
        if sys.len() < 12 || u16_at(&sys, 0) != 0x036C || u16_at(&sys, 2) != 27 || u16_at(&sys, 10) != 4 {
            return err("not the Objectivism Research CD-ROM's OBJ.aaa");
        }
        Ok(())
    }

    fn load_phrases(&mut self, file: &mut DataFile) -> Result<()> {
        let ph = file.read("|Phrases")?;
        if ph.len() < 10 {
            return err("bad |Phrases");
        }
        // u16 ?, u16 phrase count, u16 0x0100, u32 size of all phrases expanded, zero padding,
        // then count + 1 u16 offsets (phrase k is offsets k..k+1) and the LZ77-compressed
        // phrases. Offsets count from the start of the table, so the first equals the table's
        // size; that is how the table is found (at byte 40 in OBJ.aaa).
        let count = usize::from(u16_at(&ph, 2));
        let expanded_size = u32_at(&ph, 6) as usize;
        let table_size = (count + 1) * 2;
        let table = (6..ph.len().min(128) - 1).step_by(2).find(|&s| usize::from(u16_at(&ph, s)) == table_size);
        let Some(table) = table.filter(|&t| t + table_size <= ph.len()) else {
            return err("cannot locate phrase table");
        };

        let data = lz77(&ph[table + table_size..], expanded_size);
        let offset = |k: usize| usize::from(u16_at(&ph, table + 2 * k)).wrapping_sub(table_size);
        for k in 0..count {
            let (start, end) = (offset(k), offset(k + 1));
            if end > data.len() || start > end {
                return err("bad phrase offset");
            }
            self.phrases.push(data[start..end].to_vec());
        }
        Ok(())
    }

    fn load_fonts(&mut self, file: &mut DataFile) -> Result<()> {
        // u16 face name count, u16 descriptor count, u16 face names offset, u16 descriptors
        // offset. Each descriptor is 42 bytes: u8 r, g, b (text colour) at 6, i16 weight at 28
        // (600 and up is bold), then u8 flags for italic at 32, underline at 33, strikeout at 34
        // and double underline at 35.
        const DESC_SIZE: usize = 42;
        let f = file.read("|FONT")?;
        if f.len() < 12 {
            return err("bad |FONT");
        }
        let n_desc = usize::from(u16_at(&f, 2));
        let desc_off = usize::from(u16_at(&f, 6));
        if desc_off + n_desc * DESC_SIZE > f.len() {
            return err("bad |FONT");
        }
        self.fonts = (0..n_desc)
            .map(|i| {
                let o = desc_off + i * DESC_SIZE;
                FontInfo {
                    bold: i16_at(&f, o + 28) >= 600,
                    italic: f[o + 32] != 0,
                    underline: f[o + 33] != 0 || f[o + 35] != 0,
                    r: f[o + 6],
                    g: f[o + 7],
                    b: f[o + 8],
                }
            })
            .collect();
        Ok(())
    }

    fn load_topics(&mut self, file: &mut DataFile) -> Result<()> {
        const BLOCK_SIZE: usize = 4096;
        // Records link to each other by position: block * BLOCK_SPAN + offset, where the offset
        // counts the block's 12-byte header. A block decompresses to at most BLOCK_SPAN - 12 bytes.
        const BLOCK_SPAN: usize = 0x4000;
        let topic = file.read("|TOPIC")?;
        // Each block: a 12-byte header, whose i32 at 4 is the block's first record, then
        // LZ77-compressed data. `block_start` is where each block's data begins in `stream`.
        let mut block_start = Vec::new();
        let mut at = 0;
        while at < topic.len() {
            let len = BLOCK_SIZE.min(topic.len() - at);
            if len <= 12 {
                break;
            }
            block_start.push(self.stream.len());
            self.stream.extend(lz77(&topic[at + 12..at + len], BLOCK_SPAN - 12));
            at += BLOCK_SIZE;
        }
        if block_start.is_empty() {
            return err("empty |TOPIC");
        }

        // Turns a record position into an index into `stream`.
        let stream_index = |pos: i32| -> Result<usize> {
            let pos = usize::try_from(pos).map_err(|_| Error("bad topic position".into()))?;
            let (block, off) = (pos / BLOCK_SPAN, pos % BLOCK_SPAN);
            if block >= block_start.len() || off < 12 {
                return err("bad topic position");
            }
            Ok(block_start[block] + off - 12)
        };

        let mut pos = i32_at(&topic, 4); // block 0's first record
        let mut records_left = 10_000_000; // in case a damaged file links records in a loop
        while pos != -1 && records_left > 0 {
            records_left -= 1;
            let at = stream_index(pos)?;
            if at + 21 > self.stream.len() {
                break;
            }
            // Record header (21 bytes): i32 record size, i32 text length once expanded, i32
            // previous record, i32 next record, i32 end of LinkData1 (from the record start),
            // u8 record type. LinkData2 runs from there to the end of the record.
            let r = &self.stream[at..];
            let size = i32_at(r, 0);
            let text_len = i32_at(r, 4);
            let next = i32_at(r, 12);
            let commands_end = i32_at(r, 16);
            let kind = r[20];
            // A topic header (type 2) holds its topic number at LinkData1 + 12.
            let min_commands_end = if kind == 0x02 { 37 } else { 21 };
            if size < 21 || commands_end < min_commands_end || commands_end > size || at + size as usize > self.stream.len() {
                return err("corrupt topic record");
            }
            let (size, commands_end, text_len) = (size as usize, commands_end as usize, text_len.max(0) as usize);

            if kind == 0x02 {
                // Topic header: topic number at LinkData1 + 12, title in LinkData2.
                let number = i32_at(r, 21 + 12);
                let title = self.unphrase(&r[commands_end..size], text_len);
                let len = title.iter().position(|&b| b == 0).unwrap_or(title.len());
                self.topic_index.insert(number, self.topics.len());
                self.topics.push(Topic { number, title: cp1252_to_string(&title[..len]) });
                self.topic_records.push(Vec::new());
            } else if kind == 0x20 || kind == 0x23 {
                if let Some(records) = self.topic_records.last_mut() {
                    records.push(Record {
                        commands: at + 21..at + commands_end,
                        text: at + commands_end..at + size,
                        text_len,
                        table: kind == 0x23,
                    });
                }
            }
            if next != -1 && next <= pos {
                break; // links only move forward
            }
            pos = next;
        }
        Ok(())
    }

    fn load_groups(&mut self, file: &mut DataFile) -> Result<()> {
        let names: Vec<String> =
            file.directory().keys().filter(|n| n.len() > 4 && n[n.len() - 4..].eq_ignore_ascii_case(".GRP")).cloned().collect();
        for name in names {
            let g = file.read(&name)?;
            // u16 magic 0x3333, u16 version, u32 ?, i32 last topic, i32 first topic, u32 count, ...
            if g.len() < 20 || u16_at(&g, 0) != 0x3333 {
                continue;
            }
            self.groups.push(Group { name: name[..name.len() - 4].to_string(), last: i32_at(&g, 8), first: i32_at(&g, 12) });
        }
        Ok(())
    }

    /// Expands phrase references: a byte 0x01..=0x0F and the byte after it form
    /// n = (first - 1) * 256 + second, meaning phrase n / 2, plus a space if n is odd. Other bytes
    /// are literal. Text already `expanded_len` long has no references.
    fn unphrase(&self, src: &[u8], expanded_len: usize) -> Vec<u8> {
        if expanded_len <= src.len() || self.phrases.is_empty() {
            return src[..expanded_len.min(src.len())].to_vec();
        }
        let mut out = Vec::with_capacity(expanded_len);
        let mut i = 0;
        while i < src.len() {
            let b = src[i];
            if (1..0x10).contains(&b) && i + 1 < src.len() {
                i += 1;
                let n = (usize::from(b) - 1) * 256 + usize::from(src[i]);
                if let Some(phrase) = self.phrases.get(n / 2) {
                    out.extend_from_slice(phrase);
                }
                if n % 2 == 1 {
                    out.push(b' ');
                }
            } else {
                out.push(b);
            }
            i += 1;
        }
        out
    }

    /// Decodes the paragraphs of one topic.
    pub fn text(&self, topic_number: i32) -> Vec<Paragraph> {
        let mut out = Vec::new();
        if let Some(&i) = self.topic_index.get(&topic_number) {
            for rec in &self.topic_records[i] {
                self.decode_record(rec, &mut out);
            }
        }
        out
    }

    /// Decodes a text record (0x20) or table row (0x23) into `out`.
    fn decode_record(&self, rec: &Record, out: &mut Vec<Paragraph>) {
        let text = self.unphrase(&self.stream[rec.text.clone()], rec.text_len);
        let table = rec.table;
        let para = Paragraph { table_row: table, ..Paragraph::default() };
        let mut d = Decoder { text: &text, text_pos: 0, para, font: 0, link: false, table, out };
        let mut c = Cursor { data: &self.stream[rec.commands.clone()], pos: 0 };
        if d.decode(&mut c).is_err() {
            // Keep whatever was decoded, plus any remaining text, rather than losing the paragraph.
            while d.text_pos < text.len() {
                let s = d.next_string();
                d.append(s);
                d.push(" ");
            }
            if !d.para.is_empty() {
                d.out.push(d.para.clone());
            }
        }
    }
}

/// Builds paragraphs from one record: LinkData1's formatting commands, with the next
/// NUL-terminated string of LinkData2 added before each command.
struct Decoder<'a> {
    /// LinkData2, phrases expanded. Windows-1252.
    text: &'a [u8],
    /// Start of the next string in `text`.
    text_pos: usize,
    /// The paragraph being built.
    para: Paragraph,
    /// Current font and hotspot state, applied to text as it is added.
    font: u16,
    link: bool,
    table: bool,
    out: &'a mut Vec<Paragraph>,
}

impl<'a> Decoder<'a> {
    /// The next NUL-terminated string of the record's text.
    fn next_string(&mut self) -> &'a [u8] {
        let text = self.text;
        let start = self.text_pos.min(text.len());
        let end = text[start..].iter().position(|&b| b == 0).map_or(text.len(), |i| start + i);
        self.text_pos = end + 1;
        &text[start..end]
    }

    /// Adds Windows-1252 text in the current font.
    fn append(&mut self, raw: &[u8]) {
        if !raw.is_empty() {
            push_cp1252(self.span_text(), raw);
        }
    }

    fn push(&mut self, s: &str) {
        self.span_text().push_str(s);
    }

    /// The text of the last span, after starting a new one if the font or link has changed.
    fn span_text(&mut self) -> &mut String {
        let (font, link) = (self.font, self.link);
        if !self.para.spans.last().is_some_and(|s| s.font == font && s.link == link) {
            self.para.spans.push(Span { text: String::new(), font, link });
        }
        &mut self.para.spans.last_mut().expect("a span was just added").text
    }

    /// Runs commands up to and including 0xFF, the end of a paragraph's or table cell's list.
    fn run_command_list(&mut self, c: &mut Cursor) -> Result<()> {
        loop {
            let s = self.next_string();
            self.append(s);
            match c.u8()? {
                0xFF => return Ok(()),
                0x80 => self.font = c.u16()?, // font change: index into |FONT's descriptors
                0x81 => self.push("\n"),      // line break
                0x82 => {
                    // end of paragraph
                    if self.table {
                        self.push(" ");
                    } else {
                        self.out.push(self.para.clone());
                        self.para.spans.clear();
                    }
                }
                0x83 => self.push("    "), // tab
                0x89 => self.link = false, // end of hotspot
                0x8C => self.push("-"),    // non-breaking hyphen
                0xE3 => {
                    c.skip(4)?; // start of hotspot (cross-reference); skip its jump target
                    self.link = true;
                }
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
            if !self.para.is_empty() {
                self.out.push(self.para.clone());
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
        let mut first_cell = Paragraph::default();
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
                self.end_row(&first_cell);
            }
            let row_start = self.para.spans.is_empty();
            if col != prev_col && !self.para.is_empty() {
                self.push("\u{A0}\u{A0}\u{A0}"); // non-breaking, so the gap survives wrapping
            }
            read_paragraph_info(c, &mut self.para)?;
            if row_start {
                first_cell = self.para.clone();
            }
            self.run_command_list(c)?;
            prev_col = col;
        }
        self.end_row(&first_cell);
        Ok(())
    }

    fn end_row(&mut self, first_cell: &Paragraph) {
        self.para.align = Align::Left;
        self.para.left_indent = first_cell.left_indent;
        self.para.first_indent = first_cell.first_indent;
        self.para.table_row = true;
        self.out.push(self.para.clone());
        self.para.spans.clear();
    }
}
