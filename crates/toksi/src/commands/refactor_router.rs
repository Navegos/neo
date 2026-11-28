// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/commands/refactor_router.rs
// created: 2026-11-28

//! CLI command handler for `toksi refactor-router`.
//! Non-destructive by default (prints dry-run routing/refactor plan); only mutates
//! a file when `--apply` is explicitly supplied alongside a file path.

#![deny(unsafe_code)]

use std::path::Path;

use crate::agent_runtime::prompt_router::{plan_prompt_route, route_prompt_file};

pub fn run_refactor_router_cli(args: &[String]) -> i32 {
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: toksi refactor-router <prompt-or-file> [--apply] [--json]\n\
             Routes prompts through <toksi-siagent> 22-mode taxonomy and externalized <neo>/agents/rules/.\n\
             Non-destructive by default; pass --apply to overwrite a prompt file atomically."
        );
        return if args.is_empty() { 1 } else { 0 };
    }

    let apply = args.iter().any(|a| a == "--apply");
    let json_mode = args.iter().any(|a| a == "--json");
    let input_parts: Vec<&str> = args
        .iter()
        .filter(|a| *a != "--apply" && *a != "--json")
        .map(String::as_str)
        .collect();
    if input_parts.is_empty() {
        eprintln!("toksi refactor-router: missing prompt or target file path");
        return 1;
    }

    let candidate_path = Path::new(input_parts[0]);
    let plan = if input_parts.len() == 1 && candidate_path.is_file() {
        match route_prompt_file(candidate_path, apply) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("toksi refactor-router: {e}");
                return 1;
            }
        }
    } else {
        plan_prompt_route(&input_parts.join(" "))
    };

    if json_mode {
        match serde_json::to_string_pretty(&plan) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("toksi refactor-router: json error: {e}");
                return 1;
            }
        }
    } else {
        println!(
            "mode={} primary={} fallback={} neo_root={} instructions_template={} applied={}",
            plan.recommended_mode,
            plan.primary_model,
            plan.fallback_model,
            plan.neo_root_detected.as_deref().unwrap_or("none"),
            plan.instructions_template_found,
            apply && candidate_path.is_file()
        );
        println!("rules: {}", plan.active_rules.join(", "));
        if !plan.matched_skills.is_empty() {
            println!("skills: {}", plan.matched_skills.join(", "));
        }
        println!("\n{}", plan.refactored_prompt);
    }

    0
}
