// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/security/ascii_guard.rs
// created: 2026-11-28

//! Workspace strict pure 7-bit ASCII (`0x00`-`0x7F`), `LF`, and BOM compliance scanner & healer.
//! Enforces `.agents/rules/ascii-only.md` across source, config, schema, CI, and agent docs while
//! preserving clean UTF-8 in exempt public docs (repairing only corrupted CP1252 mojibake there).

#![deny(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::util::ftfy::{
    heal_mojibake_and_line_endings, heal_rust_source_to_strict_ascii, heal_text_to_strict_ascii,
};
use crate::util::mojibake::mojibake_badness;
use crate::util::paths::{normalize_path, write_file_atomic};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AsciiViolationKind {
    Utf8Bom,
    CrLfLineEnding,
    NonAsciiByte,
    MojibakeSequence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsciiComplianceFinding {
    pub path: String,
    pub line: usize,
    pub kind: AsciiViolationKind,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AsciiAuditReport {
    pub files_scanned: usize,
    pub clean_files: usize,
    pub dirty_files: usize,
    pub healed_files: usize,
    pub skipped_exempt: usize,
    pub findings: Vec<AsciiComplianceFinding>,
}

/// Return true if relative path resides under a vendored or generated directory that must never be touched.
pub fn is_excluded_vendor_dir(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    let lower = norm.trim_start_matches("./").to_ascii_lowercase();
    for seg in [
        "vendor/",
        "node_modules/",
        "target/",
        "dist/",
        "build/",
        ".git/",
        "inspect-vault/",
    ] {
        if lower.starts_with(seg) || lower.contains(&format!("/{seg}")) {
            return true;
        }
    }
    false
}

/// Exempt root/public docs allowed to carry clean UTF-8 (still repaired if corrupted mojibake exists).
pub fn is_exempt_public_doc(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    let trimmed = norm.trim_start_matches("./");
    if trimmed.starts_with("docs/public/") {
        return true;
    }
    if matches!(
        trimmed,
        "README.md"
            | "CHANGELOG.md"
            | "CONTRIBUTING.md"
            | "CODE_OF_CONDUCT.md"
            | "SECURITY.md"
            | "crates/toksi/README.md"
    ) {
        return true;
    }
    trimmed.starts_with("LICENSE") && !trimmed.contains('/')
}

/// Return true for enforced source, config, schema, query, CI, and internal agent files.
pub fn is_enforced_ascii_path(rel: &str) -> bool {
    if is_excluded_vendor_dir(rel) || is_exempt_public_doc(rel) {
        return false;
    }
    let norm = rel.replace('\\', "/").to_ascii_lowercase();
    let trimmed = norm.trim_start_matches("./");
    for prefix in [
        ".agents/",
        ".claude/",
        ".cursor/",
        ".github/",
        "agents/",
        ".toksi/projectmem/",
        "crates/",
    ] {
        if trimmed.starts_with(prefix) && has_text_extension(trimmed) {
            return true;
        }
    }
    has_text_extension(trimmed)
}

fn has_text_extension(lower: &str) -> bool {
    for ext in [
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".py", ".sh", ".ps1", ".toml", ".json", ".jsonl",
        ".yaml", ".yml", ".md", ".mdc", ".sql",
    ] {
        if lower.ends_with(ext) {
            return true;
        }
    }
    false
}

/// Inspect a single UTF-8 string against strict ASCII + LF + no-BOM policy.
pub fn inspect_ascii_bytes(rel_path: &str, bytes: &[u8]) -> Vec<AsciiComplianceFinding> {
    let mut findings = Vec::new();
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        findings.push(AsciiComplianceFinding {
            path: rel_path.to_string(),
            line: 1,
            kind: AsciiViolationKind::Utf8Bom,
            detail: "UTF-8 BOM (0xEF 0xBB 0xBF) forbidden".to_string(),
        });
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        if is_exempt_public_doc(rel_path) {
            if mojibake_badness(text) > 0 {
                findings.push(AsciiComplianceFinding {
                    path: rel_path.to_string(),
                    line: 1,
                    kind: AsciiViolationKind::MojibakeSequence,
                    detail: "Corrupted Windows-1252 mojibake in exempt doc".to_string(),
                });
            }
            return findings;
        }

        if !is_enforced_ascii_path(rel_path) {
            return findings;
        }

        for (idx, line) in text.split('\n').enumerate() {
            let line_no = idx + 1;
            if line.ends_with('\r') {
                findings.push(AsciiComplianceFinding {
                    path: rel_path.to_string(),
                    line: line_no,
                    kind: AsciiViolationKind::CrLfLineEnding,
                    detail: "CRLF line ending found".to_string(),
                });
            }
            if let Some(bad_ch) = line.chars().find(|c| !c.is_ascii()) {
                findings.push(AsciiComplianceFinding {
                    path: rel_path.to_string(),
                    line: line_no,
                    kind: AsciiViolationKind::NonAsciiByte,
                    detail: format!("Non-ASCII U+{:04X} found", bad_ch as u32),
                });
                if findings.len() >= 12 {
                    break;
                }
            }
        }
    }
    findings
}

fn collect_candidate_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | "target" | "node_modules" | "vendor" | "dist" | "build" | "inspect-vault"
        ) {
            continue;
        }
        if path.is_dir() {
            collect_candidate_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

/// Scan (and optionally heal when `apply == true`) workspace files under `root` or `scope_paths`.
pub fn audit_or_heal_workspace(
    root: &Path,
    scope_paths: Option<&[PathBuf]>,
    apply: bool,
) -> AsciiAuditReport {
    let mut files = Vec::new();
    match scope_paths {
        Some(paths) if !paths.is_empty() => {
            for p in paths {
                let abs = if p.is_absolute() {
                    p.clone()
                } else {
                    root.join(p)
                };
                if abs.is_file() {
                    files.push(abs);
                } else if abs.is_dir() {
                    collect_candidate_files(&abs, &mut files);
                }
            }
        }
        _ => collect_candidate_files(root, &mut files),
    }

    let mut report = AsciiAuditReport::default();
    for abs_path in files {
        let rel = abs_path
            .strip_prefix(root)
            .map(|p| normalize_path(&p.to_string_lossy()))
            .unwrap_or_else(|_| normalize_path(&abs_path.to_string_lossy()));

        if is_excluded_vendor_dir(&rel) {
            continue;
        }

        let exempt = is_exempt_public_doc(&rel);
        let enforced = is_enforced_ascii_path(&rel);
        if !exempt && !enforced {
            continue;
        }

        let Ok(bytes) = fs::read(&abs_path) else {
            continue;
        };
        let Ok(raw_text) = std::str::from_utf8(&bytes) else {
            continue;
        };

        if exempt {
            report.skipped_exempt += 1;
        }
        report.files_scanned += 1;

        let file_findings = inspect_ascii_bytes(&rel, &bytes);
        if file_findings.is_empty() {
            report.clean_files += 1;
            continue;
        }

        report.dirty_files += 1;
        if apply {
            let healed = if exempt {
                let (h, _) = heal_mojibake_and_line_endings(raw_text);
                h
            } else if rel.ends_with(".rs") {
                let (h, _) = heal_rust_source_to_strict_ascii(raw_text);
                h
            } else {
                let (h, _) = heal_text_to_strict_ascii(raw_text);
                h
            };

            if healed != raw_text && write_file_atomic(&abs_path, &healed).is_ok() {
                report.healed_files += 1;
                let after_bytes = fs::read(&abs_path).unwrap_or_default();
                report.findings.extend(inspect_ascii_bytes(&rel, &after_bytes));
            } else {
                report.findings.extend(file_findings);
            }
        } else {
            report.findings.extend(file_findings);
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_ascii_guard_detects_and_heals_enforced_files_only() {
        let tmp = tempdir().expect("temp dir");
        let src_dir = tmp.path().join("crates").join("toksi").join("src");
        fs::create_dir_all(&src_dir).expect("mkdir");
        let rs_file = src_dir.join("sample.rs");
        fs::write(&rs_file, "// comment \u{2014} arrow \u{2192} ok\r\nfn ok() {}\r\n")
            .expect("write");

        let audit = audit_or_heal_workspace(tmp.path(), None, false);
        assert!(audit.dirty_files >= 1);

        let healed = audit_or_heal_workspace(tmp.path(), None, true);
        assert_eq!(healed.healed_files, 1);
        assert!(healed.findings.is_empty(), "remaining findings: {:?}", healed.findings);
        let content = fs::read_to_string(&rs_file).expect("read healed");
        assert!(content.is_ascii());
        assert!(!content.contains('\r'));
    }
}
