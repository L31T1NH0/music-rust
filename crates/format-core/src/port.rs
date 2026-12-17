//! Pure formatting and selection helpers, characterized against format.go.
#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fmt::Write;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

const MAX_SELECTION: usize = 100;

// Go's strings.TrimSpace uses Unicode White_Space, as does char::is_whitespace.
fn parse_int(input: &str) -> Option<i64> {
    let digits = input.strip_prefix(['+', '-']).unwrap_or(input);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    input.parse().ok()
}

// Preserve strconv.Quote (%q) in Portuguese errors, including control escapes.
fn go_quote(input: &str) -> String {
    let mut out = String::from("\"");
    for c in input.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            c if c < ' ' || c == '\x7f' => {
                let _ = write!(out, "\\x{:02x}", u32::from(c));
            }
            c if c != ' '
                && matches!(
                    c.general_category(),
                    GeneralCategory::Control
                        | GeneralCategory::Format
                        | GeneralCategory::Unassigned
                        | GeneralCategory::PrivateUse
                        | GeneralCategory::SpaceSeparator
                        | GeneralCategory::LineSeparator
                        | GeneralCategory::ParagraphSeparator
                ) =>
            {
                let code = u32::from(c);
                if code < 0x10000 {
                    let _ = write!(out, "\\u{code:04x}");
                } else {
                    let _ = write!(out, "\\U{code:08x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Parse one-based user choices into zero-based indices in their original order.
pub fn parse_selection(choice: String, max_idx: i64) -> Result<Vec<i64>, String> {
    let choice = choice.trim();
    if choice.is_empty() {
        return Err("informe uma seleção".into());
    }
    if max_idx < 1 {
        return Err("não há itens para selecionar".into());
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw_part in choice.split(',') {
        let part = raw_part.trim();
        if part.is_empty() {
            return Err("seleção vazia entre vírgulas".into());
        }
        if part.contains('-') {
            let invalid = || format!("intervalo inválido: {}", go_quote(part));
            if part.matches('-').count() != 1 {
                return Err(invalid());
            }
            let (first, last) = part.split_once('-').ok_or_else(invalid)?;
            let first = parse_int(first.trim()).ok_or_else(invalid)?;
            let last = parse_int(last.trim()).ok_or_else(invalid)?;
            if first < 1 || last < 1 || first > max_idx || last > max_idx {
                return Err(format!("intervalo fora de 1–{max_idx}: {}", go_quote(part)));
            }
            if first > last {
                return Err(format!("intervalo decrescente: {}", go_quote(part)));
            }
            // Go checks the full interval before deduplication.
            let count = last - first + 1;
            if count > MAX_SELECTION as i64 || out.len() + count as usize > MAX_SELECTION {
                return Err(format!("selecione no máximo {MAX_SELECTION} itens por vez"));
            }
            for item in first..=last {
                if seen.insert(item - 1) {
                    out.push(item - 1);
                }
            }
        } else {
            let item =
                parse_int(part).ok_or_else(|| format!("item inválido: {}", go_quote(part)))?;
            if item < 1 || item > max_idx {
                return Err(format!("item fora de 1–{max_idx}: {item}"));
            }
            if seen.contains(&(item - 1)) {
                continue;
            }
            if out.len() == MAX_SELECTION {
                return Err(format!("selecione no máximo {MAX_SELECTION} itens por vez"));
            }
            seen.insert(item - 1);
            out.push(item - 1);
        }
    }
    Ok(out)
}

pub fn looks_like_selection(input: String) -> Result<bool, String> {
    let input = input.to_lowercase();
    let input = input.trim();
    if input.is_empty() {
        return Ok(false);
    }
    let input = input.strip_prefix('d').map_or(input, str::trim);
    Ok(input.chars().all(|c| {
        matches!(c, ',' | '-')
            || c.is_whitespace()
            || c.general_category() == GeneralCategory::DecimalNumber
    }))
}

pub fn fmt_duration(seconds: f64) -> Result<String, String> {
    if seconds <= 0.0 {
        return Ok("—".into());
    }
    // Match Go's float-to-int conversion on the existing Linux amd64 target.
    let total = if !seconds.is_finite() || seconds >= 2_f64.powi(63) {
        i64::MIN
    } else {
        seconds as i64
    };
    Ok(format!("{}:{:02}", total / 60, total % 60))
}

pub fn safe_text(text: String) -> Result<String, String> {
    struct Text(String);
    impl vte::Perform for Text {
        fn print(&mut self, c: char) {
            if !c.is_control()
                && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                self.0.push(c);
            }
        }
        fn execute(&mut self, byte: u8) {
            if matches!(byte, b'\n' | b'\r' | b'\t') {
                self.0.push(' ');
            }
        }
    }
    let mut output = Text(String::new());
    vte::Parser::new().advance(&mut output, text.as_bytes());
    Ok(output.0)
}

pub fn one_line(text: String) -> Result<String, String> {
    Ok(safe_text(text)?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" "))
}

// Match displaywidth's first-scalar rule, instead of folding whole-string ligatures.
fn grapheme_width(grapheme: &str, east_asian: bool) -> usize {
    let mut chars = grapheme.chars();
    let Some(first) = chars.next() else {
        return 0;
    };
    if first.is_ascii() {
        return usize::from(!first.is_control());
    }
    if chars.next() == Some('\u{fe0f}') || matches!(first, '\u{1f1e6}'..='\u{1f1ff}') {
        return 2;
    }
    let width = first.width().unwrap_or(0);
    // unicode-width's CJK policy excludes ambiguous letters; Go includes them.
    if east_asian && width > 0 {
        width.max(usize::from(
            east_asian_width::east_asian_width((u32::from(first), true)).as_u8(),
        ))
    } else {
        width
    }
}

pub fn truncate(text: String, width: i64) -> Result<String, String> {
    let east_asian = std::env::var("RUNEWIDTH_EASTASIAN")
        .is_ok_and(|value| matches!(value.as_str(), "1" | "t" | "T" | "TRUE" | "true" | "True"));
    truncate_with_mode(text, width, east_asian)
}

fn truncate_with_mode(text: String, width: i64, east_asian: bool) -> Result<String, String> {
    let text = one_line(text)?;
    if width <= 0 {
        return Ok(String::new());
    }
    let text_width: usize = text
        .graphemes(true)
        .map(|g| grapheme_width(g, east_asian))
        .sum();
    if text_width as u64 <= width as u64 {
        return Ok(text);
    }
    if width == 1 {
        return Ok("…".into());
    }
    let mut used = 0;
    let mut out = String::new();
    for grapheme in text.graphemes(true) {
        used += grapheme_width(grapheme, east_asian) as i64;
        if used > width - if east_asian { 2 } else { 1 } {
            break;
        }
        out.push_str(grapheme);
    }
    out.push('…');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn east_asian_width_matches_recorded_go_cases() -> Result<(), Box<dyn std::error::Error>> {
        for line in include_str!("../east-asian-cases.jsonl").lines() {
            let case: serde_json::Value = serde_json::from_str(line)?;
            let text = case["args"][0].as_str().ok_or("missing text")?;
            let width = case["args"][1].as_i64().ok_or("missing width")?;
            let expected = case["ok"].as_str().ok_or("missing result")?;
            assert_eq!(
                truncate_with_mode(text.into(), width, true)?,
                expected,
                "{text:?} at {width}"
            );
        }
        Ok(())
    }

    #[test]
    fn selections_preserve_order_deduplication_and_errors() {
        assert_eq!(parse_selection("1-3,5".into(), 5), Ok(vec![0, 1, 2, 4]));
        assert_eq!(parse_selection("1,1,1-2".into(), 3), Ok(vec![0, 1]));
        for (text, limit, error) in [
            ("", 3, "informe uma seleção"),
            ("1", 0, "não há itens para selecionar"),
            ("3-1", 3, "intervalo decrescente: \"3-1\""),
            ("1-4", 3, "intervalo fora de 1–3: \"1-4\""),
            ("1,,2", 3, "seleção vazia entre vírgulas"),
            ("1,lixo", 3, "item inválido: \"lixo\""),
            ("1-101", 101, "selecione no máximo 100 itens por vez"),
        ] {
            assert_eq!(parse_selection(text.into(), limit), Err(error.into()));
        }
        assert!(parse_selection("1-9223372036854775807".into(), 10).is_err());
        assert!(parse_selection("1-100,1-100".into(), 100).is_err());
        assert_eq!(
            parse_selection("1-100,100".into(), 100).map(|v| v.len()),
            Ok(100)
        );
    }

    #[test]
    fn unicode_digits_and_download_prefix_match_go() {
        for text in ["d", "D ", "١", "１", "𝟙", "1-3, 5"] {
            assert_eq!(looks_like_selection(text.into()), Ok(true));
        }
        for text in ["", "  ", "²", "dd1", "abc"] {
            assert_eq!(looks_like_selection(text.into()), Ok(false));
        }
        assert!(parse_selection("١".into(), 3).is_err());
    }

    #[test]
    fn duration_matches_existing_examples() {
        for (seconds, text) in [
            (249.9, "4:09"),
            (f64::from_bits(1), "0:00"),
            (0.0, "—"),
            (60.0, "1:00"),
        ] {
            assert_eq!(fmt_duration(seconds), Ok(text.into()));
        }
    }

    #[test]
    fn metadata_loses_terminal_controls_and_bidi() -> Result<(), String> {
        let text = "faixa\x1b[31m vermelha\x1b[0m \x1b]52;c;Y29kZXg=\x07 fim\0\u{061c}\u{200f}\u{202e}\u{2067}";
        let clean = safe_text(text.into())?;
        assert_eq!(clean, "faixa vermelha  fim");
        assert_eq!(
            one_line("  café\n música\t boa  ".into())?,
            "café música boa"
        );
        Ok(())
    }

    #[test]
    fn truncation_preserves_graphemes_and_terminal_cells() -> Result<(), String> {
        for text in ["abcdef", "界界界", "👩‍💻 coding", "🇧🇷 Brasil", "e\u{301}cole"]
        {
            for width in 0..10 {
                let result = truncate(text.into(), width)?;
                assert!(result.width() <= width as usize, "{text:?}: {result:?}");
            }
        }
        assert_eq!(truncate("👩‍💻 coding".into(), 4)?, "👩‍💻 …");
        Ok(())
    }
}
