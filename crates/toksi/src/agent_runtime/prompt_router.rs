// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/agent_runtime/prompt_router.rs
// created: 2026-11-28

//! Non-destructive prompt router & refactor planner for `<toksi-siagent>`.
//! Routes prompts to the appropriate OrchestratorMode and externally staged
//! `<neo>/agents/rules/` + `<neo>/agents/skills/` assets without mutating
//! source prompt files unless explicit `--apply` is requested.

#![deny(unsafe_code)]

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::agent_runtime::mode_router::{resolve_mode_spec, OrchestratorMode};
use crate::rules::skills_repo::{
    detect_neo_root, read_agent_instructions_template, read_rule_markdown, SkillsRepoConfig,
};
use crate::util::paths::write_file_atomic;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptRoutePlan {
    pub original_prompt: String,
    pub recommended_mode: String,
    pub primary_model: String,
    pub fallback_model: String,
    pub active_rules: Vec<String>,
    pub matched_skills: Vec<String>,
    pub neo_root_detected: Option<String>,
    pub instructions_template_found: bool,
    pub non_destructive: bool,
    pub refactored_prompt: String,
}

/// Classify a raw user prompt into the best-matching `OrchestratorMode`.
pub fn classify_prompt_mode(prompt: &str) -> OrchestratorMode {
    let lower = prompt.to_ascii_lowercase();
    if lower.contains("security") || lower.contains("sast") || lower.contains("vuln") || lower.contains("audit") {
        OrchestratorMode::AuditRedTeam
    } else if lower.contains("refactor") || lower.contains("optimize") || lower.contains("cleanup") {
        OrchestratorMode::RefactorOptimize
    } else if lower.contains("debug") || lower.contains("fix bug") || lower.contains("crash") || lower.contains("502") {
        OrchestratorMode::DebugHeal
    } else if lower.contains("test") || lower.contains("verify") || lower.contains("clippy") {
        OrchestratorMode::RunningTestsVerify
    } else if lower.contains("plan") || lower.contains("design") || lower.contains("architecture") {
        OrchestratorMode::PlanDecompose
    } else if lower.contains("research") || lower.contains("investigate") || lower.contains("explore") {
        OrchestratorMode::ResearchGround
    } else if lower.contains("doc") || lower.contains("readme") || lower.contains("changelog") {
        OrchestratorMode::DocumentLog
    } else {
        OrchestratorMode::WriteCodeBuild
    }
}

/// Build a non-destructive prompt routing and refactoring plan using externalized `<neo>/agents/` assets.
pub fn plan_prompt_route(prompt: &str) -> PromptRoutePlan {
    let mode = classify_prompt_mode(prompt);
    let spec = resolve_mode_spec(mode);
    let cfg = SkillsRepoConfig::load();
    let lower = prompt.to_ascii_lowercase();

    let mut active_rules = vec!["principles".to_string(), "caveman".to_string(), "ponytail".to_string()];
    if lower.contains("ascii") || lower.contains("encoding") || lower.contains("mojibake") {
        active_rules.push("ascii-only".to_string());
    }

    let mut matched_skills = Vec::new();
    for (needle, skill_name) in [
        ("investigate", "investigate-first"),
        ("refactor", "safe-refactor"),
        ("fix", "surgical-patch"),
        ("verify", "verify-and-stop"),
        ("migration", "migration"),
        ("schema", "migration"),
        ("ascii", "ascii-only"),
    ] {
        if lower.contains(needle) && !matched_skills.iter().any(|s| s == skill_name) {
            matched_skills.push(skill_name.to_string());
        }
    }

    let principles_len = read_rule_markdown("principles").len();
    let has_instr = read_agent_instructions_template().is_some();

    let skills_note = if matched_skills.is_empty() {
        "none".to_string()
    } else {
        matched_skills.join(", ")
    };
    let refactored_prompt = format!(
        "[mode={} model={} rules={} skills={} principles_bytes={}]\n{}",
        spec.mode_id,
        spec.primary_model,
        active_rules.join("+"),
        skills_note,
        principles_len,
        prompt.trim()
    );

    PromptRoutePlan {
        original_prompt: prompt.to_string(),
        recommended_mode: spec.mode_id,
        primary_model: spec.primary_model,
        fallback_model: spec.fallback_model,
        active_rules,
        matched_skills,
        neo_root_detected: cfg
            .neo_root
            .or_else(detect_neo_root)
            .map(|p| p.to_string_lossy().replace('\\', "/")),
        instructions_template_found: has_instr,
        non_destructive: true,
        refactored_prompt,
    }
}

/// Optionally writes the routed prompt to `target_path` ONLY when `apply` is true.
/// When `apply` is false (default), performs a pure non-destructive dry-run preview.
pub fn route_prompt_file(
    target_path: &Path,
    apply: bool,
) -> Result<PromptRoutePlan, String> {
    let raw = std::fs::read_to_string(target_path)
        .map_err(|e| format!("Failed reading '{}': {e}", target_path.display()))?;
    let plan = plan_prompt_route(&raw);
    if apply {
        let mut normalized = plan.refactored_prompt.replace("\r\n", "\n");
        if !normalized.ends_with('\n') {
            normalized.push('\n');
        }
        write_file_atomic(target_path, &normalized)
            .map_err(|e| format!("Failed writing routed prompt '{}': {e}", target_path.display()))?;
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_prompt_router_classification_and_non_destructive_preview() {
        assert_eq!(
            classify_prompt_mode("Run security SAST audit on plugins"),
            OrchestratorMode::AuditRedTeam
        );
        assert_eq!(
            classify_prompt_mode("Refactor router module safely"),
            OrchestratorMode::RefactorOptimize
        );

        let plan = plan_prompt_route("Fix gateway HTTP 502 and verify tests");
        assert!(plan.non_destructive);
        assert_eq!(plan.recommended_mode, "debug_heal");
        assert!(plan.refactored_prompt.is_ascii());
    }
}
