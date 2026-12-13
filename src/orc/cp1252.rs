//! Windows-1252 text. All of the CD's text is Windows-1252 (code page 1252, "Western European"),
//! the standard encoding of English-language Windows: paragraphs' text, the phrases it is
//! compressed with (|Phrases), topic titles, and the labels in CNT.IDX. The program works in
//! UTF-8, so text is converted as it is read.
//!
//! Windows-1252 has one byte per character:
//! - 0x00-0x7F are ASCII, which UTF-8 shares.
//! - 0xA0-0xFF are the same as Latin-1 (ISO 8859-1): U+00A0-U+00FF (accented letters, ©, °...).
//! - 0x80-0x9F, control codes in Latin-1, are typographic characters in Windows-1252: curly quotes,
//!   en and em dashes, the ellipsis, the bullet, the euro sign and a few letters such as Œ and Š.
//!   Five of them (0x81, 0x8D, 0x8F, 0x90, 0x9D) are undefined and become U+FFFD (�).

/// Windows-1252 to UTF-8.
pub(super) fn cp1252_to_string(bytes: &[u8]) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_latin1_map_directly() {
        assert_eq!(cp1252_to_string(b"Atlas Shrugged"), "Atlas Shrugged");
        assert_eq!(cp1252_to_string(b"caf\xE9 \xA9 \xB0 \xFF"), "café © ° ÿ");
    }

    #[test]
    fn bytes_0x80_to_0x9f_are_typographic_characters() {
        assert_eq!(
            cp1252_to_string(b"\x93Who is John Galt?\x94 \x96 \x97 \x85 \x92 \x95 \x80 \x8C"),
            "\u{201C}Who is John Galt?\u{201D} \u{2013} \u{2014} \u{2026} \u{2019} \u{2022} \u{20AC} \u{0152}"
        );
    }

    #[test]
    fn undefined_bytes_become_replacement_characters() {
        assert_eq!(cp1252_to_string(b"a\x81b\x8D\x8F\x90\x9Dc"), "a\u{FFFD}b\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}c");
    }

    #[test]
    fn push_appends() {
        let mut s = String::from("ab");
        push_cp1252(&mut s, b"c\xE9");
        assert_eq!(s, "abc\u{E9}");
    }
}
