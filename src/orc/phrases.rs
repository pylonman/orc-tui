//! Expands a record's text. Common phrases in it are 2-byte references into |Phrases: a byte 0x01..=0x0F
//! and the byte after it form n = (first - 1) * 256 + second, meaning phrase n / 2, plus a space if n is
//! odd. Any other byte is a character in Windows-1252, but for 0, which ends each of the text's strings.

use super::container::{err, Result};
use super::cp1252::{push_utf8, HIGH_UTF8};

/// How many phrases a reference can tell apart: n / 2, for n up to 15 * 256.
const COUNT: usize = 15 * 256 / 2;

/// A phrase up to this long, with its space, is copied as exactly this many bytes, since copying a fixed
/// number of bytes is quicker than copying a varying one. Nearly all of the CD's phrases are this short.
const COPY: usize = 16;

/// How much room to have after a text for expanding the last of it without growing its buffer.
pub(super) const SPARE: usize = COPY;

/// |Phrases, converted to UTF-8.
pub(super) struct Phrases {
    /// The phrases back to back, each with a space after it, then room to copy COPY bytes from any.
    bytes: Vec<u8>,
    /// Each phrase's start in `bytes` and its length without the space. Those the file doesn't have are
    /// empty, with only the space.
    entries: Box<[(u16, u16); COUNT]>,
}

impl Default for Phrases {
    fn default() -> Phrases {
        let mut bytes = vec![0; COPY];
        bytes[0] = b' ';
        Phrases { bytes, entries: Box::new([(0, 0); COUNT]) }
    }
}

impl Phrases {
    /// From the phrases in Windows-1252, in order.
    pub(super) fn new<'a>(phrases: impl Iterator<Item = &'a [u8]>) -> Result<Phrases> {
        let mut out = Phrases::default();
        out.bytes.truncate(1);
        for (entry, phrase) in out.entries.iter_mut().zip(phrases) {
            // None of the CD's has a 0, and expanding relies on it: that would end a string.
            if phrase.contains(&0) {
                return err("bad phrase");
            }
            let start = out.bytes.len();
            push_utf8(&mut out.bytes, phrase);
            // The CD's phrases are 14 KB. Only a damaged file's could be too long for a u16.
            let (Ok(at), Ok(len)) = (u16::try_from(start), u16::try_from(out.bytes.len() - start)) else {
                return err("|Phrases too large");
            };
            *entry = (at, len);
            out.bytes.push(b' ');
        }
        out.bytes.resize(out.bytes.len() + COPY, 0);
        Ok(out)
    }
}

/// A record's text, read a string at a time.
pub(super) struct Text<'a> {
    src: &'a [u8],
    pos: usize,
    /// None if it has no references.
    phrases: Option<&'a Phrases>,
}

impl<'a> Text<'a> {
    /// `expanded_len` is the text's length once expanded, one byte to a character. Text that's already
    /// that long has no references.
    pub(super) fn new(src: &'a [u8], expanded_len: usize, phrases: &'a Phrases) -> Text<'a> {
        if expanded_len <= src.len() {
            Text { src: &src[..expanded_len], pos: 0, phrases: None }
        } else {
            Text { src, pos: 0, phrases: Some(phrases) }
        }
    }

    pub(super) fn at_end(&self) -> bool {
        self.pos >= self.src.len()
    }

    /// Adds the next string to `out`, in UTF-8. There's nothing to add at the end of the text.
    ///
    /// For speed, plain bytes are added 8 at a time and phrases COPY at a time, even when fewer are
    /// needed, and the extra ones taken off again.
    pub(super) fn next_string(&mut self, out: &mut Vec<u8>) {
        let src = self.src;
        let Some(phrases) = self.phrases else {
            let rest = &src[self.pos..];
            let len = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
            push_utf8(out, &rest[..len]);
            self.pos = (self.pos + len + 1).min(src.len());
            return;
        };
        let mut i = self.pos;
        while i < src.len() {
            // The bytes up to the next that isn't copied as it is, 8 at a time.
            if let Some(next) = src[i..].first_chunk::<8>() {
                let plain = plain_bytes(u64::from_le_bytes(*next));
                let len = out.len() + plain;
                out.extend_from_slice(next);
                out.truncate(len);
                i += plain;
                if plain == 8 {
                    continue;
                }
            }
            let b = src[i];
            i += 1;
            if b == 0 {
                break;
            }
            if b >= 0x80 {
                let (utf8, len) = HIGH_UTF8[usize::from(b - 0x80)];
                out.extend_from_slice(&utf8[..usize::from(len)]);
            } else if b >= 0x10 || i == src.len() {
                out.push(b);
            } else {
                let n = usize::from(b - 1) * 256 + usize::from(src[i]);
                i += 1;
                let (start, len) = phrases.entries[n / 2];
                let (start, len) = (usize::from(start), usize::from(len) + n % 2);
                if len <= COPY {
                    let end = out.len() + len;
                    let chunk: &[u8; COPY] = phrases.bytes[start..start + COPY].try_into().expect("COPY bytes");
                    out.extend_from_slice(chunk);
                    out.truncate(end);
                } else {
                    out.extend_from_slice(&phrases.bytes[start..start + len]);
                }
            }
        }
        self.pos = i;
    }
}

/// How many of 8 bytes, the first of them lowest in `word`, come before the first that isn't copied as it
/// is: under 0x10 (the end of a string, or a phrase reference), or 0x80 up (not ASCII).
fn plain_bytes(word: u64) -> usize {
    const HIGH: u64 = 0x8080_8080_8080_8080;
    const EACH: u64 = 0x0101_0101_0101_0101;
    // This tests all eight bytes at once, with the answer for each in its high bit.
    let small = !((word | HIGH) - EACH * 0x10);
    ((small | word) & HIGH).trailing_zeros() as usize / 8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orc::cp1252::cp1252_to_string;

    fn phrases(list: &[Vec<u8>]) -> Phrases {
        Phrases::new(list.iter().map(Vec::as_slice)).expect("good phrases")
    }

    /// Every string of a text, each with a 0 after it, but for one cut off by the end.
    fn strings(src: &[u8], expanded_len: usize, phrases: &Phrases) -> Vec<String> {
        let mut text = Text::new(src, expanded_len, phrases);
        let mut out = Vec::new();
        while !text.at_end() {
            let mut s = Vec::new();
            text.next_string(&mut s);
            out.push(String::from_utf8(s).expect("UTF-8"));
        }
        out
    }

    /// Phrase references, with and without the space after, among literal bytes.
    #[test]
    fn references_expand() {
        let p = phrases(&[b"the".to_vec(), b"Rearden Metal".to_vec()]);
        // n = 1: phrase 0 and a space; n = 2: phrase 1; n = 0x1FF: no such phrase, so only its
        // space; a 0x01 as the last byte is a literal.
        assert_eq!(strings(&[0x01, 0x01, 0x01, 0x02, b'!', 0x02, 0xFF, 0x01], 30, &p), ["the Rearden Metal! \x01"]);
        // A 0 ends a string, unless it's a reference's second byte.
        assert_eq!(strings(b"a\0\0\x01\x00b\0c", 30, &p), ["a", "", "theb", "c"]);
        // Characters that aren't ASCII are converted, whether or not there are references.
        assert_eq!(strings(b"\x93\x01\x01caf\xE9\x94", 11, &p), ["\u{201C}the caf\u{E9}\u{201D}"]);
        assert_eq!(strings(b"caf\xE9\0x", 6, &p), ["caf\u{E9}", "x"]);
        // Text already as long as expanded has no references.
        assert_eq!(strings(&[0x01, 0x02], 2, &p), ["\x01\x02"]);
    }

    #[test]
    fn a_phrase_with_a_zero_is_an_error() {
        assert!(Phrases::new([b"a\0b".as_slice()].into_iter()).is_err());
    }

    /// What expanding should give, written plainly, but leaving the text in Windows-1252.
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

    #[test]
    fn expanding_matches_the_plain_version() {
        // xorshift64: the same numbers every run.
        let mut state = 0x2026_1222_u64;
        let mut below = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as usize % n
        };
        for count in [0, 1, 300, 1920] {
            // Around the length that's copied in one go, some longer, some empty. Some are of
            // characters that take 2 or 3 bytes in UTF-8, though none of the CD's are.
            let list: Vec<Vec<u8>> = (0..count)
                .map(|k| vec![[0xE9, 0x97, b'a' + (k % 26) as u8][(k % 5).min(2)]; below(if k % 20 == 0 { 80 } else { 19 })])
                .collect();
            let p = phrases(&list);
            for round in 0..1500 {
                let most = if round % 2 == 0 { 0x20 } else { 0x100 };
                let src: Vec<u8> = (0..below(120)).map(|_| below(most) as u8).collect();
                let claimed = below(2000);
                let plain = plain_expand(&src, claimed, &list);
                let mut want: Vec<String> = plain.split(|&b| b == 0).map(cp1252_to_string).collect();
                let got = strings(&src, claimed, &p);
                // A 0 at the very end has no string after it.
                if got.len() < want.len() {
                    assert_eq!(want.pop().as_deref(), Some(""));
                }
                assert_eq!(got, want, "{count} {round}");
            }
        }
    }
}
