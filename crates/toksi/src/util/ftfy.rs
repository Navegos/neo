// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/util/ftfy.rs
// created: 2026-11-28

//! Pure Safe-Rust `python-ftfy` subset + strict 7-bit ASCII healer (`0x00`-`0x7F`).
//! Fixes mojibake (`mojibake::repair_mojibake`), strips UTF-8 BOM, normalizes `CRLF` -> `LF`,
//! and applies `.agents/rules/ascii-only.md` canonical ASCII substitutions.

#![deny(unsafe_code)]

use crate::util::mojibake::repair_mojibake;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FtfyStats {
    pub mojibake_passes: usize,
    pub stripped_bom: bool,
    pub normalized_crlf_count: usize,
    pub replaced_non_ascii_chars: usize,
    pub escaped_rust_literals: usize,
}

/// Normalize UTF-8 text: strip BOM, fix Windows-1252 mojibake, convert CRLF to LF, remove ZWSP.
/// Used for exempt public docs (`README.md`, `CHANGELOG.md`, `LICENSE`) without stripping valid UTF-8.
pub fn heal_mojibake_and_line_endings(input: &str) -> (String, FtfyStats) {
    let mut stats = FtfyStats::default();
    let mut text = if let Some(rest) = input.strip_prefix('\u{FEFF}') {
        stats.stripped_bom = true;
        rest.to_string()
    } else {
        input.to_string()
    };

    let crlf = text.matches("\r\n").count();
    if crlf > 0 || text.contains('\r') {
        stats.normalized_crlf_count = crlf;
        text = text.replace("\r\n", "\n").replace('\r', "\n");
    }

    let (repaired, passes) = repair_mojibake(&text);
    stats.mojibake_passes = passes;
    text = repaired
        .replace(['\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}'], "")
        .replace('\u{00A0}', " ");
    (text, stats)
}

/// Transliterate non-ASCII punctuation, box-drawing, arrows, and symbols into strict 7-bit ASCII.
pub fn transliterate_char_to_ascii(ch: char) -> Option<&'static str> {
    match ch {
        '\u{2014}' => Some("---"),
        '\u{2013}' | '\u{2212}' => Some("--"),
        '\u{2018}' | '\u{2019}' | '\u{2032}' => Some("'"),
        '\u{201C}' | '\u{201D}' | '\u{2033}' => Some("\""),
        '\u{2026}' => Some("..."),
        '\u{2022}' | '\u{25AA}' | '\u{25AB}' => Some("-"),
        '\u{00B7}' => Some("."),
        '\u{2192}' | '\u{2794}' => Some("->"),
        '\u{2190}' => Some("<-"),
        '\u{2191}' => Some("^"),
        '\u{2193}' => Some("v"),
        '\u{2194}' => Some("<->"),
        '\u{21D2}' => Some("=>"),
        '\u{2264}' => Some("<="),
        '\u{2265}' => Some(">="),
        '\u{21D4}' => Some("<=>"),
        '\u{2260}' => Some("!="),
        '\u{2248}' => Some("~="),
        '\u{00B1}' => Some("+/-"),
        '\u{00D7}' => Some("x"),
        '\u{00F7}' => Some("/"),
        '\u{00B5}' | '\u{03BC}' => Some("u"),
        '\u{2502}' | '\u{2503}' | '\u{2551}' => Some("|"),
        '\u{2500}' | '\u{2501}' | '\u{2550}' => Some("-"),
        '\u{250C}' | '\u{2510}' | '\u{2518}' | '\u{251C}' | '\u{2524}' | '\u{252C}'
        | '\u{2534}' | '\u{253C}' | '\u{2554}' | '\u{2557}' | '\u{255A}' | '\u{255D}' => Some("+"),
        '\u{2514}' => Some("`"),
        '\u{2588}' | '\u{258C}' | '\u{2593}' | '\u{2592}' | '\u{2591}' => Some("#"),
        '\u{25CF}' => Some("[*]"),
        '\u{25CB}' => Some("[ ]"),
        '\u{25D0}' => Some("[~]"),
        '\u{25B6}' | '\u{25BA}' => Some(">"),
        '\u{25B2}' => Some("^"),
        '\u{25BC}' => Some("v"),
        '\u{2714}' | '\u{2713}' | '\u{2705}' => Some("[DONE]"),
        '\u{2717}' | '\u{2718}' | '\u{274C}' => Some("[FAIL]"),
        '\u{26A0}' => Some("[WARN]"),
        '\u{26A1}' | '\u{2605}' => Some("*"),
        '\u{00A9}' => Some("(c)"),
        '\u{00AE}' => Some("(R)"),
        '\u{2122}' => Some("(TM)"),
        '\u{00B0}' => Some(" deg"),
        '\u{00A7}' => Some("Sec."),
        _ => None,
    }
}

/// Heal any enforced non-Rust file (Markdown, TOML, JSON, YAML, scripts) to strict 7-bit ASCII + `LF`.
pub fn heal_text_to_strict_ascii(input: &str) -> (String, FtfyStats) {
    let (cleaned, mut stats) = heal_mojibake_and_line_endings(input);
    let pre = cleaned
        .replace("\u{251C}\u{2500}\u{2500}", "|--")
        .replace("\u{2514}\u{2500}\u{2500}", "`--")
        .replace("\u{2500}\u{2500}\u{25B6}", "->");
    let mut out = String::with_capacity(pre.len());
    for ch in pre.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            stats.replaced_non_ascii_chars += 1;
            if let Some(sub) = transliterate_char_to_ascii(ch) {
                out.push_str(sub);
            } else {
                out.push('?');
            }
        }
    }
    (out, stats)
}

/// Heal a Rust `.rs` source file to strict 7-bit ASCII + `LF` using a lightweight Rust lexer:
/// - Inside comments (`//`, `/*...*/`) and raw strings (`r#"..."#`): transliterate box-drawing and punctuation to clean ASCII.
/// - Inside normal string literals (`"..."`) and char literals (`'c'`): emit exact `\u{XXXX}` escapes for any non-ASCII char so runtime UTF-8 semantics stay 100% byte-identical.
pub fn heal_rust_source_to_strict_ascii(input: &str) -> (String, FtfyStats) {
    let (cleaned, mut stats) = heal_mojibake_and_line_endings(input);
    let chars: Vec<char> = cleaned.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut out = String::with_capacity(cleaned.len() + 64);

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum LexMode {
        Code,
        LineComment,
        BlockComment(usize),
        StringLit,
        RawString(usize),
    }

    let mut mode = LexMode::Code;

    let push_comment_or_raw_char = |buf: &mut String, ch: char, stats: &mut FtfyStats| {
        if ch.is_ascii() {
            buf.push(ch);
            return;
        }
        stats.replaced_non_ascii_chars += 1;
        if let Some(sub) = transliterate_char_to_ascii(ch) {
            buf.push_str(sub);
        } else if ch.is_alphabetic() {
            buf.push_str(&fold_latin_or_question(ch));
        } else {
            buf.push('?');
        }
    };

    while i < len {
        let ch = chars[i];
        match mode {
            LexMode::Code => {
                if ch == '/' && i + 1 < len && chars[i + 1] == '/' {
                    out.push_str("//");
                    i += 2;
                    mode = LexMode::LineComment;
                } else if ch == '/' && i + 1 < len && chars[i + 1] == '*' {
                    out.push_str("/*");
                    i += 2;
                    mode = LexMode::BlockComment(1);
                } else if (ch == 'r' || (ch == 'b' && i + 1 < len && chars[i + 1] == 'r'))
                    && !(i > 0 && (chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == '_'))
                {
                    let start = i;
                    let mut j = if ch == 'b' { i + 2 } else { i + 1 };
                    let mut hashes = 0usize;
                    while j < len && chars[j] == '#' {
                        hashes += 1;
                        j += 1;
                    }
                    if j < len && chars[j] == '"' {
                        for &c in &chars[start..=j] {
                            out.push(c);
                        }
                        i = j + 1;
                        mode = LexMode::RawString(hashes);
                    } else {
                        out.push(ch);
                        i += 1;
                    }
                } else if ch == '"' {
                    out.push('"');
                    i += 1;
                    mode = LexMode::StringLit;
                } else if ch == '\'' && i + 2 < len && !chars[i + 1].is_ascii() && chars[i + 2] == '\'' {
                    let lit = chars[i + 1];
                    stats.replaced_non_ascii_chars += 1;
                    stats.escaped_rust_literals += 1;
                    out.push('\'');
                    out.push_str(&format!("\\u{{{:04X}}}", lit as u32));
                    out.push('\'');
                    i += 3;
                } else if ch == '\'' && i + 1 < len && chars[i + 1] == '\\' {
                    out.push('\'');
                    out.push('\\');
                    i += 2;
                    if i < len {
                        out.push(chars[i]);
                        i += 1;
                    }
                } else {
                    push_comment_or_raw_char(&mut out, ch, &mut stats);
                    i += 1;
                }
            }
            LexMode::LineComment => {
                if ch == '\n' {
                    out.push('\n');
                    mode = LexMode::Code;
                    i += 1;
                } else if i + 2 < len
                    && ch == '\u{251C}'
                    && chars[i + 1] == '\u{2500}'
                    && chars[i + 2] == '\u{2500}'
                {
                    stats.replaced_non_ascii_chars += 3;
                    out.push_str("|--");
                    i += 3;
                } else if i + 2 < len
                    && ch == '\u{2514}'
                    && chars[i + 1] == '\u{2500}'
                    && chars[i + 2] == '\u{2500}'
                {
                    stats.replaced_non_ascii_chars += 3;
                    out.push_str("`--");
                    i += 3;
                } else if i + 2 < len
                    && ch == '\u{2500}'
                    && chars[i + 1] == '\u{2500}'
                    && chars[i + 2] == '\u{25B6}'
                {
                    stats.replaced_non_ascii_chars += 3;
                    out.push_str("->");
                    i += 3;
                } else {
                    push_comment_or_raw_char(&mut out, ch, &mut stats);
                    i += 1;
                }
            }
            LexMode::BlockComment(depth) => {
                if ch == '/' && i + 1 < len && chars[i + 1] == '*' {
                    out.push_str("/*");
                    i += 2;
                    mode = LexMode::BlockComment(depth + 1);
                } else if ch == '*' && i + 1 < len && chars[i + 1] == '/' {
                    out.push_str("*/");
                    i += 2;
                    mode = if depth <= 1 {
                        LexMode::Code
                    } else {
                        LexMode::BlockComment(depth - 1)
                    };
                } else {
                    push_comment_or_raw_char(&mut out, ch, &mut stats);
                    i += 1;
                }
            }
            LexMode::StringLit => {
                if ch == '\\' && i + 1 < len {
                    out.push('\\');
                    let next = chars[i + 1];
                    if next.is_ascii() {
                        out.push(next);
                    } else {
                        stats.replaced_non_ascii_chars += 1;
                        stats.escaped_rust_literals += 1;
                        out.push_str(&format!("u{{{:04X}}}", next as u32));
                    }
                    i += 2;
                } else if ch == '"' {
                    out.push('"');
                    i += 1;
                    mode = LexMode::Code;
                } else if ch.is_ascii() {
                    out.push(ch);
                    i += 1;
                } else {
                    stats.replaced_non_ascii_chars += 1;
                    stats.escaped_rust_literals += 1;
                    out.push_str(&format!("\\u{{{:04X}}}", ch as u32));
                    i += 1;
                }
            }
            LexMode::RawString(hashes) => {
                if ch == '"' {
                    let mut matched = true;
                    if i + hashes >= len {
                        matched = false;
                    } else {
                        for k in 1..=hashes {
                            if chars[i + k] != '#' {
                                matched = false;
                                break;
                            }
                        }
                    }
                    out.push('"');
                    if matched {
                        for _ in 0..hashes {
                            out.push('#');
                        }
                        i += 1 + hashes;
                        mode = LexMode::Code;
                    } else {
                        i += 1;
                    }
                } else if i + 2 < len
                    && ch == '\u{251C}'
                    && chars[i + 1] == '\u{2500}'
                    && chars[i + 2] == '\u{2500}'
                {
                    stats.replaced_non_ascii_chars += 3;
                    out.push_str("|--");
                    i += 3;
                } else if i + 2 < len
                    && ch == '\u{2514}'
                    && chars[i + 1] == '\u{2500}'
                    && chars[i + 2] == '\u{2500}'
                {
                    stats.replaced_non_ascii_chars += 3;
                    out.push_str("`--");
                    i += 3;
                } else {
                    push_comment_or_raw_char(&mut out, ch, &mut stats);
                    i += 1;
                }
            }
        }
    }

    (out, stats)
}

fn fold_latin_or_question(ch: char) -> String {
    match ch {
        '\u{00E9}' | '\u{00E8}' | '\u{00EA}' | '\u{00EB}' => "e".to_string(),
        '\u{00E1}' | '\u{00E0}' | '\u{00E2}' | '\u{00E4}' | '\u{00E3}' => "a".to_string(),
        '\u{00ED}' | '\u{00EC}' | '\u{00EE}' | '\u{00EF}' => "i".to_string(),
        '\u{00F3}' | '\u{00F2}' | '\u{00F4}' | '\u{00F6}' | '\u{00F5}' => "o".to_string(),
        '\u{00FA}' | '\u{00F9}' | '\u{00FB}' | '\u{00FC}' => "u".to_string(),
        '\u{00E7}' => "c".to_string(),
        '\u{00F1}' => "n".to_string(),
        _ => "?".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ftfy_heals_mojibake_bom_crlf_and_enforces_ascii() {
        let dirty = "\u{FEFF}Hello \u{00E2}\u{20AC}\u{201D} world \u{2192} done\r\n";
        let (fixed, stats) = heal_text_to_strict_ascii(dirty);
        assert!(stats.stripped_bom);
        assert_eq!(stats.normalized_crlf_count, 1);
        assert_eq!(stats.mojibake_passes, 1);
        assert_eq!(fixed, "Hello --- world -> done\n");
        assert!(fixed.is_ascii());
    }

    #[test]
    fn test_ftfy_rust_lexer_preserves_char_and_string_literals_as_unicode_escapes() {
        let raw_rs = "// arrow \u{2192} box \u{2500}\u{2500}\n\
const C: char = '\u{2501}';\n\
const S: &str = \"Rust\u{1F980}\";\n\
const R: &str = r#\"allowlist \u{2014} managed\"#;\n";
        let (healed, stats) = heal_rust_source_to_strict_ascii(raw_rs);
        assert!(healed.is_ascii());
        assert_eq!(stats.escaped_rust_literals, 2);
        assert!(healed.contains("// arrow -> box --"));
        assert!(healed.contains("const C: char = '\\u{2501}';"));
        assert!(healed.contains("const S: &str = \"Rust\\u{1F980}\";"));
        assert!(healed.contains("const R: &str = r#\"allowlist --- managed\"#;"));
    }
}
