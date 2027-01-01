//! Decompresses topic blocks and the phrase table. They're compressed with LZ77, which replaces text
//! that came before with a reference back to it.
//!
//! The data is a series of groups: a flag byte, then one item for each of its bits, lowest first. A
//! clear bit means a literal byte. A set bit means a 2-byte back-reference: 12 bits for how far back
//! to copy from, less 1, and 4 bits for how many bytes to copy, less 3.

use super::container::u16_at;

/// Decompresses `src`, up to `limit` bytes.
pub(super) fn lz77(src: &[u8], limit: usize) -> Vec<u8> {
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
pub(super) fn lz77_into(src: &[u8], out: &mut [u8]) -> usize {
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

#[cfg(test)]
mod tests {
    use super::{lz77, lz77_into};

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
}
