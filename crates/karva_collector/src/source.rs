//! Python source decoding shared by static collection and worker discovery.

use std::io;

use camino::Utf8Path;

/// Honor supported declarations and retain UTF-8 for unfamiliar encodings.
/// Only built-in decoders are used, so discovery never imports Python codecs.
pub fn read_python_source(path: &Utf8Path) -> io::Result<String> {
    decode(fs_err::read(path)?).map_err(|reason| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("failed to read from file `{path}`: {reason}"),
        )
    })
}

fn decode(mut bytes: Vec<u8>) -> Result<String, String> {
    let bom = bytes.starts_with(b"\xef\xbb\xbf");
    if bom {
        bytes.drain(..3);
    }
    if let Some(name) = cookie(&bytes) {
        let encoding = name.to_ascii_lowercase().replace('_', "-");
        match encoding.as_str() {
            "utf-8" | "utf-8-sig" => {}
            _ if bom => return Err(format!("UTF-8 BOM conflicts with encoding `{name}`")),
            "utf8" | "utf" | "u8" | "csutf8" | "utf8-ucs2" | "utf8-ucs4" | "cp65001" => {}
            "latin-1" | "latin1" | "iso-8859-1" | "iso8859-1" | "l1" => {
                return Ok(bytes.into_iter().map(char::from).collect());
            }
            "ascii" | "us-ascii" => {
                if !bytes.is_ascii() {
                    return Err("invalid ASCII source".into());
                }
            }
            "big5" | "big5-tw" | "csbig5" => {
                return big5(&bytes).ok_or_else(|| "invalid Big5 source".into());
            }
            // Preserve the old UTF-8 read for unfamiliar declarations. ASCII
            // fixtures often name codecs that discovery doesn't need to load.
            _ => {
                let name = name.to_owned();
                return String::from_utf8(bytes)
                    .map_err(|_| format!("unsupported Python source encoding `{name}`"));
            }
        }
    }
    String::from_utf8(bytes).map_err(|_| "stream did not contain valid UTF-8".into())
}

/// PEP 263 permits line two only after a blank or comment-only first line.
fn cookie(mut bytes: &[u8]) -> Option<&str> {
    for _ in 0..2 {
        while let [b' ' | b'\t' | 0x0c, rest @ ..] = bytes {
            bytes = rest;
        }
        if !matches!(bytes.first()?, b'#' | b'\r' | b'\n') {
            return None;
        }
        let end = bytes
            .iter()
            .position(|b| matches!(b, b'\r' | b'\n'))
            .unwrap_or(bytes.len());
        if let Some(name) = encoding_name(&bytes[..end]) {
            return Some(name);
        }
        let tail = &bytes[end..];
        bytes = tail.strip_prefix(b"\r\n").or_else(|| tail.get(1..))?;
    }
    None
}

/// Search the comment as bytes because it may itself contain non-UTF-8 text.
fn encoding_name(line: &[u8]) -> Option<&str> {
    let width = b"coding:".len();
    for (index, marker) in line.windows(width).enumerate() {
        if marker != b"coding:" && marker != b"coding=" {
            continue;
        }
        let mut rest = &line[index + width..];
        while let [b' ' | b'\t', tail @ ..] = rest {
            rest = tail;
        }
        let len = rest
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            .count();
        if len != 0 {
            return str::from_utf8(&rest[..len]).ok();
        }
    }
    None
}

fn big5(bytes: &[u8]) -> Option<String> {
    let mut result = String::with_capacity(bytes.len());
    let mut input = bytes.iter().copied();
    while let Some(lead) = input.next() {
        result.push(if lead.is_ascii() {
            char::from(lead)
        } else {
            big5_pair(lead, input.next()?)?
        });
    }
    Some(result)
}

/// Each non-ASCII lead byte indexes a row of consecutive Big5 trail positions.
/// The next row's offset bounds the current row, including empty and partial
/// rows. Verify with `uv run scripts/generate_big5.py --check`.
fn big5_pair(lead: u8, trail: u8) -> Option<char> {
    const TABLE: &[u8] = include_bytes!("big5.bin");
    // One little-endian u16 offset per high byte plus the end sentinel.
    const ROWS: usize = 0x100 - 0x80;
    let (offsets, values) = TABLE.split_at((ROWS + 1) * 2);
    let row = usize::from(lead - 0x80);
    let offset = |i: usize| usize::from(u16::from_le_bytes([offsets[2 * i], offsets[2 * i + 1]]));
    let column = match trail {
        0x40..=0x7e => trail - 0x40,
        0xa1..=0xfe => (0x7f - 0x40) + (trail - 0xa1),
        _ => return None,
    };
    let index = offset(row) + usize::from(column);
    if index >= offset(row + 1) {
        return None;
    }
    char::from_u32(u32::from(u16::from_le_bytes([
        values[2 * index],
        values[2 * index + 1],
    ])))
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::decode;

    #[rstest]
    #[case(
        b"#!/bin/sh\r\n\t# encoding=ISO_8859_1\r\n'\x80\xc3\xa9'",
        "'\u{80}Ã©'"
    )]
    #[case(b"\r# coding: latin-1\r'\xdf'", "'ß'")]
    #[case(
        b"# coding: big5\n'\xa4\x40\xa1\x45\xc6\xa1\xc7\xfc\xa4\xa4'",
        "'一•ヾ⑽中'"
    )]
    #[case(b"\xef\xbb\xbf# coding: UTF_8\n'\xc3\xa9'", "'é'")]
    #[case(b"# coding: shift_jis\n'\xc3\xa9'", "'é'")]
    #[case(b"# coding: utf\n'\xc3\xa9'", "'é'")]
    #[case(b"# coding: cp65001\n'\xc3\xa9'", "'é'")]
    #[case(b"# coding: big5\n'\xf9\xd5'", "'龘'")]
    fn honors_declaration(#[case] source: &[u8], #[case] suffix: &str) {
        let text = decode(source.to_vec()).expect("valid source");
        assert!(!text.starts_with('\u{feff}'));
        assert!(text.ends_with(suffix), "{text:?}");
    }

    #[rstest]
    fn preserves_utf8_for_other_declarations(
        #[values("cp1252", "shift_jis", "mystery", "utf", "cp65001")] name: &str,
    ) {
        let source = format!("# coding: {name}\ndef test_example(): pass\n");
        assert_eq!(decode(source.as_bytes().to_vec()), Ok(source));
    }

    #[rstest]
    #[case(b"x = 1\n# coding: latin1\n\xff", "stream did not contain valid UTF-8")]
    #[case(
        b"# comment\n\n# coding: latin1\n\xff",
        "stream did not contain valid UTF-8"
    )]
    #[case(
        b"\xef\xbb\xbf# coding: latin1",
        "UTF-8 BOM conflicts with encoding `latin1`"
    )]
    #[case(
        b"# coding: mystery\n\xff",
        "unsupported Python source encoding `mystery`"
    )]
    #[case(b"# coding: utf\n\xff", "stream did not contain valid UTF-8")]
    #[case(b"# coding: cp65001\n\xff", "stream did not contain valid UTF-8")]
    #[case(
        b"\xef\xbb\xbf# coding: cp1252",
        "UTF-8 BOM conflicts with encoding `cp1252`"
    )]
    #[case(b"# coding: ascii\n\xc3\xa9", "invalid ASCII source")]
    #[case(b"# coding: big5\n\xa4", "invalid Big5 source")]
    #[case(b"# coding: big5\n\xc8\x40", "invalid Big5 source")]
    #[case(b"# coding: big5\n\xf9\xd6", "invalid Big5 source")]
    #[case(b"# coding: big5\n\xa1\x7f", "invalid Big5 source")]
    #[case(
        b"# coding: cp1252\n\x80",
        "unsupported Python source encoding `cp1252`"
    )]
    fn rejects_invalid_source(#[case] source: &[u8], #[case] expected: &str) {
        assert_eq!(
            decode(source.to_vec()).expect_err("invalid source"),
            expected
        );
    }
}
