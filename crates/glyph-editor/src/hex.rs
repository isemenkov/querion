//! The hex dump binary files open as, in the layout of `hexdump -C`:
//! an 8-digit offset, two groups of 8 bytes and the bytes as ASCII.

use std::fmt::Write as _;

use glyph_core::{Rope, RopeBuilder};

/// The experiment that opens binary files as their dump.
pub const EXPERIMENT: &str = "hex";

/// The largest file shown as a dump, in bytes.
pub const HEX_LIMIT: u64 = 32 * 1024 * 1024;

/// Bytes on one row of the dump.
pub const ROW_BYTES: usize = 16;

/// Chars on one row of the dump, without its line break.
pub const ROW_WIDTH: usize = 78;

const BATCH_ROWS: usize = 1024;
const DIGITS: &[u8; 16] = b"0123456789abcdef";

/// `bytes` as rows of 16, each ending in `\n`; a short last row is padded
/// with spaces to the full width. No bytes give an empty text.
#[must_use]
pub fn dump(bytes: &[u8]) -> Rope {
    let batch_len = BATCH_ROWS * (ROW_WIDTH + 1);
    let mut builder = RopeBuilder::new();
    let mut batch = String::with_capacity(batch_len);
    for (index, row) in bytes.chunks(ROW_BYTES).enumerate() {
        push_row(&mut batch, index * ROW_BYTES, row);
        if batch.len() >= batch_len {
            builder.append(&batch);
            batch.clear();
        }
    }
    builder.append(&batch);
    builder.finish()
}

fn push_row(out: &mut String, offset: usize, row: &[u8]) {
    write!(out, "{offset:08x}  ").unwrap_or_else(|_| unreachable!("writing to a String"));
    for column in 0..ROW_BYTES {
        if column == ROW_BYTES / 2 {
            out.push(' ');
        }
        match row.get(column) {
            Some(&byte) => {
                out.push(char::from(DIGITS[usize::from(byte >> 4)]));
                out.push(char::from(DIGITS[usize::from(byte & 0xf)]));
                out.push(' ');
            }
            None => out.push_str("   "),
        }
    }
    out.push_str(" |");
    out.extend(row.iter().map(|&byte| {
        if (0x20..=0x7e).contains(&byte) {
            char::from(byte)
        } else {
            '.'
        }
    }));
    out.push('|');
    out.extend(std::iter::repeat_n(' ', ROW_BYTES - row.len()));
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn rows(bytes: &[u8]) -> Vec<String> {
        dump(bytes).to_string().lines().map(str::to_owned).collect()
    }

    #[test]
    fn no_bytes_give_no_rows() {
        assert_eq!(dump(&[]).len_chars(), 0);
    }

    #[test]
    fn rows_follow_hexdump() {
        let elf = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0";
        assert_eq!(
            rows(elf),
            ["00000000  7f 45 4c 46 02 01 01 00  00 00 00 00 00 00 00 00  |.ELF............|"]
        );
        assert_eq!(
            rows(b"a"),
            ["00000000  61                                                |a|               "]
        );
        assert_eq!(
            rows(b"abcdefghijklmno"),
            ["00000000  61 62 63 64 65 66 67 68  69 6a 6b 6c 6d 6e 6f     |abcdefghijklmno| "]
        );
        assert_eq!(
            rows(b"abcdefghijklmnopq"),
            [
                "00000000  61 62 63 64 65 66 67 68  69 6a 6b 6c 6d 6e 6f 70  |abcdefghijklmnop|",
                "00000010  71                                                |q|               ",
            ]
        );
        let two = rows(&[0xff; 32]);
        assert_eq!(two.len(), 2);
        assert!(two[1].starts_with("00000010  ff ff"));
        assert!(
            dump(b"abc")
                .to_string()
                .ends_with(&format!("|abc|{}\n", " ".repeat(13)))
        );
    }

    #[test]
    fn only_printable_ascii_shows_as_itself() {
        let all: Vec<u8> = (0..=255).collect();
        let shown: String = rows(&all)
            .iter()
            .map(|row| row[61..77].to_owned())
            .collect();
        let expected: String = (0..=255_u8)
            .map(|byte| {
                if byte == b' ' || byte.is_ascii_graphic() {
                    char::from(byte)
                } else {
                    '.'
                }
            })
            .collect();
        assert_eq!(shown, expected);
    }

    #[test]
    fn the_last_row_has_its_offset() {
        let last = rows(&vec![0; 1000]).pop().unwrap_or_default();
        assert!(last.starts_with("000003e0  00"), "{last}");
    }

    fn parse(row: &str) -> Vec<u8> {
        let hex = &row[10..59];
        hex.split_whitespace()
            .map(|pair| u8::from_str_radix(pair, 16).unwrap_or_else(|err| panic!("{pair}: {err}")))
            .collect()
    }

    proptest! {
        #[test]
        fn the_dump_holds_every_byte(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
            let rows = rows(&bytes);
            prop_assert_eq!(rows.len(), bytes.len().div_ceil(ROW_BYTES));
            for (index, row) in rows.iter().enumerate() {
                prop_assert_eq!(row.chars().count(), ROW_WIDTH);
                prop_assert_eq!(&row[..8], format!("{:08x}", index * ROW_BYTES));
            }
            let back: Vec<u8> = rows.iter().flat_map(|row| parse(row)).collect();
            prop_assert_eq!(back, bytes);
        }
    }
}
