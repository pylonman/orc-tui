//! Decodes the content of a WinHelp 3.1 / Multimedia Viewer 1.4 title: topic titles, paragraph
//! text with formatting, fonts and groups (books). Format notes are from decoding OBJ.aaa
//! (MediaView 1.4, |SYSTEM minor version 27) and match the published WinHelp 3.1 layout except
//! where noted.

use crate::hfs::{err, i16_at, i32_at, u16_at, u32_at, Error, HelpFile, Result};
use std::collections::HashMap;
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

/// A MediaView group: the set of topics making up one book.
#[derive(Clone)]
pub struct Group {
    pub name: String,
    /// Inclusive topic-number range.
    pub first: i32,
    pub last: i32,
}

#[derive(Clone, Copy)]
struct Record {
    offset: usize,
    kind: u8,
}

pub struct Title {
    phrases: Vec<Vec<u8>>,
    fonts: Vec<FontInfo>,
    /// All topic blocks decompressed back to back.
    stream: Vec<u8>,
    topics: Vec<Topic>,
    topic_index: HashMap<i32, usize>,
    /// Parallel to `topics`.
    topic_records: Vec<Vec<Record>>,
    groups: Vec<Group>,
}

/// Windows-1252 to UTF-8.
pub fn cp1252_to_string(bytes: &[u8]) -> String {
    // 0x80-0x9F differ from Latin-1; 0 marks the five undefined positions.
    const HIGH: [u16; 32] = [
        0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0,
        0x017D, 0, 0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A,
        0x0153, 0, 0x017E, 0x0178,
    ];
    bytes
        .iter()
        .map(|&c| match c {
            0x80..=0x9F => match HIGH[usize::from(c - 0x80)] {
                0 => '\u{FFFD}',
                v => char::from_u32(u32::from(v)).unwrap_or('\u{FFFD}'),
            },
            _ => char::from(c),
        })
        .collect()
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
                let w = u16_at(src, i);
                i += 2;
                let len = usize::from(w >> 12) + 3;
                let dist = usize::from(w & 0xFFF) + 1;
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

/// Reader for the variable-length integers in a record's formatting data (LinkData1).
struct Cursor<'a> {
    data: &'a [u8],
    p: usize,
}

impl Cursor<'_> {
    fn need(&self, n: usize) -> Result<()> {
        if self.data.len() - self.p < n {
            return err("truncated topic record");
        }
        Ok(())
    }
    fn u8(&mut self) -> Result<u8> {
        self.need(1)?;
        self.p += 1;
        Ok(self.data[self.p - 1])
    }
    fn w16(&mut self) -> Result<u16> {
        self.need(2)?;
        self.p += 2;
        Ok(u16_at(self.data, self.p - 2))
    }
    fn s16(&mut self) -> Result<i16> {
        Ok(self.w16()? as i16)
    }
    fn w32(&mut self) -> Result<u32> {
        self.need(4)?;
        self.p += 4;
        Ok(u32_at(self.data, self.p - 4))
    }
    fn skip(&mut self, n: usize) -> Result<()> {
        self.need(n)?;
        self.p += n;
        Ok(())
    }
    fn low_bit(&self) -> Result<bool> {
        self.need(1)?;
        Ok(self.data[self.p] & 1 != 0)
    }
    /// Low bit set => 4 bytes, else 2; value is biased.
    fn clong(&mut self) -> Result<i32> {
        if self.low_bit()? {
            Ok((self.w32()? >> 1) as i32 - 0x4000_0000)
        } else {
            Ok(i32::from(self.w16()? >> 1) - 0x4000)
        }
    }
    /// Low bit set => 2 bytes, else 1.
    fn cword(&mut self) -> Result<u16> {
        if self.low_bit()? {
            Ok(self.w16()? >> 1)
        } else {
            Ok(u16::from(self.u8()? >> 1))
        }
    }
    fn cint(&mut self) -> Result<i32> {
        if self.low_bit()? {
            Ok(i32::from(self.w16()? >> 1) - 0x4000)
        } else {
            Ok(i32::from(self.u8()? >> 1) - 0x40)
        }
    }
}

/// Paragraph attributes that precede the formatting commands.
fn read_paragraph_info(c: &mut Cursor, para: &mut Paragraph) -> Result<()> {
    c.u8()?; // unknown
    c.u8()?; // unknown, biased
    c.w16()?; // id
    let bits = c.w16()?;
    if bits & 0x0001 != 0 {
        c.clong()?;
    }
    if bits & 0x0002 != 0 {
        para.space_above = c.cint()?;
    }
    if bits & 0x0004 != 0 {
        c.cint()?; // space below
    }
    if bits & 0x0008 != 0 {
        c.cint()?; // line spacing
    }
    if bits & 0x0010 != 0 {
        para.left_indent = c.cint()?;
    }
    if bits & 0x0020 != 0 {
        c.cint()?; // right indent
    }
    if bits & 0x0040 != 0 {
        para.first_indent = c.cint()?;
    }
    if bits & 0x0100 != 0 {
        c.skip(3)?; // border: flags byte + width
    }
    if bits & 0x0200 != 0 {
        let n = c.cint()?;
        for _ in 0..n {
            if c.cword()? & 0x4000 != 0 {
                c.cword()?;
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
        let mut file = HelpFile::open(path)?;
        let mut t = Title::empty();
        let (compressed, block_size) = Title::load_system(&mut file)?;
        t.load_phrases(&mut file)?;
        t.load_fonts(&mut file)?;
        t.load_topics(&mut file, compressed, block_size)?;
        t.load_groups(&mut file)?;
        Ok(t)
    }

    pub fn topic(&self, number: i32) -> Option<&Topic> {
        self.topic_index.get(&number).map(|&i| &self.topics[i])
    }
    pub fn font(&self, index: u16) -> FontInfo {
        self.fonts.get(usize::from(index)).copied().unwrap_or_default()
    }
    /// All groups in the title, in directory order.
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }
    /// Looks up <NAME>.GRP. Group names are case-insensitive.
    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.name.eq_ignore_ascii_case(name))
    }

    /// Returns (compressed, block size).
    fn load_system(file: &mut HelpFile) -> Result<(bool, usize)> {
        let sys = file.read("|SYSTEM")?;
        if sys.len() < 12 || u16_at(&sys, 0) != 0x036C {
            return err("bad |SYSTEM header");
        }
        let minor = u16_at(&sys, 2);
        let flags = u16_at(&sys, 10);
        if minor <= 16 {
            return err("WinHelp 3.0 titles are not supported");
        }
        let compressed = flags & 0x0C != 0;
        let block_size = if flags & 0x08 != 0 { 2048 } else { 4096 };
        Ok((compressed, block_size))
    }

    fn load_phrases(&mut self, file: &mut HelpFile) -> Result<()> {
        if !file.contains("|Phrases") {
            return Ok(());
        }
        let ph = file.read("|Phrases")?;
        if ph.len() < 10 {
            return Ok(());
        }
        // WinHelp 3.1: u16 count, u16 0x0100, u32 decompressed size, offsets.
        // MediaView 1.4: u16 ?, u16 count, u16 0x0100, u32 decompressed size, padding, offsets.
        let count_at = if u16_at(&ph, 2) == 0x0100 { 0 } else { 2 };
        let count = usize::from(u16_at(&ph, count_at));
        let declared = u32_at(&ph, count_at + 4) as usize;
        // The offset table starts where the first offset equals the table's own size.
        let table_size = (count + 1) * 2;
        let table = (count_at + 4..ph.len().min(128) - 1)
            .step_by(2)
            .find(|&s| usize::from(u16_at(&ph, s)) == table_size);
        let Some(table) = table.filter(|&t| t + table_size <= ph.len()) else {
            return err("cannot locate phrase table");
        };

        let data_at = table + table_size;
        let mut data = ph[data_at..].to_vec();
        if data.len() != declared {
            data = lz77(&ph[data_at..], declared);
        }
        let base = usize::from(u16_at(&ph, table));
        for k in 0..count {
            let a = usize::from(u16_at(&ph, table + 2 * k)).wrapping_sub(base);
            let b = usize::from(u16_at(&ph, table + 2 * k + 2)).wrapping_sub(base);
            if b > data.len() || a > b {
                return err("bad phrase offset");
            }
            self.phrases.push(data[a..b].to_vec());
        }
        Ok(())
    }

    fn load_fonts(&mut self, file: &mut HelpFile) -> Result<()> {
        if !file.contains("|FONT") {
            return Ok(());
        }
        let f = file.read("|FONT")?;
        if f.len() < 12 {
            return Ok(());
        }
        let n_desc = usize::from(u16_at(&f, 2));
        let name_off = usize::from(u16_at(&f, 4));
        let desc_off = usize::from(u16_at(&f, 6));
        if n_desc == 0 {
            return Ok(());
        }
        // In newer layouts the style table follows the descriptors.
        let desc_end = if name_off >= 12 { usize::from(u16_at(&f, 10)) } else { f.len() };
        let size = desc_end.saturating_sub(desc_off) / n_desc;

        self.fonts = vec![FontInfo::default(); n_desc];
        for (i, fi) in self.fonts.iter_mut().enumerate() {
            let o = desc_off + i * size;
            if o + size > f.len() {
                break;
            }
            if size == 42 {
                // MediaView font descriptor
                fi.r = f[o + 6];
                fi.g = f[o + 7];
                fi.b = f[o + 8];
                fi.bold = i16_at(&f, o + 28) >= 600;
                fi.italic = f[o + 32] != 0;
                fi.underline = f[o + 33] != 0 || f[o + 35] != 0;
            } else if size == 11 {
                // WinHelp 3.1 descriptor
                fi.bold = f[o] & 1 != 0;
                fi.italic = f[o] & 2 != 0;
                fi.underline = f[o] & 4 != 0;
                fi.r = f[o + 5];
                fi.g = f[o + 6];
                fi.b = f[o + 7];
            }
        }
        Ok(())
    }

    fn load_topics(&mut self, file: &mut HelpFile, compressed: bool, block_size: usize) -> Result<()> {
        let topic = file.read("|TOPIC")?;
        // Each block: 12-byte header, then (LZ77-compressed) data. Positions in the title are
        // TOPICPOS = block * span + offset, where offset counts the 12 header bytes.
        let span = if compressed { 0x4000 } else { block_size };
        let mut block_start = Vec::new();
        let mut at = 0;
        while at < topic.len() {
            let len = block_size.min(topic.len() - at);
            if len <= 12 {
                break;
            }
            block_start.push(self.stream.len());
            let data = &topic[at + 12..at + len];
            if compressed {
                self.stream.extend(lz77(data, span - 12));
            } else {
                self.stream.extend_from_slice(data);
            }
            at += block_size;
        }
        if block_start.is_empty() {
            return err("empty |TOPIC");
        }

        let linear = |pos: i32| -> Result<usize> {
            let pos = usize::try_from(pos).map_err(|_| Error("bad topic position".into()))?;
            let (block, off) = (pos / span, pos % span);
            if block >= block_start.len() || off < 12 {
                return err("bad topic position");
            }
            Ok(block_start[block] + off - 12)
        };

        let mut pos = i32_at(&topic, 4); // first TOPICLINK of block 0
        let mut guard = 0;
        while pos != -1 && guard < 10_000_000 {
            guard += 1;
            let at = linear(pos)?;
            if at + 21 > self.stream.len() {
                break;
            }
            let r = &self.stream[at..];
            let size = i32_at(r, 0);
            let data_len2 = i32_at(r, 4);
            let next = i32_at(r, 12);
            let data_len1 = i32_at(r, 16);
            let kind = r[20];
            // A topic header (kind 2) holds its topic number at LinkData1 + 12.
            let min_len1 = if kind == 0x02 { 37 } else { 21 };
            if size < 21 || data_len1 < min_len1 || data_len1 > size || at + size as usize > self.stream.len() {
                return err("corrupt topic record");
            }
            let (size, data_len1, data_len2) = (size as usize, data_len1 as usize, data_len2.max(0) as usize);

            if kind == 0x02 {
                // Topic header: topic number at LinkData1+12, title in LinkData2.
                let number = i32_at(r, 21 + 12);
                let title = self.unphrase(&r[data_len1..size], data_len2);
                let len = title.iter().position(|&b| b == 0).unwrap_or(title.len());
                self.topic_index.insert(number, self.topics.len());
                self.topics.push(Topic { number, title: cp1252_to_string(&title[..len]) });
                self.topic_records.push(Vec::new());
            } else if kind == 0x20 || kind == 0x23 {
                if let Some(records) = self.topic_records.last_mut() {
                    records.push(Record { offset: at, kind });
                }
            }
            if next != -1 && next <= pos {
                break; // links only move forward
            }
            pos = next;
        }
        Ok(())
    }

    fn load_groups(&mut self, file: &mut HelpFile) -> Result<()> {
        let names: Vec<String> = file
            .directory()
            .keys()
            .filter(|n| n.len() > 4 && n[n.len() - 4..].eq_ignore_ascii_case(".GRP"))
            .cloned()
            .collect();
        for name in names {
            let g = file.read(&name)?;
            // u16 magic 0x3333, u16 version, u32 ?, u32 last topic, u32 first topic, u32 count, ...
            if g.len() < 20 || u16_at(&g, 0) != 0x3333 {
                continue;
            }
            self.groups.push(Group { name: name[..name.len() - 4].to_string(), last: i32_at(&g, 8), first: i32_at(&g, 12) });
        }
        Ok(())
    }

    /// Bytes 1..15 followed by one more byte encode a phrase index; an odd index adds a space.
    fn unphrase(&self, p: &[u8], expected: usize) -> Vec<u8> {
        if expected <= p.len() || self.phrases.is_empty() {
            return p[..expected.min(p.len())].to_vec();
        }
        let mut out = Vec::with_capacity(expected);
        let mut i = 0;
        while i < p.len() {
            let c = p[i];
            if (1..0x10).contains(&c) && i + 1 < p.len() {
                i += 1;
                let idx = (usize::from(c) - 1) * 256 + usize::from(p[i]);
                if let Some(phrase) = self.phrases.get(idx >> 1) {
                    out.extend_from_slice(phrase);
                }
                if idx & 1 != 0 {
                    out.push(b' ');
                }
            } else {
                out.push(c);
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
                self.decode_record(*rec, &mut out);
            }
        }
        out
    }

    /// Text records (0x20) and table rows (0x23). LinkData1 holds paragraph attributes and a
    /// list of formatting commands; LinkData2 holds NUL-separated strings, one consumed before
    /// each command.
    fn decode_record(&self, rec: Record, out: &mut Vec<Paragraph>) {
        let r = &self.stream[rec.offset..];
        let size = i32_at(r, 0) as usize;
        let data_len2 = i32_at(r, 4).max(0) as usize;
        let data_len1 = i32_at(r, 16) as usize;
        let text = self.unphrase(&r[data_len1..size], data_len2);
        let table = rec.kind == 0x23;
        let mut d = Decoder {
            text: &text,
            si: 0,
            para: Paragraph { table_row: table, ..Paragraph::default() },
            font: 0,
            link: false,
            table,
            out,
        };
        let mut c = Cursor { data: &r[21..data_len1], p: 0 };
        if d.run(&mut c).is_err() {
            // Keep whatever was decoded, plus any remaining text, rather than losing the paragraph.
            while d.si < text.len() {
                let s = d.next_string();
                d.append(&s);
                d.push(" ");
            }
            if !d.para.is_empty() {
                d.out.push(d.para.clone());
            }
        }
    }
}

struct Decoder<'a> {
    text: &'a [u8],
    si: usize,
    para: Paragraph,
    font: u16,
    link: bool,
    table: bool,
    out: &'a mut Vec<Paragraph>,
}

impl Decoder<'_> {
    fn next_string(&mut self) -> Vec<u8> {
        let start = self.si.min(self.text.len());
        let end = self.text[start..].iter().position(|&b| b == 0).map_or(self.text.len(), |i| start + i);
        self.si = end + 1;
        self.text[start..end].to_vec()
    }

    fn append(&mut self, raw: &[u8]) {
        if !raw.is_empty() {
            self.push(&cp1252_to_string(raw));
        }
    }

    fn push(&mut self, s: &str) {
        match self.para.spans.last_mut() {
            Some(last) if last.font == self.font && last.link == self.link => last.text.push_str(s),
            _ => self.para.spans.push(Span { text: s.to_string(), font: self.font, link: self.link }),
        }
    }

    /// Runs commands up to and including 0xFF (end of paragraph list or table cell).
    fn run_commands(&mut self, c: &mut Cursor) -> Result<()> {
        loop {
            let s = self.next_string();
            self.append(&s);
            match c.u8()? {
                0xFF => return Ok(()),
                0x20 => c.skip(4)?, // {vfld n}
                0x21 => c.skip(2)?, // {dtype n}
                0x80 => self.font = c.w16()?,
                0x81 => self.push("\n"),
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
                0x86..=0x88 => {
                    // embedded picture
                    let kind = c.u8()?;
                    let size = c.clong()?;
                    if kind == 0x22 {
                        c.cword()?;
                    }
                    c.skip(usize::try_from(size).map_err(|_| Error("bad picture size".into()))?)?;
                    self.push("[picture]");
                }
                0x89 => self.link = false, // end of hotspot
                0x8B => self.push("\u{A0}"),
                0x8C => self.push("-"),
                0xC8 | 0xCC => {
                    // macro
                    let n = c.s16()?;
                    c.skip(usize::try_from(n).map_err(|_| Error("bad macro".into()))?)?;
                }
                0xE0..=0xE3 | 0xE6 | 0xE7 => {
                    c.skip(4)?; // jump/popup target
                    self.link = true;
                }
                0xEA | 0xEB | 0xEE | 0xEF => {
                    // jump to another file/window
                    let n = c.s16()?;
                    c.skip(usize::try_from(n).map_err(|_| Error("bad jump".into()))?)?;
                    self.link = true;
                }
                _ => return err("unknown formatting command"),
            }
        }
    }

    fn run(&mut self, c: &mut Cursor) -> Result<()> {
        c.clong()?; // topic size
        c.cword()?; // text length
        if !self.table {
            read_paragraph_info(c, &mut self.para)?;
            self.run_commands(c)?;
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
            let col = i32::from(c.s16()?);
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
            self.run_commands(c)?;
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
