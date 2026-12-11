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
//! 4. `record::decode` runs LinkData1's commands, taking the next NUL-terminated string of the
//!    text before each, and builds `Paragraph`s of styled `Span`s.
//!
//! Links (the page numbers of the books' indexes and contents pages) carry a target, which
//! |CONTEXT maps to a text offset: block number << 15, plus the count of text bytes from the start
//! of the first paragraph or table row that starts in that block. Topic headers' text isn't
//! counted. `link_target` turns one into a paragraph and character.

use super::container::{err, i16_at, i32_at, u16_at, u32_at, DataFile, Error, Result};
use super::record;
use std::collections::{BTreeMap, HashMap};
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

pub struct Topic {
    pub number: i32,
    /// May be empty for hidden topics.
    pub title: String,
}

/// Where a link leads: a topic, a paragraph of its `text` and a character in that paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkTarget {
    pub topic: i32,
    pub paragraph: usize,
    pub offset: usize,
}

/// A group in OBJ.aaa: the set of topics making up one book.
#[derive(Clone)]
pub struct Group {
    pub name: String,
    /// Inclusive topic-number range.
    pub first: i32,
    pub last: i32,
}

/// Where a text record's text starts, in the text offsets that |CONTEXT's links lead to.
struct TextOffset {
    /// See the module notes.
    offset: u32,
    /// The record: indexes into `Title::topic_records` and that topic's records.
    topic: u32,
    record: u32,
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
    /// |Phrases, which LinkData2 refers to (see `unphrase`), back to back. Windows-1252.
    phrases: Vec<u8>,
    /// Where each phrase starts in `phrases`, and where the last ends: phrase k is
    /// `phrase_offsets[k]..phrase_offsets[k + 1]`.
    phrase_offsets: Vec<u16>,
    /// The longest phrase's length.
    longest_phrase: usize,
    /// Indexed by the font number in formatting command 0x80.
    fonts: Vec<FontInfo>,
    /// All topic blocks decompressed back to back.
    stream: Vec<u8>,
    topics: Vec<Topic>,
    /// Topic number -> index into `topics`.
    topic_index: HashMap<i32, usize>,
    /// Each topic's text records, parallel to `topics`.
    topic_records: Vec<Vec<Record>>,
    /// Where each text record starts, in stream order.
    text_offsets: Vec<TextOffset>,
    /// |CONTEXT: link target -> text offset.
    links: BTreeMap<u32, u32>,
    groups: Vec<Group>,
}

/// `unphrase` copies phrases this long or shorter (all but 29 of the CD's 1,791) as this many bytes.
const PHRASE_COPY: usize = 16;

/// Windows-1252 to UTF-8.
pub fn cp1252_to_string(bytes: &[u8]) -> String {
    let mut s = String::new();
    push_cp1252(&mut s, bytes);
    s
}

/// Appends Windows-1252 `bytes` to `out` as UTF-8.
pub(super) fn push_cp1252(out: &mut String, bytes: &[u8]) {
    // 0x80-0x9F differ from Latin-1; 0 marks the five undefined positions.
    const HIGH: [u16; 32] = [
        0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, 0, 0x2018, 0x2019,
        0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
    ];
    // Text is mostly ASCII, which is the same in UTF-8: copy each run of it at once, and the whole
    // text if it is all ASCII, as it usually is.
    if bytes.is_ascii() {
        out.push_str(std::str::from_utf8(bytes).unwrap_or_default());
        return;
    }
    out.reserve(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        i += bytes[i..].iter().position(|&b| b >= 0x80).unwrap_or(bytes.len() - i);
        if i > start {
            out.push_str(std::str::from_utf8(&bytes[start..i]).unwrap_or_default());
        }
        if let Some(&c) = bytes.get(i) {
            i += 1;
            out.push(match c {
                0x80..=0x9F => match HIGH[usize::from(c - 0x80)] {
                    0 => '\u{FFFD}',
                    v => char::from_u32(u32::from(v)).unwrap_or('\u{FFFD}'),
                },
                _ => char::from(c),
            });
        }
    }
}

/// Zeck LZ77, as used for topic blocks and the phrase table. Flag bytes are read LSB first; a
/// set bit is a 2-byte back-reference (12-bit distance - 1, 4-bit length - 3).
fn lz77(src: &[u8], limit: usize) -> Vec<u8> {
    // Every 17 input bytes (a flag byte and eight back-references) expand to at most 144, so a
    // corrupt `limit` can't ask for more than 9x.
    let mut out = vec![0; limit.min(src.len().saturating_mul(9))];
    let n = lz77_into(src, &mut out);
    out.truncate(n);
    out
}

/// `lz77` into `out`, up to its length: returns how many bytes were written. Writing by index
/// into a buffer sized up front made opening the title about 10% faster than pushing bytes, and
/// copying each back-reference as a fixed MAX_MATCH bytes, rather than calling memcpy for 3 to 18
/// bytes, about 40% faster again.
fn lz77_into(src: &[u8], out: &mut [u8]) -> usize {
    /// The longest back-reference: a 4-bit length, plus 3.
    const MAX_MATCH: usize = 18;
    let limit = out.len();
    let (mut pos, mut i) = (0, 0);
    while i < src.len() && pos < limit {
        let flags = src[i];
        i += 1;
        for bit in 0..8 {
            if i >= src.len() || pos >= limit {
                break;
            }
            if flags & (1 << bit) != 0 {
                if i + 1 >= src.len() {
                    return pos;
                }
                let token = u16_at(src, i);
                i += 2;
                let len = (usize::from(token >> 12) + 3).min(limit - pos);
                let dist = usize::from(token & 0xFFF) + 1;
                if dist > pos {
                    return pos; // corrupt; stop rather than read out of bounds
                }
                if dist >= len && pos + MAX_MATCH <= limit {
                    // A fixed MAX_MATCH bytes: a couple of moves rather than a call to memcpy.
                    // What's copied past `len` is overwritten by the output that follows, or is
                    // past the end of it.
                    let from = pos - dist;
                    let chunk: [u8; MAX_MATCH] = out[from..from + MAX_MATCH].try_into().expect("MAX_MATCH bytes");
                    out[pos..pos + MAX_MATCH].copy_from_slice(&chunk);
                    pos += len;
                } else if dist >= len {
                    let (before, after) = out.split_at_mut(pos);
                    after[..len].copy_from_slice(&before[pos - dist..pos - dist + len]);
                    pos += len;
                } else {
                    for _ in 0..len {
                        out[pos] = out[pos - dist];
                        pos += 1;
                    }
                }
            } else {
                out[pos] = src[i];
                pos += 1;
                i += 1;
            }
        }
    }
    pos
}

impl Title {
    /// A title with no content: `open` fills one in, and tests lay out paragraphs with it.
    pub(crate) fn empty() -> Title {
        Title {
            phrases: Vec::new(),
            phrase_offsets: Vec::new(),
            longest_phrase: 0,
            fonts: Vec::new(),
            stream: Vec::new(),
            topics: Vec::new(),
            topic_index: HashMap::new(),
            topic_records: Vec::new(),
            text_offsets: Vec::new(),
            links: BTreeMap::new(),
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
        t.load_links(&mut file)?;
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
        let table = (10..ph.len().min(128) - 1).step_by(2).find(|&s| usize::from(u16_at(&ph, s)) == table_size);
        let Some(table) = table.filter(|&t| t + table_size <= ph.len()) else {
            return err("cannot locate phrase table");
        };

        self.phrases = lz77(&ph[table + table_size..], expanded_size);
        let offset = |k: usize| u16_at(&ph, table + 2 * k).wrapping_sub(table_size as u16);
        self.phrase_offsets = (0..=count).map(offset).collect();
        for w in self.phrase_offsets.windows(2) {
            let (start, end) = (usize::from(w[0]), usize::from(w[1]));
            if end > self.phrases.len() || start > end {
                return err("bad phrase offset");
            }
            self.longest_phrase = self.longest_phrase.max(end - start);
        }
        // Room for `unphrase` to copy PHRASE_COPY bytes from any phrase.
        self.phrases.resize(self.phrases.len() + PHRASE_COPY, 0);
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
        // The CD's blocks decompress to 1.34 times their size: room for that up front saves
        // growing the stream by doubling, which copied 28 MB.
        self.stream.reserve(topic.len() + topic.len() / 2);
        let mut block_buf = vec![0u8; BLOCK_SPAN - 12]; // each block decompressed, in turn
        let mut at = 0;
        while at < topic.len() {
            let len = BLOCK_SIZE.min(topic.len() - at);
            if len <= 12 {
                break;
            }
            block_start.push(self.stream.len());
            let n = lz77_into(&topic[at + 12..at + len], &mut block_buf);
            self.stream.extend_from_slice(&block_buf[..n]);
            at += BLOCK_SIZE;
        }
        if block_start.is_empty() {
            return err("empty |TOPIC");
        }
        self.stream.shrink_to_fit();

        // Turns a record position into an index into `stream`.
        let stream_index = |pos: i32| -> Result<usize> {
            let pos = usize::try_from(pos).map_err(|_| Error("bad topic position".into()))?;
            let (block, off) = (pos / BLOCK_SPAN, pos % BLOCK_SPAN);
            if block >= block_start.len() || off < 12 {
                return err("bad topic position");
            }
            Ok(block_start[block] + off - 12)
        };

        // Text offsets count the text of the paragraphs and table rows since the first one that
        // starts in the block.
        let (mut block, mut text_count) = (usize::MAX, 0);
        let mut title = Vec::new(); // each topic's title, expanded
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
            if pos as usize / BLOCK_SPAN != block {
                block = pos as usize / BLOCK_SPAN;
                text_count = 0;
            }

            if kind == 0x02 {
                // Topic header: topic number at LinkData1 + 12, title in LinkData2.
                let number = i32_at(r, 21 + 12);
                self.unphrase(&r[commands_end..size], text_len, &mut title);
                let len = title.iter().position(|&b| b == 0).unwrap_or(title.len());
                self.topic_index.insert(number, self.topics.len());
                self.topics.push(Topic { number, title: cp1252_to_string(&title[..len]) });
                self.topic_records.push(Vec::new());
            } else if kind == 0x20 || kind == 0x23 {
                let topics = self.topic_records.len();
                if let Some(records) = self.topic_records.last_mut() {
                    // The CD's largest count is 15,054.
                    debug_assert!(text_count <= 0x7FFF, "text offset {text_count} overflows its 15 bits");
                    let offset = (block << 15 | text_count) as u32;
                    self.text_offsets.push(TextOffset { offset, topic: (topics - 1) as u32, record: records.len() as u32 });
                    records.push(Record {
                        commands: at + 21..at + commands_end,
                        text: at + commands_end..at + size,
                        text_len,
                        table: kind == 0x23,
                    });
                }
                text_count += text_len;
            }
            if next != -1 && next <= pos {
                break; // links only move forward
            }
            pos = next;
        }
        Ok(())
    }

    /// |CONTEXT, a B-tree whose entries are a u32 link target and the u32 text offset it leads to.
    fn load_links(&mut self, file: &mut DataFile) -> Result<()> {
        self.links = file.read_btree("|CONTEXT", |leaf, pos| {
            if *pos + 8 > leaf.len() {
                return err("truncated |CONTEXT entry");
            }
            let entry = (u32_at(leaf, *pos), u32_at(leaf, *pos + 4));
            *pos += 8;
            Ok(entry)
        })?;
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
    /// are literal. Text already `expanded_len` long has no references. Replaces what `out`
    /// held, so one buffer can serve a whole chapter's records.
    fn unphrase(&self, src: &[u8], expanded_len: usize, out: &mut Vec<u8>) {
        out.clear();
        if expanded_len <= src.len() || self.phrase_offsets.is_empty() {
            out.extend_from_slice(&src[..expanded_len.min(src.len())]);
            return;
        }
        // Written by index into `out` sized with room to spare, so a phrase can be copied as a
        // fixed PHRASE_COPY bytes: a couple of moves rather than a call to memcpy. What's copied
        // past its end is overwritten by what follows, or cut off with the rest of the room.
        // Each 2-byte reference expands to at most the longest phrase and a space, so a corrupt
        // `expanded_len` can't ask for more than that.
        let step = self.longest_phrase.max(PHRASE_COPY) + 1; // the most one step writes
        out.resize(expanded_len.min(src.len().saturating_mul(self.longest_phrase / 2 + 1)) + step, 0);
        let (mut i, mut o) = (0, 0);
        while i < src.len() {
            if o + step > out.len() {
                out.resize(out.len() * 2, 0); // `expanded_len` was short
            }
            let b = src[i];
            if (1..0x10).contains(&b) && i + 1 < src.len() {
                i += 1;
                let n = (usize::from(b) - 1) * 256 + usize::from(src[i]);
                if let Some((start, len)) = self.phrase(n / 2) {
                    if len <= PHRASE_COPY {
                        let chunk: [u8; PHRASE_COPY] = self.phrases[start..start + PHRASE_COPY].try_into().expect("PHRASE_COPY bytes");
                        out[o..o + PHRASE_COPY].copy_from_slice(&chunk);
                    } else {
                        out[o..o + len].copy_from_slice(&self.phrases[start..start + len]);
                    }
                    o += len;
                }
                if n % 2 == 1 {
                    out[o] = b' ';
                    o += 1;
                }
            } else {
                out[o] = b;
                o += 1;
            }
            i += 1;
        }
        out.truncate(o);
    }

    /// Where phrase `k` of |Phrases starts in `phrases`, and its length.
    fn phrase(&self, k: usize) -> Option<(usize, usize)> {
        let (&start, &end) = (self.phrase_offsets.get(k)?, self.phrase_offsets.get(k + 1)?);
        Some((usize::from(start), usize::from(end - start)))
    }

    /// Decodes the paragraphs of one topic.
    pub fn text(&self, topic_number: i32) -> Vec<Paragraph> {
        let Some(&i) = self.topic_index.get(&topic_number) else { return Vec::new() };
        let records = &self.topic_records[i];
        let (mut out, mut text) = (Vec::with_capacity(records.len()), Vec::new());
        for rec in records {
            self.decode_record(rec, &mut text, &mut out, None);
        }
        out
    }

    /// Where a link (`Span::link`) leads, or None if |CONTEXT doesn't have its target.
    pub fn link_target(&self, link: u32) -> Option<LinkTarget> {
        let &at = self.links.get(&link)?;
        let i = self.text_offsets.partition_point(|t| t.offset <= at).checked_sub(1)?;
        let TextOffset { offset: start, topic, record } = self.text_offsets[i];
        let (topic, record) = (topic as usize, record as usize);
        let records = &self.topic_records[topic];
        let offset = (at - start) as usize;
        if start >> 15 != at >> 15 || offset > records[record].text_len {
            return None;
        }
        let (mut out, mut text) = (Vec::new(), Vec::new());
        for rec in &records[..record] {
            self.decode_record(rec, &mut text, &mut out, None);
        }
        let (paragraph, offset) = self.decode_record(&records[record], &mut text, &mut out, Some(offset))?;
        Some(LinkTarget { topic: self.topics[topic].number, paragraph, offset })
    }

    /// Decodes a text record (0x20) or table row (0x23) into `out`, expanding its text in `text`
    /// (a buffer reused from record to record). With `mark`, a byte of the record's text, returns
    /// where it lands: (index into `out` of its paragraph, character).
    fn decode_record(&self, rec: &Record, text: &mut Vec<u8>, out: &mut Vec<Paragraph>, mark: Option<usize>) -> Option<(usize, usize)> {
        self.unphrase(&self.stream[rec.text.clone()], rec.text_len, text);
        record::decode(&self.stream[rec.commands.clone()], text, rec.table, out, mark)
    }
}

#[cfg(test)]
mod tests {
    use crate::orc::{load_library, test_data, LibraryEntry};
    use std::fmt::Write as _;

    /// FNV-1a: a 64-bit checksum that, unlike `DefaultHasher`, is fixed across Rust versions.
    fn fnv1a(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
    }

    /// Checksums everything read from OBJ.aaa and CNT.IDX, so any change to the decoded text,
    /// fonts or contents fails here. The text is in the dump format used to compare releases
    /// since 1.0.0.
    #[test]
    #[ignore]
    fn the_whole_cd_decodes_unchanged() {
        let (loc, title) = test_data();
        let [mut text, mut topics, mut fonts, mut groups, mut library] = [(); 5].map(|_| String::new());
        for t in &title.topics {
            let _ = writeln!(topics, "{} {:?}", t.number, t.title);
            for p in title.text(t.number) {
                let _ = write!(text, "{} {} {} {} {}|", p.align as u8, p.left_indent, p.first_indent, p.space_above, p.table_row);
                for s in &p.spans {
                    let _ = write!(text, "[{} {} {:?}]", s.font, s.link.is_some(), s.text);
                }
                text.push('\n');
            }
        }
        for f in &title.fonts {
            let _ = writeln!(fonts, "{} {} {} {} {} {}", f.bold, f.italic, f.underline, f.r, f.g, f.b);
        }
        for g in &title.groups {
            let _ = writeln!(groups, "{:?} {} {}", g.name, g.first, g.last);
        }
        fn entries(list: &[LibraryEntry], out: &mut String) {
            for e in list {
                let _ = writeln!(out, "{} {} {:?} {:?}", e.id, e.kind, e.group, e.label);
                entries(&e.children, out);
            }
        }
        entries(&load_library(&loc, &title), &mut library);
        let sums = [("text", text), ("topics", topics), ("fonts", fonts), ("groups", groups), ("library", library)]
            .map(|(name, s)| (name, fnv1a(&s)));
        let expected = [
            // 1.0.0's output, but with "accomplice" (topic 19) no longer split by an optional hyphen.
            ("text", 0xcb98_9d7b_3cbb_f9ad),
            ("topics", 0x2033_32a6_56b1_041f),
            ("fonts", 0x58be_5766_f31d_17db),
            ("groups", 0x0629_448f_2f09_01a7),
            // Books' groups spelled as OBJ.aaa spells them, not as CNT.IDX does.
            ("library", 0xf21a_4805_7c6b_194f),
        ];
        assert_eq!(sums, expected);
    }

    /// The CD's one optional hyphen, in Atlas Shrugged part 1 chapter 2, is hidden as the
    /// original viewer hides it.
    #[test]
    #[ignore]
    fn optional_hyphen_is_hidden() {
        let (_, title) = test_data();
        let text: String = title.text(19).iter().flat_map(|p| &p.spans).map(|s| s.text.as_str()).collect();
        assert!(text.contains("like a fellow accomplice in a great celebration"), "{text}");
    }

    /// Every link on the CD leads somewhere, and each page number in a book's index leads to just
    /// after that page's marker, such as 44 to "<cui_44> ".
    #[test]
    #[ignore]
    fn links_lead_to_their_pages() {
        let (_, title) = test_data();
        let mut texts = std::collections::HashMap::new();
        let (mut links, mut index_links) = (0, 0);
        for topic in &title.topics {
            for para in title.text(topic.number) {
                // Neighbouring spans with the same target are one link.
                let mut runs: Vec<(u32, String)> = Vec::new();
                let mut prev = None;
                for s in &para.spans {
                    match s.link {
                        Some(l) if prev == Some(l) => runs.last_mut().expect("a run").1.push_str(&s.text),
                        Some(l) => runs.push((l, s.text.clone())),
                        None => {}
                    }
                    prev = s.link;
                }
                for (link, text) in runs {
                    links += 1;
                    let to = title.link_target(link).unwrap_or_else(|| panic!("{:?}: {text:?} leads nowhere", topic.title));
                    let paragraphs = texts.entry(to.topic).or_insert_with(|| title.text(to.topic));
                    let para = paragraphs.get(to.paragraph).expect("target paragraph");
                    let before: Vec<char> = para.spans.iter().flat_map(|s| s.text.chars()).take(to.offset).collect();
                    let page = text.trim();
                    if topic.title.contains("Index") && !page.is_empty() && page.bytes().all(|b| b.is_ascii_digit()) {
                        index_links += 1;
                        let before: String = before[before.len().saturating_sub(40)..].iter().collect();
                        assert!(before.trim_end().ends_with(&format!("_{page}>")), "{:?}: {page} leads to …{before}", topic.title);
                    }
                }
            }
        }
        assert_eq!((links, index_links), (9_920, 9_341));
    }
}
