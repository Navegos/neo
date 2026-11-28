// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/projectmem/mcp.rs
// created: 2026-10-27
// lastModified: 2026-11-18

#![deny(unsafe_code)]

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use serde_json::{json, Value};

use super::error::Result;
use super::heatmap::{calculate_score, generate_heatmap};
use super::precheck::analyze_files;
use super::schema::{resolve_event_ref, Event};
use super::slash::handle_slash_command;
use super::staleness::{find_stale_events, stale_label, STALE_COMMIT_THRESHOLD};
use super::store::{
    active_issue_marker, ai_instructions_path, append_event, clear_current_issue,
    current_issue_id, get_git_commit, issue_exists, issues_dir, latest_open_issue_within,
    next_issue_id, normalize_issue_id, plan_path, project_map_path, read_events, require_mem_dir,
    summary_path, write_current_issue,
};
use super::structure::build_structure;
use super::summary::regenerate_summary;
use crate::util::paths::normalize_path;

pub fn resolve_project_root(project_arg: Option<&str>) -> Result<PathBuf> {
    if let Some(p) = project_arg {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            if let Some(resolved) = super::global::resolve_project(Some(trimmed)) {
                return Ok(resolved);
            }
            let pb = PathBuf::from(trimmed);
            if pb.exists() {
                return Ok(pb);
            }
        }
    }
    let mem = require_mem_dir(None)?;
    let parent = mem.parent().unwrap_or(&mem);
    if parent.ends_with(".toksi") {
        Ok(parent.parent().unwrap_or(parent).to_path_buf())
    } else {
        Ok(parent.to_path_buf())
    }
}

pub fn tool_get_instructions(root: &Path) -> String {
    if let Ok(p) = ai_instructions_path(Some(root))
        && p.exists() {
            return fs::read_to_string(p).unwrap_or_else(|_| "Failed to read instructions.".into());
        }
    "No instructions found. Run `toksi mem init` first.".to_string()
}

pub fn tool_get_summary(root: &Path) -> String {
    if let Ok(p) = summary_path(Some(root))
        && p.exists() {
            return fs::read_to_string(p).unwrap_or_else(|_| "Failed to read summary.".into());
        }
    "No summary found. Run `toksi mem init` first.".to_string()
}

pub fn tool_get_project_map(root: &Path) -> String {
    if let Ok(p) = project_map_path(Some(root))
        && p.exists() {
            return fs::read_to_string(p).unwrap_or_else(|_| "Failed to read project map.".into());
        }
    "No project map found.".to_string()
}

pub fn tool_get_plan(root: &Path) -> String {
    if let Ok(p) = plan_path(Some(root))
        && p.exists() {
            return fs::read_to_string(p).unwrap_or_else(|_| "Failed to read plan.".into());
        }
    "No plan found.".to_string()
}

pub fn tool_precheck_file(root: &Path, file_path: &str) -> String {
    let trimmed = file_path.trim();
    if trimmed.is_empty() {
        return format!("{}: no warnings. Safe to modify.", file_path);
    }
    if super::precheck::is_memory_path(trimmed, Some(root)) {
        return format!(
            "{}: this is a projectmem memory file. It is regenerated from the event log, so do not edit it; record the change with add_note / add_decision / log_issue / record_fix instead.",
            file_path
        );
    }
    let events = match read_events(Some(root)) {
        Ok(evs) => evs,
        Err(e) => return format!("Failed to read memory: {}", e),
    };
    let warnings = analyze_files(&[file_path.to_string()], &events, Some(root));
    if warnings.is_empty() {
        return format!("{}: no warnings. Safe to modify.", file_path);
    }

    let mut lines = vec![format!("projectmem precheck: {}", file_path)];
    for w in warnings {
        lines.push(format!("  [{}] {}", w.severity.to_uppercase(), w.title));
        for d in w.details {
            lines.push(format!("    - {}", d));
        }
    }
    lines.join("\n")
}

pub fn tool_get_issue(root: &Path, issue_id: &str) -> String {
    let idir = match issues_dir(Some(root)) {
        Ok(d) => d,
        Err(e) => return format!("Error locating issues dir: {}", e),
    };
    let wanted = match normalize_issue_id(Some(issue_id)) {
        Some(w) => w,
        None => return format!("No issue found with ID {}.", issue_id),
    };
    if let Ok(re_id) = regex::Regex::new(r"^[\w-]+$")
        && !re_id.is_match(&wanted) {
            return format!("No issue found with ID {}.", issue_id);
        }
    if let Ok(entries) = fs::read_dir(&idir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&format!("{}-", wanted)) && name.ends_with(".md") {
                return fs::read_to_string(entry.path()).unwrap_or_else(|_| "Failed to read issue file.".into());
            }
        }
    }
    format!("No issue found with ID {}.", issue_id)
}

pub fn tool_search_events(root: &Path, query: &str, limit: usize) -> String {
    let events = match read_events(Some(root)) {
        Ok(evs) => evs,
        Err(e) => return format!("Failed to read memory: {}", e),
    };
    let q = query.to_lowercase();
    let mut matches = Vec::new();
    for e in &events {
        if e.summary.to_lowercase().contains(&q)
            || e.notes.as_ref().map(|n| n.to_lowercase().contains(&q)).unwrap_or(false)
        {
            matches.push(e.clone());
        }
    }

    let max_len = limit.clamp(1, 100);
    let start = matches.len().saturating_sub(max_len);
    let slice = &matches[start..];

    if slice.is_empty() {
        return format!("No events match '{}'.", query);
    }

    let mut lines = vec![format!("Found {} match(es) for '{}':", matches.len(), query)];
    for e in slice {
        let outcome = match e.outcome {
            Some(ref o) => format!(" ({})", o),
            None => String::new(),
        };
        let loc = match e.location {
            Some(ref l) => format!(" @ {}", l),
            None => String::new(),
        };
        lines.push(format!("  [{}{}] {}{}", e.event_type, outcome, e.summary, loc));
    }
    lines.join("\n")
}

pub fn tool_get_score(root: &Path) -> String {
    let events = match read_events(Some(root)) {
        Ok(evs) => evs,
        Err(e) => return format!("Failed to read memory: {}", e),
    };
    let res = calculate_score(&events, None);
    format!(
        "projectmem Prevention Score: {} ({}/100)\n  Failed approaches on record: {}\n  Decisions documented: {}\n  Fixes with context: {}\n  Debugging hours saved: ~{:.1}h\n  Tokens saved: {}\n  Estimated USD saved: ${:.2}",
        res.grade,
        res.score,
        res.components.failed_approaches,
        res.components.decisions_documented,
        res.components.fixes_with_context,
        res.debugging_hours_saved,
        res.tokens_saved,
        res.usd_saved
    )
}

pub fn tool_get_context(root: &Path, _tokens: usize, focus: Option<&str>) -> String {
    let events = match read_events(Some(root)) {
        Ok(evs) => evs,
        Err(e) => return format!("Failed to read memory: {}", e),
    };
    let score = calculate_score(&events, None);
    let mut lines = vec![
        "## projectmem context".to_string(),
        String::new(),
        format!("Score: {}/100 ({}) | Tokens Saved: {}", score.score, score.grade, score.tokens_saved),
        String::new(),
    ];

    if let Some(f) = focus {
        lines.push(format!("Focus area: `{}`", f));
        lines.push(String::new());
    }

    lines.push("### Recent Decisions".to_string());
    let decisions: Vec<&Event> = events.iter().filter(|e| e.event_type == "decision").collect();
    if decisions.is_empty() {
        lines.push("- None logged yet.".to_string());
    } else {
        for d in decisions.iter().rev().take(5) {
            lines.push(format!("- {}", d.summary));
        }
    }

    lines.push(String::new());
    lines.push("### Recent Fixes".to_string());
    let fixes: Vec<&Event> = events.iter().filter(|e| e.event_type == "fix").collect();
    if fixes.is_empty() {
        lines.push("- None logged yet.".to_string());
    } else {
        for f in fixes.iter().rev().take(5) {
            lines.push(format!("- Fixed: {}", f.summary));
        }
    }

    lines.join("\n")
}

pub fn tool_get_global_gotchas(library: Option<&str>) -> String {
    let mut gotchas = super::global::read_gotchas();
    if let Some(lib) = library {
        let needle = lib.to_lowercase();
        gotchas.retain(|g| g.library.contains(&needle));
    }
    if gotchas.is_empty() {
        return match library {
            Some(l) => format!("No global gotchas found for {}.", l),
            None => "No global gotchas found.".to_string(),
        };
    }
    let mut lines = vec![format!("Global gotchas ({}):", gotchas.len())];
    for g in gotchas.iter().take(15) {
        let src_str = g.source_project.as_deref().map(|s| format!(" (from {})", s)).unwrap_or_default();
        lines.push(format!("  [{}] {}{}", g.library, g.gotcha, src_str));
    }
    lines.join("\n")
}

pub fn tool_staleness(root: &Path, threshold: Option<usize>) -> String {
    let events = match read_events(Some(root)) {
        Ok(evs) => evs,
        Err(e) => return format!("Failed to read memory: {}", e),
    };
    let thresh = threshold.unwrap_or(STALE_COMMIT_THRESHOLD);
    let stale = find_stale_events(&events, Some(root), thresh, None);
    if stale.is_empty() {
        return "No stale memories found \u{2014} all decisions and fixes match current code.".to_string();
    }
    let mut lines = vec![format!("Found {} potentially stale memory entry(ies):", stale.len())];
    for s in stale.iter().take(15) {
        lines.push(format!("- {}", stale_label(s)));
    }
    lines.join("\n")
}

pub fn tool_structure(root: &Path) -> String {
    match build_structure(Some(root)) {
        Ok(res) => serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string()),
        Err(e) => format!("Failed to build structure: {}", e),
    }
}

pub fn tool_heatmap(root: &Path) -> String {
    let events = match read_events(Some(root)) {
        Ok(evs) => evs,
        Err(e) => return format!("Failed to read memory: {}", e),
    };
    let res = generate_heatmap(&events);
    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string())
}

fn resolve_location_symbol(root: &Path, raw_loc: Option<&str>) -> Option<String> {
    let loc = raw_loc?;
    let norm = normalize_path(loc);
    if let Some((file, line_str)) = norm.rsplit_once(':')
        && let Ok(line) = line_str.parse::<u32>()
            && let Some(sym) = crate::codegraph::resolve_coordinate(root, file, line) {
                return Some(format!("{} ({})", norm, sym));
            }
    Some(norm)
}

pub fn tool_log_issue(root: &Path, summary: &str, location: Option<&str>) -> Result<String> {
    let events = read_events(Some(root))?;
    let issue_id = next_issue_id(&events);

    let mut event = Event::new("issue", summary);
    event.issue_id = Some(issue_id.clone());
    event.git_commit = get_git_commit(Some(root));
    event.location = resolve_location_symbol(root, location);

    append_event(&mut event, Some(root))?;
    write_current_issue(&issue_id, Some(root));
    let _ = regenerate_summary(Some(root));

    let proj_name = root.file_name().and_then(|s| s.to_str()).unwrap_or("project");
    Ok(format!("Logged issue #{} \u{2192} {}: {}", issue_id, proj_name, summary))
}

pub fn tool_record_attempt(
    root: &Path,
    summary: &str,
    outcome: Option<&str>,
    location: Option<&str>,
    issue_id_arg: Option<&str>,
    command: Option<&str>,
    notes: Option<&str>,
) -> Result<String> {
    let events = read_events(Some(root))?;
    let mut target_issue_id: Option<String> = None;

    if let Some(arg) = issue_id_arg
        && let Some(norm) = normalize_issue_id(Some(arg)) {
            if issue_exists(&events, &norm) {
                target_issue_id = Some(norm);
            } else {
                return Err(super::error::ProjectMemError::NotFound(format!("Issue #{} was not found.", arg)));
            }
        }

    if target_issue_id.is_none() {
        target_issue_id = active_issue_marker(&events, Some(root))
            .or_else(|| latest_open_issue_within(&events, 5));
    }

    let (effective_summary, effective_cmd, fallback_notes) = if summary.trim().is_empty() || summary == "failed" || summary == "test failed" {
        if let Some(trace) = super::store::read_last_failure_trace(Some(root)) {
            let cmd = command.map(|s| s.to_string()).unwrap_or(trace.command);
            (trace.root_cause, Some(cmd), Some(trace.raw_output))
        } else {
            (summary.to_string(), command.map(|s| s.to_string()), None)
        }
    } else {
        (summary.to_string(), command.map(|s| s.to_string()), None)
    };

    if target_issue_id.is_none() {
        let new_id = next_issue_id(&events);
        let issue_title = if effective_summary.trim().is_empty() {
            "Investigate failed attempt".to_string()
        } else {
            effective_summary.clone()
        };
        let mut auto_issue = Event::new("issue", &issue_title);
        auto_issue.issue_id = Some(new_id.clone());
        auto_issue.git_commit = get_git_commit(Some(root));
        auto_issue.location = resolve_location_symbol(root, location);
        append_event(&mut auto_issue, Some(root))?;
        write_current_issue(&new_id, Some(root));
        target_issue_id = Some(new_id);
    }

    let iid = match target_issue_id {
        Some(id) => id,
        None => return Err(super::error::ProjectMemError::Execution("Failed to determine issue id".to_string())),
    };
    let out = outcome.unwrap_or("failed");

    let cmd_str = effective_cmd.as_deref().unwrap_or("");
    let (final_summary, extracted_notes) = if out == "failed" {
        if let Some(root_cause) = crate::rtk::extract_root_cause(cmd_str, &effective_summary) {
            if effective_summary.lines().count() > 1 {
                (format!("Failed: {}", root_cause), Some(effective_summary.to_string()))
            } else {
                (effective_summary.to_string(), None)
            }
        } else {
            (effective_summary.to_string(), None)
        }
    } else {
        (effective_summary.to_string(), None)
    };

    let mut event = Event::new("attempt", &final_summary);
    event.issue_id = Some(iid.clone());
    event.outcome = Some(out.to_string());
    event.git_commit = get_git_commit(Some(root));
    event.location = resolve_location_symbol(root, location);
    event.command = effective_cmd;
    event.notes = notes.map(|s| s.to_string()).or(extracted_notes).or(fallback_notes);

    append_event(&mut event, Some(root))?;
    let _ = regenerate_summary(Some(root));

    let proj_name = root.file_name().and_then(|s| s.to_str()).unwrap_or("project");
    Ok(format!("Recorded {} attempt on #{} \u{2192} {}: {}", out, iid, proj_name, final_summary))
}

pub fn tool_record_fix(
    root: &Path,
    summary: &str,
    location: Option<&str>,
    issue_id_arg: Option<&str>,
) -> Result<String> {
    let events = read_events(Some(root))?;
    let target_issue_id = if let Some(arg) = issue_id_arg {
        let norm = normalize_issue_id(Some(arg)).ok_or_else(|| super::error::ProjectMemError::Validation("Invalid issue id".to_string()))?;
        if !issue_exists(&events, &norm) {
            return Err(super::error::ProjectMemError::NotFound(format!("Issue #{} was not found.", norm)));
        }
        norm
    } else {
        active_issue_marker(&events, Some(root))
            .or_else(|| current_issue_id(&events))
            .ok_or_else(|| super::error::ProjectMemError::NotFound("No open issue found. Run `toksi mem log <text>` first.".to_string()))?
    };

    let mut event = Event::new("fix", summary);
    event.issue_id = Some(target_issue_id.clone());
    event.git_commit = get_git_commit(Some(root));
    event.location = resolve_location_symbol(root, location);

    append_event(&mut event, Some(root))?;

    if let Some(active) = active_issue_marker(&events, Some(root))
        && active == target_issue_id {
            clear_current_issue(Some(root));
        }

    let _ = regenerate_summary(Some(root));
    let proj_name = root.file_name().and_then(|s| s.to_str()).unwrap_or("project");
    Ok(format!("Fixed issue #{} \u{2192} {}: {}", target_issue_id, proj_name, summary))
}

pub fn tool_add_decision(
    root: &Path,
    summary: &str,
    location: Option<&str>,
    supersedes: Option<&str>,
) -> Result<String> {
    let events = read_events(Some(root))?;
    let mut superseded_id = None;
    if let Some(ref_str) = supersedes {
        let old = resolve_event_ref(&events, ref_str)?;
        superseded_id = Some(old.id);
    }

    let mut event = Event::new("decision", summary);
    event.git_commit = get_git_commit(Some(root));
    event.location = resolve_location_symbol(root, location);
    event.supersedes = superseded_id.clone();

    append_event(&mut event, Some(root))?;
    let _ = regenerate_summary(Some(root));

    let proj_name = root.file_name().and_then(|s| s.to_str()).unwrap_or("project");
    if let Some(sup) = superseded_id {
        Ok(format!("Recorded decision \u{2192} {} (supersedes {}): {}", proj_name, sup, summary))
    } else {
        Ok(format!("Recorded decision \u{2192} {}: {}", proj_name, summary))
    }
}

pub fn tool_add_note(root: &Path, summary: &str, location: Option<&str>) -> Result<String> {
    let mut event = Event::new("note", summary);
    event.git_commit = get_git_commit(Some(root));
    event.location = resolve_location_symbol(root, location);

    append_event(&mut event, Some(root))?;
    let _ = regenerate_summary(Some(root));

    let proj_name = root.file_name().and_then(|s| s.to_str()).unwrap_or("project");
    Ok(format!("Recorded note \u{2192} {}: {}", proj_name, summary))
}

pub fn mcp_tools_list() -> Value {
    json!([
        {
            "name": "get_instructions",
            "description": "Read the project's mandatory AI instructions at session start.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "get_summary",
            "description": "Read the project memory summary before answering questions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "get_project_map",
            "description": "Read PROJECT_MAP.md to understand the repo structure.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "get_plan",
            "description": "Read plan.md \u{2014} the project's INTENT file (ideas + plans).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "precheck_file",
            "description": "Check a file's failure history BEFORE modifying it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Project-relative file path" },
                    "project": { "type": "string", "description": "Optional project root" }
                },
                "required": ["file_path"]
            }
        },
        {
            "name": "get_issue",
            "description": "Read one specific issue's full history by ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "issue_id": { "type": "string", "description": "Zero-padded 4-digit issue ID" },
                    "project": { "type": "string", "description": "Optional project root" }
                },
                "required": ["issue_id"]
            }
        },
        {
            "name": "search_events",
            "description": "Plain-text search across all logged events.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Case-insensitive substring" },
                    "limit": { "type": "integer", "description": "Max results (default 10)" },
                    "project": { "type": "string", "description": "Optional project root" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "get_score",
            "description": "Get the project's failure-prevention score.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "get_context",
            "description": "Generate a token-budgeted memory context block.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tokens": { "type": "integer", "description": "Target token budget" },
                    "focus": { "type": "string", "description": "Optional path prefix" },
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "get_global_gotchas",
            "description": "Query cross-project library gotchas.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "library": { "type": "string", "description": "Library filter" },
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "staleness",
            "description": "Scan project memory against git history for stale claims.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "threshold": { "type": "integer", "description": "Commit count threshold (default 3)" },
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "structure",
            "description": "Generate or retrieve project source tree and relationship structure.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "heatmap",
            "description": "Retrieve project failure heatmap and drilldown hotspots.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        },
        {
            "name": "log_issue",
            "description": "Open a new issue. Returns the issue ID.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "One-line description of the bug. Becomes the issue title and is matched by search_events. Keep it under 140 characters." },
                    "location": { "type": "string", "description": "Optional file path or component where the issue occurs (e.g., 'auth/middleware.go:42')." },
                    "project": { "type": "string", "description": "Optional project root" }
                },
                "required": ["summary"]
            }
        },
        {
            "name": "record_attempt",
            "description": "Record a fix attempt on the current issue.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "One-line description of what you tried (e.g., 'tried contain: layout \u{2014} preview still jumps'). Put further evidence into another attempt, not this one. Keep it under 300 characters: summary.md clips longer text." },
                    "outcome": { "type": "string", "enum": ["worked", "failed", "partial"], "description": "Result of the attempt: worked, failed, or partial." },
                    "location": { "type": "string", "description": "Optional file path or component where the attempt took place." },
                    "issue_id": { "type": "string", "description": "Optional issue ID (e.g. '0042'). Defaults to current active issue." },
                    "command": { "type": "string", "description": "Optional command executed (e.g. cargo test, pytest)" },
                    "notes": { "type": "string", "description": "Optional failure trace or extra notes" },
                    "project": { "type": "string", "description": "Optional project root" }
                },
                "required": ["summary"]
            }
        },
        {
            "name": "record_fix",
            "description": "Record a confirmed fix and close an issue.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "One-line description of the confirmed fix (e.g., 'guarded submit handler with isSubmitting ref'). Keep it under 300 characters." },
                    "location": { "type": "string", "description": "Optional file path where the fix was applied." },
                    "issue_id": { "type": "string", "description": "Optional issue ID to close. Defaults to current active issue." },
                    "project": { "type": "string", "description": "Optional project root" }
                },
                "required": ["summary"]
            }
        },
        {
            "name": "add_decision",
            "description": "Record an architectural or product decision permanently.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "One-line description of the architectural or product decision (e.g., 'use bcrypt rounds=12 for password hashing'). Becomes part of the project's permanent record \u{2014} write it for a future contributor. Keep it under 300 characters: summary.md clips longer text." },
                    "location": { "type": "string", "description": "Optional file path or scope where the decision applies." },
                    "supersedes": { "type": "string", "description": "Optional event id being retired" },
                    "project": { "type": "string", "description": "Optional project root" }
                },
                "required": ["summary"]
            }
        },
        {
            "name": "add_note",
            "description": "Record a gotcha, setup detail, or other durable context.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "description": "One-line description of the gotcha, lesson, or context worth preserving. Prefix with 'gotcha:' or 'lesson:' to enable cross-project promotion \u{2014} e.g., 'gotcha: bcrypt v4 silently truncates passwords longer than 72 bytes'. Keep it under 300 characters: summary.md clips longer text." },
                    "location": { "type": "string", "description": "Optional file path or library this note applies to." },
                    "project": { "type": "string", "description": "Optional project root" }
                },
                "required": ["summary"]
            }
        },
        {
            "name": "list_projects",
            "description": "List the projects this server can reach.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "current_project",
            "description": "Show which project a call would resolve to.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Optional project root" }
                }
            }
        }
    ])
}

pub fn execute_mcp_tool(name: &str, args: &Value) -> String {
    execute_mcp_tool_with_root(name, args, None)
}

pub fn execute_mcp_tool_with_root(name: &str, args: &Value, default_root: Option<&str>) -> String {
    let project_arg = args.get("project").and_then(|v| v.as_str()).or(default_root);
    let root = match resolve_project_root(project_arg) {
        Ok(r) => r,
        Err(e) => return format!("projectmem tool error: {}", e),
    };

    match name {
        "get_instructions" => tool_get_instructions(&root),
        "get_summary" => tool_get_summary(&root),
        "get_project_map" => tool_get_project_map(&root),
        "get_plan" => tool_get_plan(&root),
        "precheck_file" => {
            let fp = args.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
            tool_precheck_file(&root, fp)
        }
        "get_issue" => {
            let id = args.get("issue_id").and_then(|v| v.as_str()).unwrap_or("");
            tool_get_issue(&root, id)
        }
        "search_events" => {
            let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
            tool_search_events(&root, q, limit)
        }
        "get_score" => tool_get_score(&root),
        "get_context" => {
            let tokens = args.get("tokens").and_then(|v| v.as_u64()).unwrap_or(2000) as usize;
            let focus = args.get("focus").and_then(|v| v.as_str());
            tool_get_context(&root, tokens, focus)
        }
        "get_global_gotchas" => {
            let lib = args.get("library").and_then(|v| v.as_str());
            tool_get_global_gotchas(lib)
        }
        "staleness" => {
            let thresh = args.get("threshold").and_then(|v| v.as_u64()).map(|u| u as usize);
            tool_staleness(&root, thresh)
        }
        "structure" => tool_structure(&root),
        "heatmap" => tool_heatmap(&root),
        "log_issue" => {
            let summary = args.get("summary").and_then(|v| v.as_str()).unwrap_or("");
            let loc = args.get("location").and_then(|v| v.as_str());
            tool_log_issue(&root, summary, loc).unwrap_or_else(|e| format!("projectmem tool error: {}", e))
        }
        "record_attempt" => {
            let summary = args.get("summary").and_then(|v| v.as_str()).unwrap_or("");
            let outcome = args.get("outcome").and_then(|v| v.as_str());
            let loc = args.get("location").and_then(|v| v.as_str());
            let iid = args.get("issue_id").and_then(|v| v.as_str());
            let cmd = args.get("command").and_then(|v| v.as_str());
            let notes = args.get("notes").and_then(|v| v.as_str());
            tool_record_attempt(&root, summary, outcome, loc, iid, cmd, notes)
                .unwrap_or_else(|e| format!("projectmem tool error: {}", e))
        }
        "record_fix" => {
            let summary = args.get("summary").and_then(|v| v.as_str()).unwrap_or("");
            let loc = args.get("location").and_then(|v| v.as_str());
            let iid = args.get("issue_id").and_then(|v| v.as_str());
            tool_record_fix(&root, summary, loc, iid)
                .unwrap_or_else(|e| format!("projectmem tool error: {}", e))
        }
        "add_decision" => {
            let summary = args.get("summary").and_then(|v| v.as_str()).unwrap_or("");
            let loc = args.get("location").and_then(|v| v.as_str());
            let sup = args.get("supersedes").and_then(|v| v.as_str());
            tool_add_decision(&root, summary, loc, sup)
                .unwrap_or_else(|e| format!("projectmem tool error: {}", e))
        }
        "add_note" => {
            let summary = args.get("summary").and_then(|v| v.as_str()).unwrap_or("");
            let loc = args.get("location").and_then(|v| v.as_str());
            tool_add_note(&root, summary, loc).unwrap_or_else(|e| format!("projectmem tool error: {}", e))
        }
        "list_projects" => {
            let projects = super::global::list_registered_projects();
            if projects.is_empty() {
                let name = root.file_name().and_then(|s| s.to_str()).unwrap_or("project");
                format!("ACTIVE: {} \u{2014} {}\n1 project(s)", name, normalize_path(&root.to_string_lossy()))
            } else {
                let mut lines = Vec::new();
                for p in &projects {
                    let active_tag = if normalize_path(&p.path) == normalize_path(&root.to_string_lossy()) {
                        "ACTIVE: "
                    } else {
                        "  "
                    };
                    lines.push(format!("{}{}{} \u{2014} {}", active_tag, p.id, p.alias.as_ref().map(|a| format!(" ({})", a)).unwrap_or_default(), p.path));
                }
                lines.push(format!("{} project(s)", projects.len()));
                lines.join("\n")
            }
        }
        "current_project" => {
            let name = root.file_name().and_then(|s| s.to_str()).unwrap_or("project");
            format!("{} \u{2014} {}", name, normalize_path(&root.to_string_lossy()))
        }
        "slash" => {
            let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("/projectmem help");
            handle_slash_command(cmd, Some(&root))
        }
        _ => format!("projectmem tool error: Unknown tool '{}'", name),
    }
}

pub fn handle_mcp_message(req: &Value) -> Option<Value> {
    handle_mcp_message_with_root(req, None)
}

pub fn handle_mcp_message_with_root(req: &Value, default_root: Option<&str>) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");

    match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "serverInfo": {
                    "name": "projectmem",
                    "version": "0.3.5"
                },
                "capabilities": {
                    "tools": {}
                },
                "instructions": "You are connected to projectmem \u{2014} a mandatory project memory + judgment layer."
            }
        })),
        "notifications/initialized" => None,
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "tools": mcp_tools_list()
            }
        })),
        "tools/call" => {
            let params = req.get("params");
            let name = params
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = params
                .and_then(|p| p.get("arguments"))
                .cloned()
                .unwrap_or_else(|| json!({}));

            let result_text = execute_mcp_tool_with_root(name, &args, default_root);
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [
                        {
                            "type": "text",
                            "text": result_text
                        }
                    ]
                }
            }))
        }
        _ => {
            if id.is_some() {
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("Method not found: {}", method)
                    }
                }))
            } else {
                None
            }
        }
    }
}

pub fn run_mcp_server() -> i32 {
    run_mcp_server_with_root(None)
}

pub fn run_mcp_server_with_root(default_root: Option<&str>) -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    let mut line = String::new();
    while let Ok(n) = reader.read_line(&mut line) {
        if n == 0 {
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            line.clear();
            continue;
        }

        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => {
                line.clear();
                continue;
            }
        };

        let resp = handle_mcp_message_with_root(&req, default_root);

        if let Some(r) = resp
            && let Ok(serialized) = serde_json::to_string(&r) {
                let _ = writeln!(writer, "{}", serialized);
                let _ = writer.flush();
            }

        line.clear();
    }

    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projectmem::store::initialize;
    use tempfile::tempdir;

    #[test]
    fn test_mcp_tools_execution() {
        let tmp = tempdir().unwrap();
        initialize(Some(tmp.path()), Some("MCP test")).unwrap();

        let root = tmp.path();
        let log_res = tool_log_issue(root, "Bug in MCP", Some("src/mcp.rs:10")).unwrap();
        assert!(log_res.contains("Logged issue #0001"));

        let att_res = tool_record_attempt(root, "Tried buffer check", Some("failed"), None, None, None, None).unwrap();
        assert!(att_res.contains("Recorded failed attempt on #0001"));

        let fix_res = tool_record_fix(root, "Fixed buffer handling", None, None).unwrap();
        assert!(fix_res.contains("Fixed issue #0001"));

        let dec_res = tool_add_decision(root, "Use fixed size buffer", None, None).unwrap();
        assert!(dec_res.contains("Recorded decision"));

        let note_res = tool_add_note(root, "gotcha: buffer flush required", None).unwrap();
        assert!(note_res.contains("Recorded note"));

        let sum = tool_get_summary(root);
        assert!(sum.contains("- [DONE] #0001 Bug in MCP"));
        let issue_doc = tool_get_issue(root, "0001");
        assert!(issue_doc.contains("Fixed buffer handling"));

        let stale_res = tool_staleness(root, None);
        assert!(stale_res.contains("No stale memories found") || stale_res.contains("potentially stale"));

        let struct_res = tool_structure(root);
        assert!(struct_res.contains("stats") || struct_res.contains("root"));

        let heat_res = tool_heatmap(root);
        assert!(heat_res.contains("score") || heat_res.contains("top_hotspots"));
    }
}
