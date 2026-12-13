//! Reader for the container that is the Objectivism Research CD-ROM's OBJ.aaa: a directory of
//! named internal files (|SYSTEM, |TOPIC, |Phrases, |FONT, the books' .GRP files...).
//!
//! Layout (all little-endian):
//! - header: u32 magic 0x00035F3F, i32 directory_start, i32 first_free_block, i32 entire_file_size
//! - internal file: i32 reserved_space, i32 used_space, u8 flags, then used_space bytes of data
//! - directory: an internal file holding a B-tree (magic 0x293B) whose keys are NUL-terminated
//!   file names and whose values are i32 file offsets. Other internal files are B-trees too, such
//!   as |CONTEXT (`read_btree`).

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error(msg.into()))
}

pub fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
pub fn i16_at(b: &[u8], o: usize) -> i16 {
    u16_at(b, o) as i16
}
pub fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
pub fn i32_at(b: &[u8], o: usize) -> i32 {
    u32_at(b, o) as i32
}

const BTREE_HEADER_SIZE: usize = 38;

pub struct DataFile {
    file: File,
    file_size: u64,
    /// Where the directory's internal file is.
    directory_start: u32,
    directory: BTreeMap<String, u32>,
}

impl DataFile {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|e| Error(format!("cannot open {}: {e}", path.display())))?;
        let file_size = file.metadata()?.len();
        let mut df = DataFile { file, file_size, directory_start: 0, directory: BTreeMap::new() };

        let hdr = df.read_at(0, 16)?;
        if u32_at(&hdr, 0) != 0x0003_5F3F {
            return err("not the Objectivism Research CD-ROM's OBJ.aaa");
        }
        // entire_file_size (offset 12) is the original size; copies with the padding stripped are
        // shorter, which is fine as long as the files being read lie before the cut.
        df.directory_start = u32_at(&hdr, 4);
        df.directory = df.btree_at(df.directory_start, |leaf, pos| {
            let Some(len) = leaf[*pos..].iter().position(|&b| b == 0) else {
                return err("unterminated directory entry");
            };
            let name = String::from_utf8_lossy(&leaf[*pos..*pos + len]).into_owned();
            *pos += len + 1;
            if *pos + 4 > leaf.len() {
                return err("truncated directory entry");
            }
            let offset = u32_at(leaf, *pos);
            *pos += 4;
            Ok((name, offset))
        })?;
        Ok(df)
    }

    /// Internal file name -> offset of its file header.
    pub fn directory(&self) -> &BTreeMap<String, u32> {
        &self.directory
    }

    /// Where the directory and the internal files other than `except` end: the length of the file
    /// they need. Only each file's used space counts, not space reserved after it. Their headers
    /// are read in the order they're in, which on a CD saves seeking back and forth.
    pub fn end_without(&mut self, except: &str) -> Result<u64> {
        let mut starts: Vec<u32> = self.directory.iter().filter(|(name, _)| *name != except).map(|(_, &o)| o).collect();
        starts.push(self.directory_start);
        starts.sort_unstable();
        let mut end = 0;
        for start in starts {
            let header = self.read_at(u64::from(start), 9)?;
            end = end.max(u64::from(start) + 9 + u64::from(u32_at(&header, 4)));
        }
        Ok(end)
    }

    fn offset_of(&self, name: &str) -> Result<u32> {
        match self.directory.get(name) {
            Some(&o) => Ok(o),
            None => err(format!("no internal file named {name}")),
        }
    }

    /// Reads an internal file's full payload.
    pub fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        let (at, len) = self.data_range(name)?;
        self.read_at(at, len)
    }

    /// Where an internal file's payload is in the file, and its length, which a damaged header can't
    /// put past the end of the file.
    pub fn data_range(&mut self, name: &str) -> Result<(u64, u64)> {
        let off = self.offset_of(name)?;
        let header = self.read_at(u64::from(off), 9)?;
        // Both from u32s, so this can't overflow.
        let (at, len) = (u64::from(off) + 9, u64::from(u32_at(&header, 4)));
        if at + len > self.file_size {
            return err("read past end of file");
        }
        Ok((at, len))
    }

    /// The open file, to read from with `read_exact_at`.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// The open file, to read from with `read_exact_at`.
    pub fn into_file(self) -> File {
        self.file
    }

    /// Reads an internal file that is a B-tree. `read_entry` reads one key and value from a leaf
    /// page at `*pos` and moves `*pos` past them.
    pub fn read_btree<K: Ord, V>(
        &mut self,
        name: &str,
        read_entry: impl FnMut(&[u8], &mut usize) -> Result<(K, V)>,
    ) -> Result<BTreeMap<K, V>> {
        let off = self.offset_of(name)?;
        self.btree_at(off, read_entry)
    }

    /// Reads the B-tree whose internal file header is at `file_offset`.
    fn btree_at<K: Ord, V>(
        &mut self,
        file_offset: u32,
        mut read_entry: impl FnMut(&[u8], &mut usize) -> Result<(K, V)>,
    ) -> Result<BTreeMap<K, V>> {
        let header = self.read_at(u64::from(file_offset), 9)?;
        let data = self.read_at(u64::from(file_offset) + 9, u64::from(u32_at(&header, 4)))?;
        // B-tree header (38 bytes): u16 magic 0x293B, u16 page size at 4, i16 root page at 26,
        // i16 number of levels at 32. The fixed-size pages follow it, numbered from 0.
        if data.len() < BTREE_HEADER_SIZE {
            return err("B-tree too small");
        }
        if u16_at(&data, 0) != 0x293B {
            return err("bad B-tree magic");
        }
        let page_size = usize::from(u16_at(&data, 4));
        if page_size < 8 {
            return err("bad B-tree page size");
        }
        let root_page = i16_at(&data, 26);
        let n_levels = i16_at(&data, 32);

        let page = |n: i16| -> Result<&[u8]> {
            let start = BTREE_HEADER_SIZE + usize::try_from(n).map_err(|_| Error("bad B-tree page".into()))? * page_size;
            if start + page_size > data.len() {
                return err("B-tree page out of range");
            }
            Ok(&data[start..start + page_size])
        };

        // Descend from the root to the leftmost leaf: an index page's PreviousPage field
        // (offset 4) is its leftmost child.
        let mut cur = root_page;
        for _ in 1..n_levels {
            cur = i16_at(page(cur)?, 4);
        }

        // Walk the leaf chain. Leaf page: u16 unused, i16 entry count, i16 previous page, i16 next
        // page, then the entries.
        // A damaged file could link the chain in a loop, so no more pages than exist are read.
        let mut out = BTreeMap::new();
        let mut pages_left = (data.len() - BTREE_HEADER_SIZE) / page_size;
        while cur != -1 {
            if pages_left == 0 {
                return err("B-tree leaf pages link in a loop");
            }
            pages_left -= 1;
            let leaf = page(cur)?;
            let entries = i16_at(leaf, 2);
            let mut pos = 8;
            for _ in 0..entries {
                let (key, value) = read_entry(leaf, &mut pos)?;
                out.insert(key, value);
            }
            cur = i16_at(leaf, 6);
        }
        Ok(out)
    }

    fn read_at(&mut self, off: u64, len: u64) -> Result<Vec<u8>> {
        if off + len > self.file_size {
            return err("read past end of file");
        }
        let mut b = vec![0u8; len as usize];
        self.file.seek(SeekFrom::Start(off))?;
        self.file.read_exact(&mut b)?;
        Ok(b)
    }
}

/// Fills `buf` from `file` at `offset`, without using or moving the file's position, so threads
/// can read the same file at once. A file too short to fill it is an `UnexpectedEof` error.
pub fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        // Windows has no read_exact_at, and seek_read may read less than asked.
        let mut done = 0;
        while done < buf.len() {
            match std::os::windows::fs::FileExt::seek_read(file, &mut buf[done..], offset + done as u64) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::read_exact_at;
    use std::io::{ErrorKind, Write};

    #[test]
    fn positional_reads_fill_the_buffer_or_fail_at_the_end() {
        let path = std::env::temp_dir().join(format!("orc-tui-read-at-{}", std::process::id()));
        std::fs::File::create(&path).and_then(|mut f| f.write_all(b"0123456789")).expect("temp file");
        let file = std::fs::File::open(&path).expect("open");
        let mut buf = [0; 4];
        read_exact_at(&file, &mut buf, 3).expect("read inside the file");
        assert_eq!(&buf, b"3456");
        let mut buf = [0; 8];
        let past_end = read_exact_at(&file, &mut buf, 5).map_err(|e| e.kind());
        drop(file);
        let _ = std::fs::remove_file(&path);
        assert_eq!(past_end, Err(ErrorKind::UnexpectedEof));
    }
}
