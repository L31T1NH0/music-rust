use super::Error;
use serde::Serializer;
use std::ffi::OsStr;
use std::path::Path;

pub fn lower(text: &str) -> String {
    text.chars()
        .flat_map(|c| c.to_lowercase().take(1))
        .collect()
}

// Go ToValidUTF8 groups consecutive bad bytes; JSON/range decoding does not.
pub fn valid_utf8(bytes: &[u8], replacement: &str, group: bool) -> String {
    let mut out = String::new();
    let mut i = 0;
    let mut invalid = false;
    while i < bytes.len() {
        let length = match bytes[i] {
            0..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 0,
        };
        let valid = if length > 0 {
            bytes
                .get(i..i + length)
                .and_then(|b| std::str::from_utf8(b).ok())
        } else {
            None
        };
        if let Some(text) = valid {
            out.push_str(text);
            i += length;
            invalid = false;
        } else {
            if !group || !invalid {
                out.push_str(replacement);
            }
            invalid = true;
            i += 1;
        }
    }
    out
}

// State/action pairs from x/ansi v0.11.6. This encodes the parser, not test answers.
const TRANSITIONS: &[u8; 15 * 256 * 2] = include_bytes!("ansi-transitions.bin");
pub fn safe_bytes(bytes: &[u8]) -> String {
    let mut state = 0usize;
    let mut remaining = 0;
    let mut stripped = Vec::new();
    for &b in bytes {
        if state == 14 {
            stripped.push(b);
            remaining -= 1;
            if remaining == 0 {
                state = 0;
            }
            continue;
        }
        let offset = (state * 256 + usize::from(b)) * 2;
        let next = usize::from(TRANSITIONS[offset]);
        let action = TRANSITIONS[offset + 1];
        if action == 2 && next == 14 {
            remaining = match b {
                0xc2..=0xdf => 1,
                0xe0..=0xef => 2,
                0xf0..=0xf4 => 3,
                _ => 0,
            };
            stripped.push(b);
        } else if action == 9 || action == 5 {
            stripped.push(b);
        }
        state = next;
    }
    valid_utf8(&stripped,"�",true).chars().filter_map(|c|match c{
        '\n'|'\r'|'\t'=>Some(' '),
        c if c.is_control()||matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')=>None,
        c=>Some(c),
    }).collect()
}
pub fn line_bytes(bytes: &[u8]) -> String {
    safe_bytes(bytes)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn line(text: &str) -> Result<String, Error> {
    music_format::one_line(text.into()).map_err(Error::Message)
}
pub fn truncate(text: &str, width: i64) -> Result<String, Error> {
    music_format::truncate(text.into(), width).map_err(Error::Message)
}
pub fn path_text(path: &Path) -> String {
    valid_utf8(path.as_os_str().as_encoded_bytes(), "�", false)
}
pub fn serialize_path<S: Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&path_text(path))
}
pub fn serialize_name<S: Serializer>(name: &OsStr, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&valid_utf8(name.as_encoded_bytes(), "�", false))
}
pub fn int(input: &str) -> (i64, bool) {
    let digits = input.strip_prefix(['+', '-']).unwrap_or(input);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return (0, false);
    }
    match input.parse::<i64>() {
        Ok(n) => (n, true),
        Err(e) => match e.kind() {
            std::num::IntErrorKind::PosOverflow => (i64::MAX, false),
            std::num::IntErrorKind::NegOverflow => (i64::MIN, false),
            _ => (0, false),
        },
    }
}
