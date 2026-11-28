// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/util/mojibake.rs
// created: 2026-11-28

//! Pure Safe-Rust `MojibakeLab` encoder/decoder & single-byte confusion repair engine.
//! Detects and repairs UTF-8 bytes mis-decoded through Windows-1252 (`cp1252`) or Latin-1
//! across single, double, and triple encoding corruption loops.

#![deny(unsafe_code)]

/// Maps a Windows-1252 special character in `U+0080..` range back to its `0x80..=0x9F` byte.
pub fn unicode_to_cp1252_byte(ch: char) -> Option<u8> {
    let code = ch as u32;
    if code <= 0x7F {
        return Some(code as u8);
    }
    if (0xA0..=0xFF).contains(&code) {
        return Some(code as u8);
    }
    match ch {
        '\u{20AC}' => Some(0x80),
        '\u{201A}' => Some(0x82),
        '\u{0192}' => Some(0x83),
        '\u{201E}' => Some(0x84),
        '\u{2026}' => Some(0x85),
        '\u{2020}' => Some(0x86),
        '\u{2021}' => Some(0x87),
        '\u{02C6}' => Some(0x88),
        '\u{2030}' => Some(0x89),
        '\u{0160}' => Some(0x8A),
        '\u{2039}' => Some(0x8B),
        '\u{0152}' => Some(0x8C),
        '\u{017D}' => Some(0x8E),
        '\u{2018}' => Some(0x91),
        '\u{2019}' => Some(0x92),
        '\u{201C}' => Some(0x93),
        '\u{201D}' => Some(0x94),
        '\u{2022}' => Some(0x95),
        '\u{2013}' => Some(0x96),
        '\u{2014}' => Some(0x97),
        '\u{02DC}' => Some(0x98),
        '\u{2122}' => Some(0x99),
        '\u{0161}' => Some(0x9A),
        '\u{203A}' => Some(0x9B),
        '\u{0153}' => Some(0x9C),
        '\u{017E}' => Some(0x9E),
        '\u{0178}' => Some(0x9F),
        // Preserve C1 control bytes if present verbatim from sloppy Latin-1/CP1252 decode.
        _ if (0x80..=0x9F).contains(&code) => Some(code as u8),
        _ => None,
    }
}

/// Sloppily re-encode a string back into raw Windows-1252 / Latin-1 bytes.
pub fn encode_sloppy_cp1252(input: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(input.len());
    for ch in input.chars() {
        bytes.push(unicode_to_cp1252_byte(ch)?);
    }
    Some(bytes)
}

/// Counts characteristic mojibake markers in a text slice (lower = cleaner).
pub fn mojibake_badness(s: &str) -> i32 {
    let mut bad = 0i32;
    for ch in s.chars() {
        let code = ch as u32;
        if ch == '\u{FFFD}' {
            bad += 10;
        } else if (0x80..=0x9F).contains(&code) {
            bad += 6;
        }
    }
    for marker in [
        "\u{00E2}\u{20AC}",
        "\u{00E2}\u{201D}",
        "\u{00E2}\u{201C}",
        "\u{00E2}\u{0153}",
        "\u{00E2}\u{0161}",
        "\u{00C3}",
        "\u{00C2}\u{00A0}",
        "\u{00C2}\u{00B5}",
        "\u{00EF}\u{00BB}\u{00BF}",
        "\u{00F0}\u{0178}",
    ] {
        let hits = s.matches(marker).count() as i32;
        bad += hits * 4;
    }
    bad
}

/// Attempt one pass of mojibake repair over maximal CP1252-representable runs.
pub fn repair_mojibake_pass(input: &str) -> (String, bool) {
    if input.is_ascii() {
        return (input.to_string(), false);
    }

    let mut out = String::with_capacity(input.len());
    let mut changed = false;
    let mut run = String::new();

    for ch in input.chars() {
        if unicode_to_cp1252_byte(ch).is_some() {
            run.push(ch);
        } else {
            if !run.is_empty() {
                let (fixed, was_fixed) = decode_run_if_cleaner(&run);
                out.push_str(&fixed);
                changed |= was_fixed;
                run.clear();
            }
            out.push(ch);
        }
    }
    if !run.is_empty() {
        let (fixed, was_fixed) = decode_run_if_cleaner(&run);
        out.push_str(&fixed);
        changed |= was_fixed;
    }
    (out, changed)
}

fn decode_run_if_cleaner(run: &str) -> (String, bool) {
    if run.is_ascii() {
        return (run.to_string(), false);
    }
    let before = mojibake_badness(run);
    if before == 0 {
        return (run.to_string(), false);
    }
    let Some(bytes) = encode_sloppy_cp1252(run) else {
        return (run.to_string(), false);
    };
    let Ok(decoded) = std::str::from_utf8(&bytes) else {
        return (run.to_string(), false);
    };
    let after = mojibake_badness(decoded);
    if decoded != run && after < before && !decoded.contains('\u{FFFD}') {
        (decoded.to_string(), true)
    } else {
        (run.to_string(), false)
    }
}

/// Repair single, double, or triple CP1252-via-UTF-8 mojibake corruption.
pub fn repair_mojibake(input: &str) -> (String, usize) {
    let mut current = input.to_string();
    let mut passes = 0usize;
    for _ in 0..3 {
        let (next, changed) = repair_mojibake_pass(&current);
        if !changed {
            break;
        }
        current = next;
        passes += 1;
    }
    (current, passes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mojibake_repairs_cp1252_corrupted_utf8() {
        // UTF-8 em-dash (`E2 80 94`) decoded as CP1252 becomes `\u{00E2}\u{20AC}\u{201D}`.
        let corrupted = "alpha \u{00E2}\u{20AC}\u{201D} beta";
        let (repaired, passes) = repair_mojibake(corrupted);
        assert_eq!(passes, 1);
        assert_eq!(repaired, "alpha \u{2014} beta");

        // Box drawing (`E2 94 80` -> `\u{00E2}\u{201D}\u{20AC}`)
        let corrupted_box = "\u{00E2}\u{201D}\u{20AC}\u{00E2}\u{201D}\u{20AC}";
        let (repaired_box, _) = repair_mojibake(corrupted_box);
        assert_eq!(repaired_box, "\u{2500}\u{2500}");

        // Clean French text without mojibake markers stays untouched.
        let clean = "caf\u{00E9} menu";
        let (untouched, p0) = repair_mojibake(clean);
        assert_eq!(p0, 0);
        assert_eq!(untouched, clean);
    }
}
