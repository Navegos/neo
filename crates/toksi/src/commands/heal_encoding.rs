// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/commands/heal_encoding.rs
// created: 2026-11-28

//! CLI command handler for `toksi heal-encoding [--check|--apply] [--json] [paths...]`.
//! Enforces strict 7-bit ASCII (`0x00`-`0x7F`), `LF`, and zero BOM using `mojibake` + `ftfy`.

#![deny(unsafe_code)]

use std::path::{Path, PathBuf};

use crate::security::ascii_guard::{audit_or_heal_workspace, AsciiAuditReport};
use crate::tools::git_engineer::find_git_root;

pub fn run_heal_encoding_cli(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: toksi heal-encoding [--check | --apply] [--json] [path...]\n\
             Audits (default / --check) or repairs (--apply) mojibake, CRLF, BOM, and non-ASCII bytes."
        );
        return 0;
    }

    let apply = args.iter().any(|a| a == "--apply");
    let json_mode = args.iter().any(|a| a == "--json");
    let explicit_paths: Vec<PathBuf> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .map(PathBuf::from)
        .collect();

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let root = find_git_root(&cwd)
        .map(|(r, _, _, _)| r)
        .unwrap_or_else(|| Path::new(".").to_path_buf());
    let scope = if explicit_paths.is_empty() {
        None
    } else {
        Some(explicit_paths.as_slice())
    };

    let report: AsciiAuditReport = audit_or_heal_workspace(&root, scope, apply);

    if json_mode {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("toksi heal-encoding: json error: {e}");
                return 1;
            }
        }
    } else {
        println!(
            "ASCII Guard ({}): scanned={} clean={} dirty={} healed={} exempt={} remaining_findings={}",
            if apply { "apply" } else { "check" },
            report.files_scanned,
            report.clean_files,
            report.dirty_files,
            report.healed_files,
            report.skipped_exempt,
            report.findings.len()
        );
        for f in report.findings.iter().take(25) {
            println!("  [{}] {}:{} -> {}", match f.kind {
                crate::security::ascii_guard::AsciiViolationKind::Utf8Bom => "BOM",
                crate::security::ascii_guard::AsciiViolationKind::CrLfLineEnding => "CRLF",
                crate::security::ascii_guard::AsciiViolationKind::NonAsciiByte => "NON_ASCII",
                crate::security::ascii_guard::AsciiViolationKind::MojibakeSequence => "MOJIBAKE",
            }, f.path, f.line, f.detail);
        }
        if report.findings.len() > 25 {
            println!("  ... and {} more findings", report.findings.len() - 25);
        }
    }

    if report.findings.is_empty() { 0 } else { 1 }
}
