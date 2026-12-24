//! Decodes the content of the Objectivism Research CD-ROM's OBJ.aaa: topic titles, paragraph text
//! with formatting, fonts and groups (books). The notes on the format cover only what OBJ.aaa contains.
//!
//! How a topic's (chapter's) text is stored:
//! 1. |TOPIC is a series of 4 KB blocks, each LZ77-compressed (`lz77`). Decompressed back to
//!    back they form the stream (`Content`).
//! 2. The stream holds a linked list of records: a topic header (0x02) starts each topic and is
//!    followed by its paragraphs (0x20) and table rows (0x23).
//! 3. After a 21-byte header, a record holds LinkData1, its paragraph settings and formatting
//!    commands, and LinkData2, its text, in which common phrases are 2-byte references into
//!    |Phrases (`unphrase`, which also converts it from Windows-1252).
//! 4. `record::decode` runs LinkData1's commands, taking the next NUL-terminated string of the
//!    text before each, and builds `Paragraph`s of styled `Span`s.
//!
//! Links (the page numbers of the books' indexes and contents pages) carry a target, which
//! |CONTEXT maps to a text offset: block number << 15, plus the count of text bytes from the start
//! of the first paragraph or table row that starts in that block. Topic headers' text isn't
//! counted. `link_target` turns one into a paragraph and character.
//!
//! In reduced memory mode (`set_reduced`) the stream isn't kept: each topic's blocks are read
//! from OBJ.aaa and decompressed again when its text is needed.

use super::container::{err, i16_at, i32_at, read_exact_at, u16_at, u32_at, DataFile, Error, Result};
use super::cp1252::{push_utf8, HIGH_UTF8};
use super::model::Chapter;
use super::record;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

/// |TOPIC is a series of blocks this size: a 12-byte header, then LZ77-compressed data.
const BLOCK_SIZE: usize = 4096;
/// Records link to each other by position: block * BLOCK_SPAN + offset, where the offset counts the
/// block's 12-byte header. A block decompresses to at most BLOCK_SPAN - 12 bytes.
const BLOCK_SPAN: usize = 0x4000;
/// How many blocks to read from OBJ.aaa at a time (64 KB), while opening and in `read_blocks`.
const READ_GROUP: usize = 16;

#[derive(Clone, Copy, Default)]
pub struct FontInfo {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub r: u8,
    pub g: u8,
    pub b: u8,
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

/// A text record (0x20) or table row (0x23): where its parts are in the stream, which `load_topics`
/// has checked. The positions are u32s to keep it small, as there are tens of thousands of records.
#[derive(Clone, Copy)]
struct Record {
    /// Where LinkData1 starts, after the 21-byte header: paragraph attributes and formatting
    /// commands, which run to `text`.
    start: u32,
    /// Where LinkData2 starts: the text, phrase-compressed, which runs to `end`.
    text: u32,
    end: u32,
    /// The text's length once expanded, with `TABLE_ROW` set for a table row. The length is read as
    /// a non-negative i32, so it never uses that bit.
    text_len: u32,
}

const TABLE_ROW: u32 = 1 << 31;
const _: () = assert!(std::mem::size_of::<Record>() == 16);

impl Record {
    fn commands(&self) -> Range<usize> {
        self.start as usize..self.text as usize
    }

    fn text(&self) -> Range<usize> {
        self.text as usize..self.end as usize
    }

    fn text_len(&self) -> usize {
        (self.text_len & !TABLE_ROW) as usize
    }

    fn table(&self) -> bool {
        self.text_len & TABLE_ROW != 0
    }
}

pub struct Title {
    /// |Phrases, which LinkData2 refers to (see `unphrase`), back to back, converted to UTF-8.
    phrases: Vec<u8>,
    /// Where each phrase starts in `phrases`, and where the last ends: phrase k is
    /// `phrase_offsets[k]..phrase_offsets[k + 1]`.
    phrase_offsets: Vec<u16>,
    /// The longest phrase's length.
    longest_phrase: usize,
    /// Indexed by the font number in formatting command 0x80.
    fonts: Vec<FontInfo>,
    /// Where the topics' text is: the stream in memory, or OBJ.aaa in reduced memory mode.
    content: RwLock<Content>,
    /// OBJ.aaa, which reduced memory mode reads from.
    path: PathBuf,
    /// Where each |TOPIC block's text starts in the stream, and where the last one ends: block k
    /// is `block_start[k]..block_start[k + 1]`.
    block_start: Vec<u32>,
    /// The size of |TOPIC, to tell whether OBJ.aaa changed before reduced memory mode reads it.
    topic_size: usize,
    topics: Vec<Topic>,
    /// Topic number -> index into `topics`.
    topic_index: HashMap<i32, usize>,
    /// Every topic's text records, in stream order: topic k's (indexing `topics`) are
    /// `records[topic_start[k]..topic_start[k + 1]]` (`topic_records`).
    records: Vec<Record>,
    topic_start: Vec<u32>,
    /// Where each record's text starts, in the text offsets that |CONTEXT's links lead to (see the
    /// module notes): parallel to `records`, so in stream order.
    text_offsets: Vec<u32>,
    /// |CONTEXT: link target -> text offset.
    links: BTreeMap<u32, u32>,
    pub(super) groups: Vec<Group>,
}

/// Where the topics' text is read from.
enum Content {
    /// All topic blocks decompressed back to back: the stream. Shared, so a reader keeps it while
    /// switching to reduced memory mode drops it.
    Memory(Arc<Vec<u8>>),
    /// Reduced memory mode: OBJ.aaa, open, with where |TOPIC's data starts in it and a checksum of
    /// each block's text (`block_hash`), to tell whether the file changed since it was opened.
    File { file: File, topic_at: u64, check: Vec<u32> },
}

/// A stretch of the stream, from `Title::chunk`: all of it, or the blocks holding some records,
/// starting at stream position `base`.
enum Chunk {
    Memory(Arc<Vec<u8>>),
    Read { bytes: Vec<u8>, base: usize },
}

impl Chunk {
    fn get(&self, range: &Range<usize>) -> &[u8] {
        match self {
            Chunk::Memory(stream) => &stream[range.clone()],
            Chunk::Read { bytes, base } => &bytes[range.start - base..range.end - base],
        }
    }
}

/// Why reduced memory mode couldn't use what it read.
const CHANGED: &str = "it has changed since it was opened";

/// A checksum of a block's text, for reduced memory mode to tell whether OBJ.aaa changed since it
/// was opened. Not cryptographic; it reads 8 bytes a step, as it runs over the whole stream when
/// switching modes.
fn block_hash(bytes: &[u8]) -> u32 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(K).rotate_left(31);
    let (words, rest) = bytes.as_chunks::<8>();
    let mut h = bytes.len() as u64;
    for &w in words {
        h = mix(h, u64::from_le_bytes(w));
    }
    for &b in rest {
        h = mix(h, u64::from(b));
    }
    (h ^ h >> 32) as u32
}

/// `unphrase` copies a phrase up to this long as exactly this many bytes, since copying a fixed number
/// of bytes is quicker than copying a varying one. Nearly all of the CD's phrases are this short.
const PHRASE_COPY: usize = 16;

/// Decompresses topic blocks and the phrase table, up to `limit` bytes. They're compressed with LZ77,
/// which replaces text that came before with a reference back to it.
///
/// The data is a series of groups: a flag byte, then one item for each of its bits, lowest first. A
/// clear bit means a literal byte. A set bit means a 2-byte back-reference: 12 bits for how far back
/// to copy from, less 1, and 4 bits for how many bytes to copy, less 3.
fn lz77(src: &[u8], limit: usize) -> Vec<u8> {
    // A group is at most 17 bytes (a flag byte and eight back-references) and expands to at most
    // 144, so a damaged file's `limit` can't ask for more than 9 times the input.
    let mut out = vec![0; limit.min(src.len().saturating_mul(9))];
    let n = lz77_into(src, &mut out);
    out.truncate(n);
    out
}

/// As `lz77`, but fills `out`, and returns how many bytes were written. It stops when `out` is full, or
/// at a back-reference that points to before the start of the output, which only damaged data has.
///
/// For speed, a first loop takes whole groups while there's plenty of room, and copies a fixed number
/// of bytes even when fewer are needed. The extra bytes do no harm: the output that follows overwrites
/// them. A second loop, which checks every item, does the end.
fn lz77_into(src: &[u8], out: &mut [u8]) -> usize {
    /// The longest back-reference: a 4-bit length, plus 3.
    const MAX_MATCH: usize = 18;
    let limit = out.len();
    let (mut pos, mut i) = (0, 0);
    // The most a group can read is its 17 bytes and the 8 that a run of literals is copied as, and the
    // most it can write is eight of the longest back-references and those 8. Within a group, the number
    // of clear flags before the next set one is the length of the next run of literals, which is copied
    // in one go.
    while src.len() - i >= 25 && limit - pos >= 8 * MAX_MATCH + 8 {
        let group: &[u8; 25] = src[i..i + 25].try_into().expect("25 bytes");
        let mut at = 1;
        let mut flags = u32::from(group[0]) | 0x100; // the ninth bit ends the group
        loop {
            let run = flags.trailing_zeros() as usize;
            let lits: [u8; 8] = group[at..at + 8].try_into().expect("8 bytes");
            out[pos..pos + 8].copy_from_slice(&lits);
            pos += run;
            at += run;
            flags >>= run;
            if flags == 1 {
                break;
            }
            flags >>= 1;
            let token = u16_at(group, at);
            at += 2;
            let len = usize::from(token >> 12) + 3;
            let dist = usize::from(token & 0xFFF) + 1;
            if dist > pos {
                return pos; // damaged
            }
            if dist >= len {
                let from = pos - dist;
                let chunk: [u8; MAX_MATCH] = out[from..from + MAX_MATCH].try_into().expect("MAX_MATCH bytes");
                out[pos..pos + MAX_MATCH].copy_from_slice(&chunk);
                pos += len;
            } else {
                for _ in 0..len {
                    out[pos] = out[pos - dist];
                    pos += 1;
                }
            }
        }
        i += at;
    }
    // The rest, checking each item against the ends of the input and the output.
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
                    return pos; // damaged
                }
                if dist >= len && pos + MAX_MATCH <= limit {
                    // There's room for the fixed-size copy here too.
                    let from = pos - dist;
                    let chunk: [u8; MAX_MATCH] = out[from..from + MAX_MATCH].try_into().expect("MAX_MATCH bytes");
                    out[pos..pos + MAX_MATCH].copy_from_slice(&chunk);
                    pos += len;
                } else if dist >= len {
                    let (before, after) = out.split_at_mut(pos);
                    after[..len].copy_from_slice(&before[pos - dist..pos - dist + len]);
                    pos += len;
                } else {
                    // It copies bytes that it writes itself, as for a repeated character, so it has to
                    // go one at a time.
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

/// How many of 8 bytes, the first of them lowest in `word`, come before the first that `unphrase` can't
/// copy as it is: 0x01 to 0x0F (a phrase reference), or 0x80 up (not ASCII).
fn plain_bytes(word: u64) -> usize {
    const HIGH: u64 = 0x8080_8080_8080_8080;
    const EACH: u64 = 0x0101_0101_0101_0101;
    // This tests all eight bytes at once, with the answer for each in its high bit: set in `small` if
    // it's under 0x10, and in `some` if its low 7 bits aren't 0.
    let small = !((word | HIGH) - EACH * 0x10) & !word & HIGH;
    let some = (word & !HIGH) + EACH * 0x7F;
    ((small & some) | (word & HIGH)).trailing_zeros() as usize / 8
}

/// |TOPIC's blocks, read from OBJ.aaa a few at a time and decompressed in turn into the stream,
/// for `Title::load_topics`. Unless kept (normal mode), the stream before the record being read
/// is dropped as it goes.
struct Blocks<'a> {
    file: &'a File,
    /// Where |TOPIC's data is in `file`, and its size.
    topic_at: u64,
    topic_size: usize,
    /// How many blocks there are: a last one of only its header has no data.
    count: usize,
    /// Blocks `raw_first..`, as read from `file`.
    raw: Vec<u8>,
    raw_first: usize,
    /// The stream from position `base` on, as far as decompressed.
    bytes: Vec<u8>,
    base: usize,
    /// Where each block decompressed so far starts in the stream.
    block_start: Vec<usize>,
    /// Each block's checksum (`block_hash`), when the stream isn't kept.
    check: Option<Vec<u32>>,
    /// The first record of block 0.
    first_record: i32,
    block_buf: Vec<u8>,
}

impl<'a> Blocks<'a> {
    /// How much of the stream before the current record to let build up before dropping it.
    const FORGET_AFTER: usize = 64 * 1024;

    fn new(file: &'a File, topic_at: u64, topic_size: usize, reduced: bool) -> Result<Blocks<'a>> {
        // As many blocks as start with more than their 12-byte header.
        let count = topic_size / BLOCK_SIZE + usize::from(topic_size % BLOCK_SIZE > 12);
        if count == 0 {
            return err("empty |TOPIC");
        }
        let mut header = [0; 12];
        read_topic(file, &mut header, topic_at)?;
        // The CD's blocks decompress to about a third more than their size. When the stream is kept,
        // reserve room for all of it, so it isn't copied to a larger buffer each time it grows.
        let bytes = if reduced { Vec::new() } else { Vec::with_capacity(topic_size + topic_size / 2) };
        Ok(Blocks {
            file,
            topic_at,
            topic_size,
            count,
            raw: Vec::new(),
            raw_first: 0,
            bytes,
            base: 0,
            block_start: Vec::with_capacity(count + 1),
            check: reduced.then(|| Vec::with_capacity(count)),
            first_record: i32_at(&header, 4),
            block_buf: vec![0; BLOCK_SPAN - 12],
        })
    }

    /// Decompresses the next block onto the stream; false when there are no more.
    fn read_block(&mut self) -> Result<bool> {
        let b = self.block_start.len();
        if b == self.count {
            return Ok(false);
        }
        if b >= self.raw_first + self.raw.len().div_ceil(BLOCK_SIZE) {
            let to = ((b + READ_GROUP) * BLOCK_SIZE).min(self.topic_size);
            self.raw.resize(to - b * BLOCK_SIZE, 0);
            read_topic(self.file, &mut self.raw, self.topic_at + (b * BLOCK_SIZE) as u64)?;
            self.raw_first = b;
        }
        let from = (b - self.raw_first) * BLOCK_SIZE;
        let src = &self.raw[from + 12..(from + BLOCK_SIZE).min(self.raw.len())];
        let n = lz77_into(src, &mut self.block_buf);
        let block = &self.block_buf[..n];
        self.block_start.push(self.base + self.bytes.len());
        if let Some(check) = &mut self.check {
            check.push(block_hash(block));
        }
        self.bytes.extend_from_slice(block);
        Ok(true)
    }

    /// Turns a record position into a stream position, decompressing up to its block.
    fn position(&mut self, pos: i32) -> Result<usize> {
        let pos = usize::try_from(pos).map_err(|_| Error("bad topic position".into()))?;
        let (block, off) = (pos / BLOCK_SPAN, pos % BLOCK_SPAN);
        while self.block_start.len() <= block && self.read_block()? {}
        if block >= self.block_start.len() || off < 12 {
            return err("bad topic position");
        }
        Ok(self.block_start[block] + off - 12)
    }

    /// The stream in `range`, decompressing as far as its end; nothing if the stream ends first.
    /// Records only link forward, but a damaged file's can start past the end of their block's
    /// text, and the next block's first record is then before what was dropped (`forget_before`):
    /// an error.
    fn get(&mut self, range: Range<usize>) -> Result<Option<&[u8]>> {
        if range.start < self.base {
            return err("corrupt topic record");
        }
        while self.base + self.bytes.len() < range.end {
            if !self.read_block()? {
                return Ok(None);
            }
        }
        Ok(Some(&self.bytes[range.start - self.base..range.end - self.base]))
    }

    /// Drops the stream before `pos` when it isn't kept, once enough has built up to be worth it.
    /// A damaged file's `pos` can be past what's decompressed, or before what was dropped.
    fn forget_before(&mut self, pos: usize) {
        let drop = pos.saturating_sub(self.base).min(self.bytes.len());
        if self.check.is_some() && drop > Self::FORGET_AFTER {
            self.bytes.drain(..drop);
            self.base += drop;
        }
    }

    /// Decompresses the blocks that are left.
    fn read_all(&mut self) -> Result<()> {
        while self.read_block()? {
            let end = self.base + self.bytes.len();
            self.forget_before(end);
        }
        Ok(())
    }

    /// Where each block starts in the stream and where the last ends, and what's kept of the
    /// blocks.
    fn finish(mut self) -> Result<(Vec<u32>, Kept)> {
        let end = self.base + self.bytes.len();
        if u32::try_from(end).is_err() {
            return err("|TOPIC too large");
        }
        self.block_start.push(end);
        let block_start = self.block_start.iter().map(|&s| s as u32).collect();
        let kept = match self.check {
            Some(check) => Kept::Checks(check),
            None => {
                self.bytes.shrink_to_fit();
                Kept::Stream(self.bytes)
            }
        };
        Ok((block_start, kept))
    }
}

/// What `Blocks` keeps: the stream, or in reduced memory mode each block's checksum.
enum Kept {
    Stream(Vec<u8>),
    Checks(Vec<u32>),
}

/// Reads part of |TOPIC from OBJ.aaa: a file too short is a truncated |TOPIC.
fn read_topic(file: &File, buf: &mut [u8], at: u64) -> Result<()> {
    read_exact_at(file, buf, at).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => Error("truncated |TOPIC".into()),
        _ => Error::from(e),
    })
}

impl Title {
    /// A title with no content: `open` fills one in, and tests lay out paragraphs with it.
    pub(crate) fn empty() -> Title {
        Title {
            phrases: Vec::new(),
            phrase_offsets: Vec::new(),
            longest_phrase: 0,
            fonts: Vec::new(),
            content: RwLock::new(Content::Memory(Arc::default())),
            path: PathBuf::new(),
            block_start: Vec::new(),
            topic_size: 0,
            topics: Vec::new(),
            topic_index: HashMap::new(),
            records: Vec::new(),
            topic_start: Vec::new(),
            text_offsets: Vec::new(),
            links: BTreeMap::new(),
            groups: Vec::new(),
        }
    }

    /// Opens OBJ.aaa, in reduced memory mode (`set_reduced`) if `reduced`. Opening that way never
    /// holds the whole stream, as switching to it after opening does.
    pub fn open(path: &Path, reduced: bool) -> Result<Title> {
        let mut file = DataFile::open(path)?;
        let mut t = Title { path: path.to_path_buf(), ..Title::empty() };
        Title::check_system(&mut file)?;
        t.load_phrases(&mut file)?;
        t.load_fonts(&mut file)?;
        let lazy = t.load_topics(&mut file, reduced)?;
        t.load_links(&mut file)?;
        t.load_groups(&mut file)?;
        if let Some((topic_at, check)) = lazy {
            t.content = RwLock::new(Content::File { file: file.into_file(), topic_at, check });
        }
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

        let phrases = lz77(&ph[table + table_size..], expanded_size);
        let offset = |k: usize| usize::from(u16_at(&ph, table + 2 * k).wrapping_sub(table_size as u16));
        // The CD's phrases are all ASCII, so converting them to UTF-8 doesn't make them longer.
        self.phrases = Vec::with_capacity(phrases.len() + PHRASE_COPY);
        self.phrase_offsets = Vec::with_capacity(count + 1);
        self.phrase_offsets.push(0);
        for k in 0..count {
            let Some(phrase) = phrases.get(offset(k)..offset(k + 1)) else { return err("bad phrase offset") };
            self.add_phrase(phrase)?;
        }
        // Room for `unphrase` to copy PHRASE_COPY bytes from any phrase.
        self.phrases.resize(self.phrases.len() + PHRASE_COPY, 0);
        Ok(())
    }

    /// Adds a phrase, in Windows-1252, to `phrases`.
    fn add_phrase(&mut self, phrase: &[u8]) -> Result<()> {
        let start = self.phrases.len();
        push_utf8(&mut self.phrases, phrase);
        // The CD's phrases are 14 KB. Only a damaged file's could be too long for the offsets.
        let Ok(end) = u16::try_from(self.phrases.len()) else { return err("|Phrases too large") };
        self.phrase_offsets.push(end);
        self.longest_phrase = self.longest_phrase.max(self.phrases.len() - start);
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

    /// Indexes |TOPIC's records, decompressing its blocks in turn. With `reduced` (reduced memory
    /// mode) the stream isn't kept: only the few blocks the current record is in are, and it returns
    /// where |TOPIC's data is and each block's checksum, for `Content::File`.
    fn load_topics(&mut self, file: &mut DataFile, reduced: bool) -> Result<Option<(u64, Vec<u32>)>> {
        let (topic_at, topic_size) = file.data_range("|TOPIC")?;
        let topic_size = usize::try_from(topic_size).map_err(|_| Error("|TOPIC too large".into()))?;
        let mut stream = Blocks::new(file.file(), topic_at, topic_size, reduced)?;
        let first_record = stream.first_record; // block 0's

        // Text offsets count the text of the paragraphs and table rows since the first one that
        // starts in the block.
        let (mut block, mut text_count) = (usize::MAX, 0);
        // Records go forward in the stream as well as in the file, each after the end of the one
        // before. A damaged position could point back, and in reduced memory mode a topic's records
        // are read as one stretch of the stream.
        let mut last_at = 0;
        let mut title = Vec::new(); // each topic's title is expanded in this
        let mut pos = first_record;
        let mut records_left = 10_000_000; // in case a damaged file links records in a loop
        while pos != -1 && records_left > 0 {
            records_left -= 1;
            let at = stream.position(pos)?;
            if at < last_at {
                return err("corrupt topic record");
            }
            stream.forget_before(at);
            let Some(header) = stream.get(at..at + 21)? else { break };
            // Record header (21 bytes): i32 record size, i32 text length once expanded, i32
            // previous record, i32 next record, i32 end of LinkData1 (from the record start),
            // u8 record type. LinkData2 runs from there to the end of the record.
            let r = header;
            let size = i32_at(r, 0);
            let text_len = i32_at(r, 4);
            let next = i32_at(r, 12);
            let commands_end = i32_at(r, 16);
            let kind = r[20];
            // A topic header (type 2) holds its topic number at LinkData1 + 12.
            let min_commands_end = if kind == 0x02 { 37 } else { 21 };
            if size < 21 || commands_end < min_commands_end || commands_end > size {
                return err("corrupt topic record");
            }
            let (size, commands_end, text_len) = (size as usize, commands_end as usize, text_len.max(0) as usize);
            let Some(r) = stream.get(at..at + size)? else { return err("corrupt topic record") };
            last_at = at + size;
            if pos as usize / BLOCK_SPAN != block {
                block = pos as usize / BLOCK_SPAN;
                text_count = 0;
            }

            if kind == 0x02 {
                // Topic header: topic number at LinkData1 + 12, title in LinkData2.
                let number = i32_at(r, 21 + 12);
                let text = self.unphrase(&r[commands_end..size], text_len, &mut title);
                let text = text.split('\0').next().unwrap_or_default();
                self.topic_index.insert(number, self.topics.len());
                self.topics.push(Topic { number, title: text.to_string() });
                self.topic_start.push(self.records.len() as u32);
            } else if kind == 0x20 || kind == 0x23 {
                // Only records after a topic header belong to a topic.
                if !self.topic_start.is_empty() {
                    // Text offsets keep the count in 15 bits, which is enough for all of the CD's.
                    if text_count > 0x7FFF {
                        return err("corrupt topic record");
                    }
                    self.text_offsets.push((block << 15 | text_count) as u32);
                    let pos = |p: usize| u32::try_from(p).map_err(|_| Error("|TOPIC too large".into()));
                    // A non-negative i32, so it fits beside TABLE_ROW.
                    let len = text_len as u32 | if kind == 0x23 { TABLE_ROW } else { 0 };
                    self.records.push(Record { start: pos(at + 21)?, text: pos(at + commands_end)?, end: pos(at + size)?, text_len: len });
                }
                text_count += text_len;
            }
            if next != -1 && next <= pos {
                break; // links only move forward
            }
            pos = next;
        }
        self.topic_start.push(self.records.len() as u32);
        // They're complete, so free the room kept for them to grow.
        self.records.shrink_to_fit();
        self.topic_start.shrink_to_fit();
        self.text_offsets.shrink_to_fit();
        // Blocks after the last record still count, for their place in the stream.
        stream.read_all()?;
        let (block_start, kept) = stream.finish()?;
        self.block_start = block_start;
        self.topic_size = topic_size;
        Ok(match kept {
            Kept::Checks(check) => Some((topic_at, check)),
            Kept::Stream(bytes) => {
                self.content = RwLock::new(Content::Memory(Arc::new(bytes)));
                None
            }
        })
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
            file.directory().keys().filter(|n| n.len() > 4 && n.as_bytes()[n.len() - 4..].eq_ignore_ascii_case(b".GRP")).cloned().collect();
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

    /// Expands a record's text and converts it to UTF-8. In the text, a byte 0x01..=0x0F and the byte
    /// after it refer to a phrase: together they form n = (first - 1) * 256 + second, meaning phrase
    /// n / 2, plus a space if n is odd. Any other byte is a character in Windows-1252.
    ///
    /// `expanded_len` is the expanded text's length in Windows-1252, one byte to a character. Text
    /// that's already that long has no references. The result replaces what `out` held, so one buffer
    /// can serve a whole chapter's records.
    fn unphrase<'a>(&self, src: &[u8], expanded_len: usize, out: &'a mut Vec<u8>) -> &'a str {
        out.clear();
        if expanded_len <= src.len() || self.phrase_offsets.is_empty() {
            push_utf8(out, &src[..expanded_len.min(src.len())]);
            return std::str::from_utf8(out).unwrap_or_default();
        }
        // For speed, plain bytes are copied 8 at a time and phrases PHRASE_COPY at a time, even when fewer
        // are needed. What follows overwrites the extra bytes, and any left at the end are cut off. So
        // `out` needs room to spare: `step` is the most that one turn of the loop writes, which is 8 plain
        // bytes, a phrase and a space.
        let step = 8 + self.longest_phrase.max(PHRASE_COPY) + 1;
        // A 2-byte reference expands to at most the longest phrase and a space, so a damaged file's
        // `expanded_len` can't ask for more than that.
        out.resize(expanded_len.min(src.len().saturating_mul(self.longest_phrase / 2 + 1)) + step, 0);
        let (mut i, mut o) = (0, 0);
        while i < src.len() {
            if o + step > out.len() {
                out.resize(out.len() * 2, 0); // `expanded_len` was short, or much of the text isn't ASCII
            }
            // The bytes up to the next reference or non-ASCII character, 8 at a time.
            if let Some(&next) = src[i..].first_chunk::<8>() {
                let plain = plain_bytes(u64::from_le_bytes(next));
                out[o..o + 8].copy_from_slice(&next);
                o += plain;
                i += plain;
                if plain == 8 {
                    continue;
                }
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
                // Always write the space, but count it only if n is odd: that's quicker than a test.
                out[o] = b' ';
                o += n % 2;
            } else if b < 0x80 {
                out[o] = b;
                o += 1;
            } else {
                let (utf8, len) = HIGH_UTF8[usize::from(b - 0x80)];
                out[o..o + 4].copy_from_slice(&utf8);
                o += usize::from(len);
            }
            i += 1;
        }
        out.truncate(o);
        std::str::from_utf8(out).unwrap_or_default()
    }

    /// Where phrase `k` of |Phrases starts in `phrases`, and its length.
    fn phrase(&self, k: usize) -> Option<(usize, usize)> {
        let (&start, &end) = (self.phrase_offsets.get(k)?, self.phrase_offsets.get(k + 1)?);
        Some((usize::from(start), usize::from(end - start)))
    }

    /// Decodes the paragraphs of one topic. Only fails in reduced memory mode, if OBJ.aaa can't
    /// be read or has changed since it was opened.
    pub fn text(&self, topic_number: i32) -> Result<Chapter> {
        let mut out = Chapter::default();
        self.text_into(topic_number, &mut out)?;
        Ok(out)
    }

    /// As `text`, but replaces what `out` held, so that a search can use the same memory for every
    /// chapter.
    pub fn text_into(&self, topic_number: i32, out: &mut Chapter) -> Result<()> {
        out.clear();
        let Some(&i) = self.topic_index.get(&topic_number) else { return Ok(()) };
        let records = self.topic_records(i);
        let chunk = self.chunk(records)?;
        let mut text = Vec::new();
        // The CD's records are all under 32 KB of text; a damaged file's could claim any length.
        out.text.reserve(records.iter().map(|r| r.text_len().min(0x7FFF)).sum());
        out.spans.reserve(records.len());
        out.paragraphs.reserve(records.len());
        for rec in records {
            self.decode_record(&chunk, rec, &mut text, out, None);
        }
        Ok(())
    }

    /// Where a link (`Span::link`) leads, or None if |CONTEXT doesn't have its target. Fails as
    /// `text` does.
    pub fn link_target(&self, link: u32) -> Result<Option<LinkTarget>> {
        let Some(&at) = self.links.get(&link) else { return Ok(None) };
        let Some(i) = self.text_offsets.partition_point(|&t| t <= at).checked_sub(1) else { return Ok(None) };
        let start = self.text_offsets[i];
        // The topic record i belongs to: the last to start at or before it, which passes over topics
        // with no records (they start where the next one does).
        let topic = self.topic_start.partition_point(|&s| s as usize <= i) - 1;
        let first = self.topic_start[topic] as usize;
        let (records, record) = (&self.records[first..self.topic_start[topic + 1] as usize], i - first);
        let offset = (at - start) as usize;
        if start >> 15 != at >> 15 || offset > records[record].text_len() {
            return Ok(None);
        }
        let chunk = self.chunk(&records[..=record])?;
        let (mut out, mut text) = (Chapter::default(), Vec::new());
        for rec in &records[..record] {
            self.decode_record(&chunk, rec, &mut text, &mut out, None);
        }
        let target = self.decode_record(&chunk, &records[record], &mut text, &mut out, Some(offset));
        Ok(target.map(|(paragraph, offset)| LinkTarget { topic: self.topics[topic].number, paragraph, offset }))
    }

    /// Decodes a text record (0x20) or table row (0x23), from `chunk`, into `out`, expanding its
    /// text in `text` (a buffer reused from record to record). With `mark`, a byte of the record's
    /// text, returns where it lands: (index into `out` of its paragraph, character).
    fn decode_record(
        &self,
        chunk: &Chunk,
        rec: &Record,
        text: &mut Vec<u8>,
        out: &mut Chapter,
        mark: Option<usize>,
    ) -> Option<(usize, usize)> {
        let text = self.unphrase(chunk.get(&rec.text()), rec.text_len(), text);
        record::decode(chunk.get(&rec.commands()), text, rec.table(), out, mark)
    }

    /// Topic `i`'s (indexing `topics`) text records.
    fn topic_records(&self, i: usize) -> &[Record] {
        &self.records[self.topic_start[i] as usize..self.topic_start[i + 1] as usize]
    }

    /// Whether reduced memory mode is on (`set_reduced`).
    #[cfg(test)]
    pub fn reduced(&self) -> bool {
        matches!(*self.content.read().unwrap_or_else(PoisonError::into_inner), Content::File { .. })
    }

    /// Turns reduced memory mode on or off. On, the stream is dropped, and each topic's blocks are read
    /// from OBJ.aaa and decompressed again whenever its text is needed. Off, the whole stream is read
    /// back. Fails if OBJ.aaa can't be read or has changed since it was opened.
    pub fn set_reduced(&self, on: bool) -> Result<()> {
        if self.block_start.len() < 2 {
            return Ok(()); // no text to read: `Title::empty`
        }
        // Held throughout, so nothing reads or switches in between.
        let mut content = self.content.write().unwrap_or_else(PoisonError::into_inner);
        let next = match (&*content, on) {
            (Content::Memory(stream), true) => {
                let check = self.block_start.windows(2).map(|w| block_hash(&stream[w[0] as usize..w[1] as usize])).collect();
                let mut data = DataFile::open(&self.path)?;
                let (topic_at, size) = data.data_range("|TOPIC")?;
                if size != self.topic_size as u64 {
                    return Err(Error(CHANGED.into()));
                }
                Content::File { file: data.into_file(), topic_at, check }
            }
            (Content::File { file, topic_at, check }, false) => {
                Content::Memory(Arc::new(self.read_blocks(file, *topic_at, check, 0, self.block_start.len() - 2)?))
            }
            _ => return Ok(()),
        };
        *content = next;
        Ok(())
    }

    /// The stream, or in reduced memory mode the blocks holding `records` (a topic's, in stream
    /// order), read from OBJ.aaa.
    fn chunk(&self, records: &[Record]) -> Result<Chunk> {
        let content = self.content.read().unwrap_or_else(PoisonError::into_inner);
        match &*content {
            Content::Memory(stream) => Ok(Chunk::Memory(Arc::clone(stream))),
            Content::File { file, topic_at, check } => {
                let (Some(first), Some(last)) = (records.first(), records.last()) else {
                    return Ok(Chunk::Read { bytes: Vec::new(), base: 0 });
                };
                let (start, end) = (first.start as usize, last.end as usize);
                // Records with no bytes at all: nothing to read.
                if start >= end {
                    return Ok(Chunk::Read { bytes: Vec::new(), base: start });
                }
                // The last block is the one holding the last byte: the range ends just past it.
                let bytes = self.read_blocks(file, *topic_at, check, self.block_of(start), self.block_of(end - 1))?;
                Ok(Chunk::Read { bytes, base: self.block_start[self.block_of(start)] as usize })
            }
        }
    }

    /// The block holding stream position `pos`.
    fn block_of(&self, pos: usize) -> usize {
        self.block_start.partition_point(|&s| s as usize <= pos) - 1
    }

    /// Reads blocks `first..=last` of |TOPIC (which starts at `topic_at` in `file`) and
    /// decompresses them, checking each against its checksum: the stream from block `first`'s
    /// start to block `last`'s end.
    fn read_blocks(&self, file: &File, topic_at: u64, check: &[u32], first: usize, last: usize) -> Result<Vec<u8>> {
        let start = |b: usize| self.block_start[b] as usize;
        let base = start(first);
        let mut bytes = vec![0; start(last + 1) - base];
        // READ_GROUP blocks at a time: switching reduced memory off reads all of |TOPIC, which
        // would otherwise sit in memory whole beside the stream.
        let mut raw = Vec::with_capacity((last + 1 - first).min(READ_GROUP) * BLOCK_SIZE);
        for group in (first..=last).step_by(READ_GROUP) {
            let group_last = (group + READ_GROUP - 1).min(last);
            // The last block can be shorter than BLOCK_SIZE.
            let (from, to) = (group * BLOCK_SIZE, ((group_last + 1) * BLOCK_SIZE).min(self.topic_size));
            raw.resize(to - from, 0);
            read_exact_at(file, &mut raw, topic_at + from as u64).map_err(|e| match e.kind() {
                io::ErrorKind::UnexpectedEof => Error("it's shorter than when it was opened".into()),
                _ => Error::from(e),
            })?;
            for b in group..=group_last {
                let src = &raw[(b - group) * BLOCK_SIZE + 12..((b - group + 1) * BLOCK_SIZE).min(raw.len())];
                let dst = &mut bytes[start(b) - base..start(b + 1) - base];
                if lz77_into(src, dst) != dst.len() || block_hash(dst) != check[b] {
                    return Err(Error(CHANGED.into()));
                }
            }
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::{block_hash, lz77, lz77_into, Blocks, Content, Title, BLOCK_SIZE, BLOCK_SPAN, PHRASE_COPY};
    use crate::orc::container::DataFile;
    use crate::orc::cp1252::cp1252_to_string;
    use crate::orc::{load_library, test_data, Chapter, LibraryEntry};
    use std::fmt::Write as _;

    /// A topic's text, settings and formatting as plain text, to compare or to take a checksum of.
    fn dump(chapter: &Chapter) -> String {
        let mut text = String::new();
        for p in &chapter.paragraphs {
            let _ = write!(text, "{} {} {} {} {}|", p.align as u8, p.left_indent, p.first_indent, p.space_above, p.table_row);
            for s in chapter.spans(p) {
                let _ = write!(text, "[{} {} {:?}]", s.font, s.link.is_some(), chapter.span_text(s));
            }
            text.push('\n');
        }
        text
    }

    /// FNV-1a: a 64-bit checksum that, unlike `DefaultHasher`, is fixed across Rust versions.
    fn fnv1a(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
    }

    /// Literals, a back-reference, and one that overlaps what it writes (a run), from bytes built
    /// by hand.
    #[test]
    fn lz77_decodes_literals_and_back_references() {
        // Flag bits clear are literals, set are references: four literals, then a reference of
        // distance 4 (stored 3) and length 6 (stored 3), token 0x3003.
        let src = [0b0001_0000, b'a', b'b', b'c', b'd', 0x03, 0x30];
        assert_eq!(lz77(&src, 100), b"abcdabcdab");
        // Distance 1, length 5: "x" then four more copies of the byte before.
        let run = [0b0000_0010, b'x', 0x00, 0x20];
        assert_eq!(lz77(&run, 100), b"xxxxxx");
        // Output stops at the limit, even mid-reference.
        assert_eq!(lz77(&src, 6), b"abcdab");
        // Long enough for the fixed-size copy: 18 literals, then the longest reference.
        let mut long = vec![0];
        long.extend(b"abcdefgh");
        long.push(0);
        long.extend(b"ijklmnop");
        long.extend([0b0000_0100, b'q', b'r', 0x11, 0xF0]); // distance 18, length 18
        let mut out = [0; 64];
        let n = lz77_into(&long, &mut out);
        assert_eq!(&out[..n], b"abcdefghijklmnopqrabcdefghijklmnopqr");
    }

    /// Damaged input stops the output rather than reading out of bounds.
    #[test]
    fn lz77_stops_at_damage() {
        // A reference further back than anything written.
        assert_eq!(lz77(&[0b0000_0010, b'a', 0x05, 0x00], 100), b"a");
        // A reference cut off by the end of the input.
        assert_eq!(lz77(&[0b0000_0010, b'a', 0x00], 100), b"a");
        // A limit far past what the input could expand to is capped, not allocated.
        assert_eq!(lz77(&[0, b'a'], usize::MAX), b"a");
        assert_eq!(lz77(&[], 100), b"");
    }

    /// Phrase references, with and without the space after, among literal bytes.
    #[test]
    fn unphrase_expands_references() {
        let mut title = Title::empty();
        title.phrases = b"theRearden Metal".to_vec();
        title.phrase_offsets = vec![0, 3, 16];
        title.longest_phrase = 13;
        title.phrases.resize(title.phrases.len() + PHRASE_COPY, 0);
        let mut out = Vec::new();
        // n = 1: phrase 0 and a space; n = 2: phrase 1; n = 0x1FF: no such phrase, so only its
        // space; a 0x01 as the last byte is a literal.
        assert_eq!(title.unphrase(&[0x01, 0x01, 0x01, 0x02, b'!', 0x02, 0xFF, 0x01], 30, &mut out), "the Rearden Metal! \x01");
        // Characters that aren't ASCII are converted, whether or not there are references.
        assert_eq!(title.unphrase(b"\x93\x01\x01caf\xE9\x94", 11, &mut out), "“the café”");
        assert_eq!(title.unphrase(b"caf\xE9", 4, &mut out), "café");
        // Text already as long as expanded has no references.
        assert_eq!(title.unphrase(&[0x01, 0x02], 2, &mut out), "\x01\x02");
        // An expanded length too short only means more room is made.
        assert_eq!(title.unphrase(&[0x01, 0x02, 0x01, 0x02, 0x01, 0x02], 7, &mut out), "Rearden MetalRearden MetalRearden Metal");
    }

    /// What `lz77_into` should do, written plainly.
    fn plain_lz77(src: &[u8], limit: usize) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < src.len() {
            let flags = src[i];
            i += 1;
            for bit in 0..8 {
                if i >= src.len() || out.len() >= limit {
                    return out;
                }
                if flags & (1 << bit) == 0 {
                    out.push(src[i]);
                    i += 1;
                    continue;
                }
                if i + 1 >= src.len() {
                    return out;
                }
                let token = usize::from(src[i]) | usize::from(src[i + 1]) << 8;
                i += 2;
                let dist = (token & 0xFFF) + 1;
                if dist > out.len() {
                    return out;
                }
                for _ in 0..((token >> 12) + 3).min(limit - out.len()) {
                    out.push(out[out.len() - dist]);
                }
            }
        }
        out
    }

    /// What `unphrase` should do, written plainly, but leaving the text in Windows-1252.
    fn plain_expand(src: &[u8], expanded_len: usize, phrases: &[Vec<u8>]) -> Vec<u8> {
        if expanded_len <= src.len() {
            return src[..expanded_len].to_vec();
        }
        let mut out = Vec::new();
        let mut i = 0;
        while i < src.len() {
            let b = src[i];
            i += 1;
            if !(1..0x10).contains(&b) || i == src.len() {
                out.push(b);
                continue;
            }
            let n = (usize::from(b) - 1) * 256 + usize::from(src[i]);
            i += 1;
            if let Some(phrase) = phrases.get(n / 2) {
                out.extend_from_slice(phrase);
            }
            if n % 2 == 1 {
                out.push(b' ');
            }
        }
        out
    }

    /// xorshift64: the same numbers every run.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % n
        }
    }

    /// Compressed data whose back-references mostly reach no further back than there is text, `far`
    /// in 1000 of them aside.
    fn compressed(random: &mut Random, groups: usize, far: usize) -> Vec<u8> {
        let mut src = Vec::new();
        let mut written = 0;
        for _ in 0..groups {
            let flags = if written == 0 { 0 } else { random.below(256) as u8 };
            src.push(flags);
            for bit in 0..8 {
                if flags & (1 << bit) == 0 {
                    src.push(random.below(256) as u8);
                    written += 1;
                    continue;
                }
                let reach = if random.below(4) == 0 { 20 } else { 4096 }; // some overlap what they write
                let dist = if random.below(1000) < far { 4096 } else { 1 + random.below(reach.min(written)) };
                let len = 3 + random.below(16);
                src.extend((((len - 3) << 12 | (dist - 1)) as u16).to_le_bytes());
                written += len;
            }
        }
        src
    }

    /// The fast loop, and the careful one that finishes, on sound, damaged and cut-off input.
    #[test]
    fn lz77_matches_the_plain_version() {
        let mut random = Random(0x2026_1221);
        for round in 0..3000 {
            let far = if round % 3 == 0 { 20 } else { 0 };
            let groups = random.below(60);
            let mut src = compressed(&mut random, groups, far);
            src.truncate(src.len().saturating_sub(random.below(12)));
            let limit = random.below(4000);
            let mut out = vec![0xAA; limit];
            let n = lz77_into(&src, &mut out);
            assert_eq!(out[..n], plain_lz77(&src, limit), "{round}");
        }
    }

    #[test]
    fn unphrase_matches_the_plain_version() {
        let mut random = Random(0x2026_1222);
        for count in [0, 1, 300, 1920, 2500] {
            // Around the length that's copied in one go, some longer, some empty. Some are of
            // characters that take 2 or 3 bytes in UTF-8, though none of the CD's are.
            let phrases: Vec<Vec<u8>> = (0..count)
                .map(|k| {
                    let letter = [0xE9, 0x97, b'a' + (k % 26) as u8][(k % 5).min(2)];
                    vec![letter; random.below(if k % 20 == 0 { 80 } else { 19 })]
                })
                .collect();
            let mut title = Title::empty();
            title.phrase_offsets = vec![0];
            for p in &phrases {
                title.add_phrase(p).expect("fits the offsets");
            }
            title.phrases.resize(title.phrases.len() + PHRASE_COPY, 0);
            let mut out = Vec::new();
            for round in 0..1500 {
                let len = random.below(120);
                let most = if round % 2 == 0 { 0x20 } else { 0x100 };
                let src: Vec<u8> = (0..len).map(|_| random.below(most) as u8).collect();
                let claimed = random.below(2000);
                let plain = cp1252_to_string(&plain_expand(&src, claimed, &phrases));
                assert_eq!(title.unphrase(&src, claimed, &mut out), plain, "{count} {round}");
            }
        }
    }

    /// Plain bytes and then the longest phrase, wherever they fall against the end of the room.
    #[test]
    fn unphrase_makes_room_for_plain_bytes_and_a_phrase() {
        let mut title = Title::empty();
        title.phrases = vec![b'p'; 40 + PHRASE_COPY];
        title.phrase_offsets = vec![0, 40];
        title.longest_phrase = 40;
        let src = b"plain..\x01\x01".repeat(6);
        let want = format!("plain..{} ", "p".repeat(40)).repeat(6);
        let mut out = Vec::new();
        for claimed in src.len() + 1..=want.len() {
            assert_eq!(title.unphrase(&src, claimed, &mut out), want, "{claimed}");
        }
    }

    /// A damaged file's record can start anywhere in its block, even past the end of the block's
    /// text. Reading the stream there is an error or nothing, never a panic.
    #[test]
    fn blocks_survive_positions_a_damaged_file_gives() {
        // 24 blocks of literals only: a 12-byte header, then flag bytes of 0, each followed by 8
        // literal bytes. Each decompresses to well under BLOCK_SPAN.
        let mut topic = Vec::new();
        for b in 0..24u8 {
            let mut block = vec![0u8; 12];
            while block.len() + 9 <= BLOCK_SIZE {
                block.push(0);
                block.extend([b; 8]);
            }
            block.resize(BLOCK_SIZE, 0);
            topic.extend(block);
        }
        let path = std::env::temp_dir().join(format!("orc-tui-blocks-{}", std::process::id()));
        std::fs::write(&path, &topic).expect("write blocks");
        let file = std::fs::File::open(&path).expect("open blocks");
        let mut blocks = Blocks::new(&file, 0, topic.len(), true).expect("blocks");
        let pos = |block: usize, off: usize| i32::try_from(block * BLOCK_SPAN + off).expect("position");

        // A record near the end of block 20's span: past all that's decompressed so far.
        let far = blocks.position(pos(20, BLOCK_SPAN - 100)).expect("block 20");
        assert!(far > blocks.base + blocks.bytes.len());
        blocks.forget_before(far);
        assert!(blocks.base > Blocks::FORGET_AFTER, "dropped what was decompressed");
        // The next block's first record is then before what was dropped.
        let back = blocks.position(pos(19, 12)).expect("block 19");
        assert!(back < blocks.base);
        blocks.forget_before(back);
        assert!(blocks.get(back..back + 21).is_err());
        // And a record past the last block's text is past the end of the stream.
        let last = blocks.position(pos(23, BLOCK_SPAN - 100)).expect("block 23");
        assert!(blocks.get(last..last + 21).expect("no error").is_none());
        // Windows can't delete a file that's open.
        drop(blocks);
        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    /// Checksums everything read from OBJ.aaa and CNT.IDX, so any change to the decoded text,
    /// fonts or contents fails here. If the change is meant, update the checksums.
    #[test]
    #[ignore]
    fn the_whole_cd_decodes_unchanged() {
        let (loc, title) = test_data();
        let [mut text, mut topics, mut fonts, mut groups, mut library] = [(); 5].map(|_| String::new());
        for t in &title.topics {
            let _ = writeln!(topics, "{} {:?}", t.number, t.title);
            text.push_str(&dump(&title.text(t.number).expect("text")));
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
        entries(&load_library(&loc, &title).expect("CNT.IDX"), &mut library);
        let sums = [("text", text), ("topics", topics), ("fonts", fonts), ("groups", groups), ("library", library)]
            .map(|(name, s)| (name, fnv1a(&s)));
        let expected = [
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
        let text = title.text(19).expect("text").text;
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
            let chapter = title.text(topic.number).expect("text");
            for para in &chapter.paragraphs {
                // Neighbouring spans with the same target are one link.
                let mut runs: Vec<(u32, String)> = Vec::new();
                let mut prev = None;
                for s in chapter.spans(para) {
                    let text = chapter.span_text(s);
                    match s.link {
                        Some(l) if prev == Some(l) => runs.last_mut().expect("a run").1.push_str(text),
                        Some(l) => runs.push((l, text.to_string())),
                        None => {}
                    }
                    prev = s.link;
                }
                for (link, text) in runs {
                    links += 1;
                    let to = title.link_target(link).expect("read").unwrap_or_else(|| panic!("{:?}: {text:?} leads nowhere", topic.title));
                    let target = texts.entry(to.topic).or_insert_with(|| title.text(to.topic).expect("text"));
                    let para = target.paragraphs.get(to.paragraph).expect("target paragraph");
                    let before: Vec<char> = target.paragraph_text(para).chars().take(to.offset).collect();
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

    /// Reduced memory mode reads the same text and link targets as the stream in memory, and
    /// switching back reads the stream again.
    #[test]
    #[ignore]
    fn reduced_memory_reads_the_same_text() {
        let (_, title) = test_data();
        let texts = |title: &Title| -> Vec<String> { title.topics.iter().map(|t| dump(&title.text(t.number).expect("text"))).collect() };
        let targets = |title: &Title| -> Vec<_> { title.links.keys().map(|&l| title.link_target(l).expect("read")).collect() };
        let (text, links) = (texts(&title), targets(&title));
        assert!(!title.reduced());
        title.set_reduced(true).expect("reduced memory mode");
        assert!(title.reduced());
        assert!(texts(&title) == text, "the same text from OBJ.aaa");
        assert_eq!(targets(&title), links);
        title.set_reduced(false).expect("back to memory");
        assert!(
            matches!(*title.content.read().expect("lock"), Content::Memory(ref s) if s.len() == *title.block_start.last().expect("blocks") as usize)
        );
        assert!(texts(&title) == text, "the same text from the stream read back");
    }

    /// Opening in reduced memory mode indexes the same records as opening normally, without the
    /// stream, and takes the same checksums as switching to it does.
    #[test]
    #[ignore]
    fn opening_in_reduced_memory_indexes_the_same() {
        let (loc, title) = test_data();
        let lean = Title::open(&loc.title, true).expect("open in reduced memory mode");
        assert!(lean.reduced());
        assert_eq!((&lean.block_start, lean.topic_size), (&title.block_start, title.topic_size));
        let records = |t: &Title| -> Vec<_> { t.records.iter().map(|r| (r.commands(), r.text(), r.text_len(), r.table())).collect() };
        assert!(records(&lean) == records(&title), "the same records");
        assert!(lean.topic_start == title.topic_start, "the same topics' records");
        assert!(lean.text_offsets == title.text_offsets, "the same text offsets");
        assert!(lean.topics.iter().map(|t| (t.number, &t.title)).eq(title.topics.iter().map(|t| (t.number, &t.title))));
        let Content::Memory(stream) = &*title.content.read().expect("lock") else { panic!("the stream") };
        let Content::File { check, .. } = &*lean.content.read().expect("lock") else { panic!("reduced") };
        let expected: Vec<u32> = title.block_start.windows(2).map(|w| block_hash(&stream[w[0] as usize..w[1] as usize])).collect();
        assert!(*check == expected, "the same checksums");
        assert!(title.topics.iter().all(|t| dump(&lean.text(t.number).expect("text")) == dump(&title.text(t.number).expect("text"))));
    }

    /// In reduced memory mode, a changed or shortened OBJ.aaa is an error, not garbled text or a
    /// panic. Run on a copy, which is changed while open.
    #[test]
    #[ignore]
    fn reduced_memory_finds_a_changed_file() {
        use std::io::{Seek, SeekFrom, Write};
        let (loc, _) = test_data();
        let dir = std::env::temp_dir().join(format!("orc-tui-reduced-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp folder");
        let copy = dir.join("OBJ.aaa");
        std::fs::copy(&loc.title, &copy).expect("copy OBJ.aaa");
        let title = Title::open(&copy, false).expect("open");
        title.set_reduced(true).expect("reduced memory mode");
        // The chapter with the most records, and where its first block is in the file.
        let i = (0..title.topics.len()).max_by_key(|&i| title.topic_records(i).len()).expect("topics");
        let number = title.topics[i].number;
        assert!(!title.text(number).expect("reads before the change").paragraphs.is_empty());
        let block = title.block_of(title.topic_records(i)[0].start as usize);
        let (topic_at, _) = DataFile::open(&copy).and_then(|mut d| d.data_range("|TOPIC")).expect("|TOPIC");
        let at = topic_at + (block * BLOCK_SIZE) as u64 + 100;
        let mut file = std::fs::OpenOptions::new().write(true).open(&copy).expect("open to write");
        file.seek(SeekFrom::Start(at)).and_then(|_| file.write_all(&[0x55; 64])).expect("overwrite");
        let changed = title.text(number).map(|_| ()).map_err(|e| e.to_string());
        file.set_len(at).expect("shorten");
        let shortened = title.text(number).map(|_| ()).map_err(|e| e.to_string());
        let back = title.set_reduced(false).map_err(|e| e.to_string());
        let reopened = Title::open(&copy, true).map(|_| ()).map_err(|e| e.to_string());
        drop((file, title));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(changed, Err("it has changed since it was opened".into()));
        assert_eq!(shortened, Err("it's shorter than when it was opened".into()));
        assert!(back.is_err(), "can't read the stream back either");
        assert!(reopened.is_err(), "nor open it again");
    }
}
