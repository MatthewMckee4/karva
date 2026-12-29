//! Python source decoding shared by static collection and worker discovery.

use std::io;
use std::sync::LazyLock;

use camino::Utf8Path;
use encoding_rs::BIG5;
use regex::bytes::Regex;

/// Honor explicit source encodings even when the bytes also form valid UTF-8.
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
            "utf8" => {}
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
            _ => return Err(format!("unsupported Python source encoding `{name}`")),
        }
    }
    String::from_utf8(bytes).map_err(|_| "stream did not contain valid UTF-8".into())
}

/// PEP 263 permits line two only after a blank or comment-only first line.
fn cookie(mut bytes: &[u8]) -> Option<&str> {
    static COOKIE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u)coding[:=][ \t]*([-_.a-zA-Z0-9]+)").expect("valid PEP 263 pattern")
    });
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
        if let Some(captures) = COOKIE.captures(&bytes[..end]) {
            return str::from_utf8(captures.get(1)?.as_bytes()).ok();
        }
        let tail = &bytes[end..];
        bytes = tail.strip_prefix(b"\r\n").or_else(|| tail.get(1..))?;
    }
    None
}

/// Python's Big5 excludes web extensions and assigns different characters to
/// some punctuation and the kana block. Decode shared spans in bulk.
fn big5(bytes: &[u8]) -> Option<String> {
    let mut result = String::with_capacity(bytes.len());
    let mut start = 0;
    let mut index = 0;
    while index < bytes.len() {
        let lead = bytes[index];
        if lead.is_ascii() {
            index += 1;
            continue;
        }
        let trail = *bytes.get(index + 1)?;
        let pair = u16::from_be_bytes([lead, trail]);
        if !matches!(trail, 0x40..=0x7e | 0xa1..=0xfe)
            || !matches!(pair, 0xa140..=0xa3bf | 0xa440..=0xc7fc | 0xc940..=0xf9d5)
        {
            return None;
        }
        let special = match pair {
            0xa145 => '•',
            0xa14e => '､',
            0xa1c2 => '‾',
            0xa1e3 => '∼',
            0xa1f2 => '♁',
            0xa1f3 => '☉',
            0xa241 => '／',
            0xa242 => '＼',
            0xa244 => '¥',
            0xa246 => '¢',
            0xa247 => '£',
            0xc6a1..=0xc6fe => "ヾゝゞ々ぁあぃいぅうぇえぉおかがきぎくぐけげこごさざしじすずせぜそぞただちぢっつづてでとどなにぬねのはばぱひびぴふぶぷへべぺほぼぽまみむめもゃやゅゆょよらりるれろゎわゐゑをんァアィイゥウェ".chars().nth(usize::from(pair - 0xc6a1))?,
            0xc740..=0xc77e => "エォオカガキギクグケゲコゴサザシジスズセゼソゾタダチヂッツヅテデトドナニヌネノハバパヒビピフブプヘベペホボポマミムメモャヤュユ".chars().nth(usize::from(pair - 0xc740))?,
            0xc7a1..=0xc7fc => "ョヨラリルレロヮワヰヱヲンヴヵヶДЕЁЖЗИЙКЛМУФХЦЧШЩЪЫЬЭЮЯабвгдеёжзийклмнопрстуфхцчшщъыьэюя①②③④⑤⑥⑦⑧⑨⑩⑴⑵⑶⑷⑸⑹⑺⑻⑼⑽".chars().nth(usize::from(pair - 0xc7a1))?,
            _ => {
                index += 2;
                continue;
            }
        };
        result.push_str(
            &BIG5.decode_without_bom_handling_and_without_replacement(&bytes[start..index])?,
        );
        result.push(special);
        index += 2;
        start = index;
    }
    result.push_str(&BIG5.decode_without_bom_handling_and_without_replacement(&bytes[start..])?);
    Some(result)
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
    fn honors_declaration(#[case] source: &[u8], #[case] suffix: &str) {
        let text = decode(source.to_vec()).expect("valid source");
        assert!(!text.starts_with('\u{feff}'));
        assert!(text.ends_with(suffix), "{text:?}");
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
    #[case(b"# coding: mystery", "unsupported Python source encoding `mystery`")]
    #[case(b"# coding: ascii\n\xc3\xa9", "invalid ASCII source")]
    #[case(b"# coding: big5\n\xa4", "invalid Big5 source")]
    #[case(b"# coding: big5\n\xc8\x40", "invalid Big5 source")]
    fn rejects_invalid_source(#[case] source: &[u8], #[case] expected: &str) {
        assert_eq!(
            decode(source.to_vec()).expect_err("invalid source"),
            expected
        );
    }
}
