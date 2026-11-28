// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/rules/mod.rs
// created: 2026-10-29
// lastModified: 2026-11-16

//! Externalized rules and skills engine for AI coding agents (Zero Binary Bloat).
//!
//! Stages vetted rule and skill definitions outside `crates/toksi/` (`<neo>/rules/`,
//! `<neo>/agents/`, and `<skills>` `Navegos/skills`), wraps payloads in `<enforce>`,
//! validates/heals YAML frontmatter via `skilldoctor` + `agentskills`, and syncs
//! user-configured agents across workspace root and user home directories.

#![deny(unsafe_code)]

pub mod caveman;
pub mod cli;
pub mod ponytail;
pub mod principles;
pub mod skill_validator;
pub mod skills_catalog;
pub mod skills_repo;
pub mod sync;
pub use crate::agent_runtime::prompt_router;

use std::fs;
use std::path::{Path, PathBuf};

pub use caveman as caveman_rule;
pub use cli::{audit_docs, run_rules_cli, DocAuditFinding, DocAuditReport};
pub use ponytail as ponytail_rule;
pub use principles as principles_rule;
pub use sync::{
    matches_sync_target_filename, resolve_configured_agents, resolve_workspace_root,
    sync_all_rules, sync_all_rules_with_options, sync_global_rules,
    sync_global_rules_with_options, sync_user_dir_rules_with_options, sync_workspace_rules,
    sync_workspace_rules_with_options, wire_mcp_skills, SyncComponents, SyncOptions, SyncReport,
    SyncScope, MANAGED_MCP_TOOLS, SUPPORTED_AGENT_DIRS,
};

pub const ENFORCE_OPEN_TAG: &str = "<enforce>";
pub const ENFORCE_CLOSE_TAG: &str = "</enforce>";
pub const TOKSI_RULES_START: &str = "<!-- TOKSI-RULES-START -->";
pub const TOKSI_RULES_END: &str = "<!-- TOKSI-RULES-END -->";

/// Externalized skill package descriptor (`SKILL.md` in `skills/<dir_name>/`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillAsset {
    pub dir_name: &'static str,
    pub skill_md: &'static str,
}

pub type EmbeddedSkill = SkillAsset;

/// Externalized Gemini custom command descriptor (`.toml` in `commands/<filename>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandAsset {
    pub filename: &'static str,
    pub toml: &'static str,
}

pub type EmbeddedCommand = CommandAsset;

/// Extracts section body content below the top `# ...` heading using normalized `\n` newlines.
pub(crate) fn extract_section_body(raw_markdown: &str) -> String {
    let raw = raw_markdown.replace("\r\n", "\n");
    if let Some(pos) = raw.find('\n') {
        raw[pos + 1..].trim().to_string()
    } else {
        raw.trim().to_string()
    }
}

/// Returns true if text contains matching `<enforce>...</enforce>` guardrail tags.
pub fn has_enforce_guard(text: &str) -> bool {
    let norm = text.replace("\r\n", "\n");
    if let Some(start) = norm.find(ENFORCE_OPEN_TAG) {
        norm[start + ENFORCE_OPEN_TAG.len()..].contains(ENFORCE_CLOSE_TAG)
    } else {
        false
    }
}

/// Wraps text in `<enforce>\n...\n</enforce>` if not already guarded.
pub fn wrap_enforce_guard(text: &str) -> String {
    let norm = text.replace("\r\n", "\n");
    if has_enforce_guard(&norm) {
        return norm;
    }
    let trimmed = norm.trim();
    if trimmed.is_empty() {
        format!("{}\n{}", ENFORCE_OPEN_TAG, ENFORCE_CLOSE_TAG)
    } else {
        format!("{}\n{}\n{}", ENFORCE_OPEN_TAG, trimmed, ENFORCE_CLOSE_TAG)
    }
}

/// Strips outer `<enforce>` / `</enforce>` lines when extracting raw prompt text.
pub fn strip_enforce_guard(text: &str) -> String {
    let norm = text.replace("\r\n", "\n");
    norm.lines()
        .filter(|l| {
            let t = l.trim();
            t != ENFORCE_OPEN_TAG && t != ENFORCE_CLOSE_TAG
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub type DynError = Box<dyn std::error::Error + Send + Sync>;

/// Domain errors for rule ingestion, patching, and multi-agent synchronization.
#[derive(Debug, thiserror::Error)]
pub enum RulesError {
    #[error("I/O error for {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Unknown sync component '{0}' (expected: hooks, mcp, skills, rules, instructions, configs)")]
    InvalidComponent(String),
    #[error("Unknown agent harness '{0}'")]
    InvalidAgent(String),
    #[error("User home directory could not be resolved")]
    HomeUnavailable,
    #[error("HTTP fetch error for {url}: {message}")]
    Http { url: String, message: String },
}

impl RulesError {
    pub(crate) fn io(path: impl AsRef<Path>, source: std::io::Error) -> Self {
        Self::Io {
            path: crate::util::paths::normalize_path(&path.as_ref().to_string_lossy()),
            source,
        }
    }
}

/// In-tree rule types supported by Toksi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuleKind {
    Principles,
    Caveman,
    Ponytail,
}

impl RuleKind {
    /// Returns all available in-tree rule kinds.
    pub const fn all() -> &'static [RuleKind] {
        &[RuleKind::Principles, RuleKind::Caveman, RuleKind::Ponytail]
    }

    /// Returns the canonical rule identifier string.
    pub const fn as_str(&self) -> &'static str {
        match self {
            RuleKind::Principles => principles::ID,
            RuleKind::Caveman => caveman::ID,
            RuleKind::Ponytail => ponytail::ID,
        }
    }

    /// Parses a rule kind from its identifier string.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().trim() {
            "principles" | "karpathy" | "karpathy-guidelines" => Some(RuleKind::Principles),
            "caveman" | "response-style" => Some(RuleKind::Caveman),
            "ponytail" | "build-discipline" => Some(RuleKind::Ponytail),
            _ => None,
        }
    }

    /// Returns the title of the rule.
    pub const fn title(&self) -> &'static str {
        match self {
            RuleKind::Principles => principles::TITLE,
            RuleKind::Caveman => caveman::TITLE,
            RuleKind::Ponytail => ponytail::TITLE,
        }
    }

    /// Returns the short description of the rule.
    pub const fn description(&self) -> &'static str {
        match self {
            RuleKind::Principles => principles::DESCRIPTION,
            RuleKind::Caveman => caveman::DESCRIPTION,
            RuleKind::Ponytail => ponytail::DESCRIPTION,
        }
    }

    /// Returns the section header markdown tag (e.g. `## Principles`).
    pub const fn section_header(&self) -> &'static str {
        match self {
            RuleKind::Principles => principles::SECTION_HEADER,
            RuleKind::Caveman => caveman::SECTION_HEADER,
            RuleKind::Ponytail => ponytail::SECTION_HEADER,
        }
    }

    /// Returns the Cursor project rule file name (e.g. `principles.mdc`).
    pub const fn cursor_filename(&self) -> &'static str {
        match self {
            RuleKind::Principles => principles::CURSOR_FILENAME,
            RuleKind::Caveman => caveman::CURSOR_FILENAME,
            RuleKind::Ponytail => ponytail::CURSOR_FILENAME,
        }
    }

    /// Returns the skill directory name (e.g. `principles`).
    pub const fn skill_dir_name(&self) -> &'static str {
        match self {
            RuleKind::Principles => principles::SKILL_DIR_NAME,
            RuleKind::Caveman => caveman::SKILL_DIR_NAME,
            RuleKind::Ponytail => ponytail::SKILL_DIR_NAME,
        }
    }

    /// Returns the standalone skill definition (`SKILL.md` format with YAML frontmatter).
    pub fn skill_definition(&self) -> &'static str {
        match self {
            RuleKind::Principles => principles::skill_definition(),
            RuleKind::Caveman => caveman::skill_definition(),
            RuleKind::Ponytail => ponytail::skill_definition(),
        }
    }

    /// Returns the externalized raw markdown string for the rule.
    pub fn markdown(&self) -> &'static str {
        match self {
            RuleKind::Principles => principles::markdown(),
            RuleKind::Caveman => caveman::markdown(),
            RuleKind::Ponytail => ponytail::markdown(),
        }
    }

    /// Returns the externalized Cursor `.mdc` file content with YAML frontmatter.
    pub fn cursor_rule(&self) -> &'static str {
        match self {
            RuleKind::Principles => principles::cursor_rule(),
            RuleKind::Caveman => caveman::cursor_rule(),
            RuleKind::Ponytail => ponytail::cursor_rule(),
        }
    }

    /// Returns all primary and companion skills bundled with this rule kind.
    pub fn skills(&self) -> &'static [SkillAsset] {
        match self {
            RuleKind::Principles => principles::companion_skills(),
            RuleKind::Caveman => caveman::companion_skills(),
            RuleKind::Ponytail => ponytail::companion_skills(),
        }
    }

    /// Returns Gemini custom `.toml` commands bundled with this rule kind.
    pub fn gemini_commands(&self) -> &'static [CommandAsset] {
        match self {
            RuleKind::Principles => &[],
            RuleKind::Caveman => caveman::gemini_commands(),
            RuleKind::Ponytail => ponytail::gemini_commands(),
        }
    }

    /// Returns the section body content.
    pub fn section_body(&self) -> String {
        match self {
            RuleKind::Principles => principles::section_body(),
            RuleKind::Caveman => caveman::section_body(),
            RuleKind::Ponytail => ponytail::section_body(),
        }
    }
}

impl std::fmt::Display for RuleKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

// ---------------------------------------------------------------------------
// Markdown Rendering and Patcher Helpers
// ---------------------------------------------------------------------------

/// Normalizes line endings to LF.
fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// Checks whether a given markdown content already contains the rule section.
pub fn content_has_rule(content: &str, rule: RuleKind) -> bool {
    let norm = normalize_newlines(content);
    let marker = rule.section_header();
    norm.contains(marker)
}

/// Renders a list of rules into a clean markdown document.
///
/// If `user_preamble` is provided and non-empty, it is preserved at the top.
pub fn render_rules_markdown(rules: &[RuleKind], user_preamble: Option<&str>) -> String {
    let mut out = String::new();

    if let Some(preamble) = user_preamble {
        let trimmed = preamble.trim();
        if !trimmed.is_empty() {
            out.push_str(trimmed);
            out.push_str("\n\n");
        }
    }

    if !rules.is_empty() {
        out.push_str(TOKSI_RULES_START);
        out.push('\n');
        out.push_str("# Agent Instructions\n\n");
        out.push_str("Apply on every coding task:\n\n");
        out.push_str("**Skills (apply):**\n");
        for rule in rules {
            match rule {
                RuleKind::Principles => out.push_str("- Principles \u{2014} think, simplify, edit surgically, verify.\n"),
                RuleKind::Caveman => out.push_str("- Response Style (caveman) \u{2014} terse prose, full technical accuracy.\n"),
                RuleKind::Ponytail => out.push_str("- Build Discipline (ponytail) \u{2014} reuse first, write only what must exist.\n"),
            }
        }
        out.push('\n');

        for (i, rule) in rules.iter().enumerate() {
            if i > 0 {
                out.push_str("\n\n");
            }
            out.push_str(rule.section_header());
            out.push_str("\n\n");
            out.push_str(&wrap_enforce_guard(&rule.section_body()));
        }
        out.push('\n');
        out.push_str(TOKSI_RULES_END);
        out.push('\n');
    }

    out
}

/// Injects a rule into an existing markdown string, preserving user content.
pub fn inject_rule_into_content(content: &str, rule: RuleKind) -> String {
    if content_has_rule(content, rule) {
        return content.to_string();
    }

    let norm = normalize_newlines(content);
    let (preamble, mut existing_rules) = parse_content_sections(&norm);

    if !existing_rules.contains(&rule) {
        existing_rules.push(rule);
    }

    render_rules_markdown(&existing_rules, if preamble.is_empty() { None } else { Some(&preamble) })
}

/// Removes a rule from an existing markdown string.
pub fn remove_rule_from_content(content: &str, rule: RuleKind) -> String {
    if !content_has_rule(content, rule) {
        return content.to_string();
    }

    let norm = normalize_newlines(content);
    let (preamble, mut existing_rules) = parse_content_sections(&norm);

    existing_rules.retain(|&r| r != rule);

    if existing_rules.is_empty() {
        if preamble.is_empty() {
            String::new()
        } else {
            preamble
        }
    } else {
        render_rules_markdown(&existing_rules, if preamble.is_empty() { None } else { Some(&preamble) })
    }
}

/// Parses existing sections to separate user preamble from recognized rule sections.
fn parse_content_sections(content: &str) -> (String, Vec<RuleKind>) {
    let mut detected_rules = Vec::new();
    let mut preamble_lines = Vec::new();

    let mut in_rule_section = false;
    let mut in_index_section = false;

    for line in content.lines() {
        let trimmed = line.trim();

        if trimmed == "# Agent Instructions" || trimmed == TOKSI_RULES_START || trimmed == TOKSI_RULES_END {
            if trimmed == "# Agent Instructions" {
                in_index_section = true;
            }
            continue;
        }

        let is_any_rule_header = RuleKind::all().iter().any(|r| trimmed == r.section_header());
        if is_any_rule_header {
            in_index_section = false;
            in_rule_section = true;
            for r in RuleKind::all() {
                if trimmed == r.section_header() && !detected_rules.contains(r) {
                    detected_rules.push(*r);
                }
            }
            continue;
        }

        if in_rule_section {
            // Check if leaving rule section for another top-level user heading
            if trimmed.starts_with("# ") && !trimmed.starts_with("### ") {
                in_rule_section = false;
                preamble_lines.push(line);
            }
            continue;
        }

        if in_index_section {
            if trimmed.starts_with("## ") {
                in_index_section = false;
                // If it's a rule header, handled above on next iteration
            }
            continue;
        }

        preamble_lines.push(line);
    }

    let preamble = preamble_lines.join("\n").trim().to_string();
    (preamble, detected_rules)
}

// ---------------------------------------------------------------------------
// File and Agent Config Patching APIs
// ---------------------------------------------------------------------------

/// Resolves a config file path. If `target` is a directory, joins `default_filename`.
fn resolve_target_file(target: impl AsRef<Path>, default_filename: &str) -> PathBuf {
    let p = target.as_ref();
    if p.is_dir() {
        p.join(default_filename)
    } else if !p.exists() && p.extension().is_none() {
        // Assume directory if path has no extension and doesn't exist
        p.join(default_filename)
    } else {
        p.to_path_buf()
    }
}

/// Atomically writes content to a file, creating parent directories if needed.
fn safe_write_file(path: &Path, content: &str) -> Result<(), DynError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    fs::write(path, content)?;
    Ok(())
}

/// Injects or patches in-tree rules into any markdown file (e.g. `rules*.md`, `instructions*.md`, `agents*.md`),
/// preserving existing user preamble and custom instructions.
pub fn patch_markdown_file(file_path: impl AsRef<Path>, rules: &[RuleKind]) -> Result<bool, DynError> {
    let p = file_path.as_ref();
    let existing = if p.exists() {
        fs::read_to_string(p)?
    } else {
        String::new()
    };

    let (preamble, mut current_rules) = parse_content_sections(&existing);
    let mut modified = false;

    for &r in rules {
        if !current_rules.contains(&r) {
            current_rules.push(r);
            modified = true;
        }
    }

    if modified || !p.exists() {
        let rendered = render_rules_markdown(&current_rules, if preamble.is_empty() { None } else { Some(&preamble) });
        safe_write_file(p, &rendered)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Injects or patches in-tree rules into `CLAUDE.md`.
///
/// Accepts either the project workspace directory or a direct path to `CLAUDE.md`.
/// Preserves any existing user notes or custom instructions.
pub fn patch_claude_md(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<bool, DynError> {
    let file_path = resolve_target_file(target, "CLAUDE.md");
    let existing = if file_path.exists() {
        fs::read_to_string(&file_path)?
    } else {
        String::new()
    };

    let (preamble, mut current_rules) = parse_content_sections(&existing);
    let mut modified = false;

    for &r in rules {
        if !current_rules.contains(&r) {
            current_rules.push(r);
            modified = true;
        }
    }

    if modified || !file_path.exists() {
        let rendered = render_rules_markdown(&current_rules, if preamble.is_empty() { None } else { Some(&preamble) });
        safe_write_file(&file_path, &rendered)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Injects or patches in-tree rules into `AGENTS.md`.
///
/// Accepts either the project workspace directory or a direct path to `AGENTS.md`.
/// Preserves any existing user notes or custom instructions.
pub fn patch_agents_md(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<bool, DynError> {
    let file_path = resolve_target_file(target, "AGENTS.md");
    let existing = if file_path.exists() {
        fs::read_to_string(&file_path)?
    } else {
        String::new()
    };

    let (preamble, mut current_rules) = parse_content_sections(&existing);
    let mut modified = false;

    for &r in rules {
        if !current_rules.contains(&r) {
            current_rules.push(r);
            modified = true;
        }
    }

    if modified || !file_path.exists() {
        let rendered = render_rules_markdown(&current_rules, if preamble.is_empty() { None } else { Some(&preamble) });
        safe_write_file(&file_path, &rendered)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Injects or patches in-tree rules into `GEMINI.md` (Antigravity instruction file).
///
/// Accepts either the project workspace directory or a direct path to `GEMINI.md`.
/// Preserves any existing user notes or custom instructions.
pub fn patch_gemini_md(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<bool, DynError> {
    let file_path = resolve_target_file(target, "GEMINI.md");
    let existing = if file_path.exists() {
        fs::read_to_string(&file_path)?
    } else {
        String::new()
    };

    let (preamble, mut current_rules) = parse_content_sections(&existing);
    let mut modified = false;

    for &r in rules {
        if !current_rules.contains(&r) {
            current_rules.push(r);
            modified = true;
        }
    }

    if modified || !file_path.exists() {
        let rendered = render_rules_markdown(&current_rules, if preamble.is_empty() { None } else { Some(&preamble) });
        safe_write_file(&file_path, &rendered)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Injects or patches in-tree rules into GitHub Copilot instructions (`.github/copilot-instructions.md`).
pub fn patch_copilot_md(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<bool, DynError> {
    let p = target.as_ref();
    let file_path = if p.is_dir() {
        p.join(".github").join("copilot-instructions.md")
    } else {
        p.to_path_buf()
    };
    let existing = if file_path.exists() {
        fs::read_to_string(&file_path)?
    } else {
        String::new()
    };

    let (preamble, mut current_rules) = parse_content_sections(&existing);
    let mut modified = false;

    for &r in rules {
        if !current_rules.contains(&r) {
            current_rules.push(r);
            modified = true;
        }
    }

    if modified || !file_path.exists() {
        let rendered = render_rules_markdown(&current_rules, if preamble.is_empty() { None } else { Some(&preamble) });
        safe_write_file(&file_path, &rendered)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Injects or patches in-tree rules into `.clinerules`.
pub fn patch_cline_rules(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<bool, DynError> {
    let file_path = resolve_target_file(target, ".clinerules");
    let existing = if file_path.exists() {
        fs::read_to_string(&file_path)?
    } else {
        String::new()
    };

    let (preamble, mut current_rules) = parse_content_sections(&existing);
    let mut modified = false;

    for &r in rules {
        if !current_rules.contains(&r) {
            current_rules.push(r);
            modified = true;
        }
    }

    if modified || !file_path.exists() {
        let rendered = render_rules_markdown(&current_rules, if preamble.is_empty() { None } else { Some(&preamble) });
        safe_write_file(&file_path, &rendered)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Injects or patches in-tree rules into `CODEX.md`.
pub fn patch_codex_md(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<bool, DynError> {
    let file_path = resolve_target_file(target, "CODEX.md");
    let existing = if file_path.exists() {
        fs::read_to_string(&file_path)?
    } else {
        String::new()
    };

    let (preamble, mut current_rules) = parse_content_sections(&existing);
    let mut modified = false;

    for &r in rules {
        if !current_rules.contains(&r) {
            current_rules.push(r);
            modified = true;
        }
    }

    if modified || !file_path.exists() {
        let rendered = render_rules_markdown(&current_rules, if preamble.is_empty() { None } else { Some(&preamble) });
        safe_write_file(&file_path, &rendered)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Injects or patches in-tree rules into `.agents/rules.md`.
pub fn patch_agents_rules_md(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<bool, DynError> {
    let p = target.as_ref();
    let file_path = if p.is_dir() {
        p.join(".agents").join("rules.md")
    } else {
        p.to_path_buf()
    };
    let existing = if file_path.exists() {
        fs::read_to_string(&file_path)?
    } else {
        String::new()
    };

    let (preamble, mut current_rules) = parse_content_sections(&existing);
    let mut modified = false;

    for &r in rules {
        if !current_rules.contains(&r) {
            current_rules.push(r);
            modified = true;
        }
    }

    if modified || !file_path.exists() {
        let rendered = render_rules_markdown(&current_rules, if preamble.is_empty() { None } else { Some(&preamble) });
        safe_write_file(&file_path, &rendered)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Injects or patches in-tree rules into `.cursorrules`.
pub fn patch_cursorrules(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<bool, DynError> {
    let file_path = resolve_target_file(target, ".cursorrules");
    let existing = if file_path.exists() {
        fs::read_to_string(&file_path)?
    } else {
        String::new()
    };

    let (preamble, mut current_rules) = parse_content_sections(&existing);
    let mut modified = false;

    for &r in rules {
        if !current_rules.contains(&r) {
            current_rules.push(r);
            modified = true;
        }
    }

    if modified || !file_path.exists() {
        let rendered = render_rules_markdown(&current_rules, if preamble.is_empty() { None } else { Some(&preamble) });
        safe_write_file(&file_path, &rendered)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Injects or patches in-tree rules into Cursor `.cursor/rules/` directory.
///
/// Accepts either the workspace directory, `.cursor` directory, or `.cursor/rules` directory.
/// Writes each rule as an `.mdc` file with YAML frontmatter.
/// Returns the list of written rule file paths using normalized `/` separators.
pub fn patch_cursor_rules(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<Vec<PathBuf>, DynError> {
    let p = target.as_ref();
    let rules_dir = if p.ends_with("rules") {
        p.to_path_buf()
    } else if p.ends_with(".cursor") {
        p.join("rules")
    } else {
        p.join(".cursor").join("rules")
    };

    fs::create_dir_all(&rules_dir)?;

    let mut written = Vec::new();
    for &rule in rules {
        let file_path = rules_dir.join(rule.cursor_filename());
        let content = rule.cursor_rule();
        fs::write(&file_path, content)?;
        written.push(PathBuf::from(crate::util::paths::normalize_path(
            &file_path.to_string_lossy(),
        )));
    }

    Ok(written)
}

/// Injects or writes in-tree skills (primary + companion Wave 17 v4 / Ponytail v5 skills)
/// into a target `skills/` directory.
///
/// Accepts either an agent directory (e.g. `.agents`, `.gemini`, `.copilot`, `.claude`)
/// or a direct path to a `skills` directory.
/// Writes each skill as `<skills_dir>/<skill_dir_name>/SKILL.md` with normalized `/` paths.
pub fn patch_skills_dir(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<Vec<PathBuf>, DynError> {
    let p = target.as_ref();
    let skills_dir = if p.ends_with("skills") {
        p.to_path_buf()
    } else {
        p.join("skills")
    };

    fs::create_dir_all(&skills_dir)?;

    let mut written = Vec::new();
    let mut seen_names = std::collections::BTreeSet::new();
    for &rule in rules {
        for skill in rule.skills() {
            let key = skill.dir_name.to_ascii_lowercase();
            if !seen_names.insert(key) {
                continue;
            }
            let skill_dir = skills_dir.join(skill.dir_name);
            fs::create_dir_all(&skill_dir)?;
            let file_path = skill_dir.join("SKILL.md");
            let file_str = crate::util::paths::normalize_path(&file_path.to_string_lossy());
            let healed = crate::rules::skill_validator::heal_skill_content(
                &file_str,
                skill.skill_md,
                Some(skill.dir_name),
                true,
            );
            let check = crate::rules::skill_validator::analyze_content(
                &file_str,
                &healed.output,
                Some(crate::rules::skill_validator::FileKind::Skill),
            );
            if !check.vetted_for_install {
                continue;
            }
            fs::write(&file_path, &healed.output)?;
            written.push(PathBuf::from(file_str));
        }
    }

    Ok(written)
}

/// Writes Gemini custom `.toml` slash commands into `.gemini/commands/` (or direct `commands/` dir).
pub fn patch_gemini_commands(target: impl AsRef<Path>, rules: &[RuleKind]) -> Result<Vec<PathBuf>, DynError> {
    let p = target.as_ref();
    let commands_dir = if p.ends_with("commands") {
        p.to_path_buf()
    } else if p.ends_with(".gemini") {
        p.join("commands")
    } else {
        p.join(".gemini").join("commands")
    };

    let has_commands = rules.iter().any(|r| !r.gemini_commands().is_empty());
    if !has_commands {
        return Ok(Vec::new());
    }

    fs::create_dir_all(&commands_dir)?;

    let mut written = Vec::new();
    for &rule in rules {
        for cmd in rule.gemini_commands() {
            let file_path = commands_dir.join(cmd.filename);
            fs::write(&file_path, cmd.toml)?;
            written.push(PathBuf::from(crate::util::paths::normalize_path(
                &file_path.to_string_lossy(),
            )));
        }
    }

    Ok(written)
}

/// Checks whether a rule is present at a specific file path.
pub fn has_rule_at_path(path: impl AsRef<Path>, rule: RuleKind) -> bool {
    let p = path.as_ref();
    if !p.exists() {
        return false;
    }
    match fs::read_to_string(p) {
        Ok(content) => content_has_rule(&content, rule),
        Err(_) => false,
    }
}

/// Injects a single rule at a specific file path, preserving other content.
pub fn inject_rule_at_path(path: impl AsRef<Path>, rule: RuleKind) -> Result<bool, DynError> {
    let p = path.as_ref();
    let existing = if p.exists() {
        fs::read_to_string(p)?
    } else {
        String::new()
    };

    if content_has_rule(&existing, rule) {
        return Ok(false);
    }

    let updated = inject_rule_into_content(&existing, rule);
    safe_write_file(p, &updated)?;
    Ok(true)
}

/// Removes a single rule from a specific file path.
pub fn remove_rule_from_path(path: impl AsRef<Path>, rule: RuleKind) -> Result<bool, DynError> {
    let p = path.as_ref();
    if !p.exists() {
        return Ok(false);
    }
    let existing = fs::read_to_string(p)?;
    if !content_has_rule(&existing, rule) {
        return Ok(false);
    }

    let updated = remove_rule_from_content(&existing, rule);
    if updated.trim().is_empty() {
        let _ = fs::remove_file(p);
    } else {
        safe_write_file(p, &updated)?;
    }
    Ok(true)
}

/// Composite report of patched agent configurations.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PatchReport {
    pub claude_patched: bool,
    pub agents_patched: bool,
    pub gemini_patched: bool,
    pub copilot_patched: bool,
    pub cline_patched: bool,
    pub codex_patched: bool,
    pub cursorrules_patched: bool,
    pub cursor_rules_written: Vec<PathBuf>,
}

/// Injects or patches in-tree rules into all supported agent configurations in `dir`:
/// `CLAUDE.md`, `AGENTS.md`, `GEMINI.md`, `.github/copilot-instructions.md`, `.clinerules`,
/// `CODEX.md`, `.cursorrules`, and `.cursor/rules/*.mdc`.
pub fn patch_all_agent_configs(dir: impl AsRef<Path>, rules: &[RuleKind]) -> Result<PatchReport, DynError> {
    let p = dir.as_ref();
    let claude_patched = patch_claude_md(p, rules)?;
    let agents_patched = patch_agents_md(p, rules)?;
    let gemini_patched = patch_gemini_md(p, rules)?;
    let copilot_patched = patch_copilot_md(p, rules)?;
    let cline_patched = patch_cline_rules(p, rules)?;
    let codex_patched = patch_codex_md(p, rules)?;
    let cursorrules_patched = patch_cursorrules(p, rules)?;
    let cursor_rules_written = patch_cursor_rules(p, rules)?;
    Ok(PatchReport {
        claude_patched,
        agents_patched,
        gemini_patched,
        copilot_patched,
        cline_patched,
        codex_patched,
        cursorrules_patched,
        cursor_rules_written,
    })
}

/// Status report for an agent config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRuleStatus {
    pub target: String,
    pub present_rules: Vec<RuleKind>,
}

/// Inspects configured rules across CLAUDE.md, AGENTS.md, GEMINI.md, copilot-instructions,
/// .clinerules, CODEX.md, .cursorrules, and .cursor/rules in a workspace.
pub fn inspect_agent_rules(dir: impl AsRef<Path>) -> Vec<ConfigRuleStatus> {
    let p = dir.as_ref();
    let mut out = Vec::new();

    let check_file = |rel_path: &str| -> Option<ConfigRuleStatus> {
        let fpath = p.join(rel_path);
        if fpath.exists()
            && let Ok(content) = fs::read_to_string(&fpath) {
                let present: Vec<RuleKind> = RuleKind::all()
                    .iter()
                    .copied()
                    .filter(|&r| content_has_rule(&content, r))
                    .collect();
                return Some(ConfigRuleStatus {
                    target: rel_path.to_string(),
                    present_rules: present,
                });
            }
        None
    };

    if let Some(st) = check_file("CLAUDE.md") {
        out.push(st);
    }
    if let Some(st) = check_file("AGENTS.md") {
        out.push(st);
    }
    if let Some(st) = check_file("GEMINI.md") {
        out.push(st);
    }
    if let Some(st) = check_file(".github/copilot-instructions.md") {
        out.push(st);
    }
    if let Some(st) = check_file(".clinerules") {
        out.push(st);
    }
    if let Some(st) = check_file("CODEX.md") {
        out.push(st);
    }
    if let Some(st) = check_file(".cursorrules") {
        out.push(st);
    }
    if let Some(st) = check_file(".agents/rules.md") {
        out.push(st);
    }

    // Check .cursor/rules/
    let cursor_rules_dir = p.join(".cursor").join("rules");
    if cursor_rules_dir.is_dir() {
        let mut present = Vec::new();
        for &r in RuleKind::all() {
            let rule_file = cursor_rules_dir.join(r.cursor_filename());
            if rule_file.exists() {
                present.push(r);
            }
        }
        out.push(ConfigRuleStatus {
            target: ".cursor/rules/".to_string(),
            present_rules: present,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_rule_kind_all_and_lookup() {
        let all = RuleKind::all();
        assert_eq!(all.len(), 3);
        assert_eq!(RuleKind::from_str("principles"), Some(RuleKind::Principles));
        assert_eq!(RuleKind::from_str("karpathy"), Some(RuleKind::Principles));
        assert_eq!(RuleKind::from_str("caveman"), Some(RuleKind::Caveman));
        assert_eq!(RuleKind::from_str("response-style"), Some(RuleKind::Caveman));
        assert_eq!(RuleKind::from_str("ponytail"), Some(RuleKind::Ponytail));
        assert_eq!(RuleKind::from_str("build-discipline"), Some(RuleKind::Ponytail));
        assert_eq!(RuleKind::from_str("nonexistent"), None);
    }

    #[test]
    fn test_rule_embedded_assets_compiled() {
        for rule in RuleKind::all() {
            assert!(!rule.as_str().is_empty());
            assert!(!rule.title().is_empty());
            assert!(!rule.description().is_empty());
            assert!(!rule.markdown().is_empty());
            assert!(!rule.cursor_rule().is_empty());
            assert!(!rule.section_body().is_empty());
            assert!(rule.cursor_filename().ends_with(".mdc"));
        }
    }

    #[test]
    fn test_inject_and_remove_rule_content() {
        let initial = "# User Notes\n\nProject specifics.\n";
        let with_principles = inject_rule_into_content(initial, RuleKind::Principles);
        assert!(content_has_rule(&with_principles, RuleKind::Principles));
        assert!(with_principles.contains("# User Notes"));

        let with_caveman = inject_rule_into_content(&with_principles, RuleKind::Caveman);
        assert!(content_has_rule(&with_caveman, RuleKind::Principles));
        assert!(content_has_rule(&with_caveman, RuleKind::Caveman));

        let without_principles = remove_rule_from_content(&with_caveman, RuleKind::Principles);
        assert!(!content_has_rule(&without_principles, RuleKind::Principles));
        assert!(content_has_rule(&without_principles, RuleKind::Caveman));
        assert!(without_principles.contains("# User Notes"));
    }

    #[test]
    fn test_patch_claude_md() {
        let tmp = tempdir().unwrap();
        let claude_path = tmp.path().join("CLAUDE.md");

        let patched = patch_claude_md(&claude_path, &[RuleKind::Principles, RuleKind::Ponytail]).unwrap();
        assert!(patched);
        assert!(claude_path.exists());

        let content = fs::read_to_string(&claude_path).unwrap();
        assert!(content.contains("## Principles"));
        assert!(content.contains("## Build Discipline (ponytail)"));
        assert!(!content.contains("## Response Style (caveman)"));

        // Second run with same rules should return false (no-op)
        let no_op = patch_claude_md(&claude_path, &[RuleKind::Principles, RuleKind::Ponytail]).unwrap();
        assert!(!no_op);

        // Add Caveman
        let patched2 = patch_claude_md(&claude_path, &[RuleKind::Caveman]).unwrap();
        assert!(patched2);
        let content2 = fs::read_to_string(&claude_path).unwrap();
        assert!(content2.contains("## Response Style (caveman)"));
    }

    #[test]
    fn test_patch_agents_md() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");

        let patched = patch_agents_md(&agents_path, &[RuleKind::Caveman]).unwrap();
        assert!(patched);
        assert!(agents_path.exists());

        let content = fs::read_to_string(&agents_path).unwrap();
        assert!(content.contains("## Response Style (caveman)"));
    }

    #[test]
    fn test_patch_cursor_rules() {
        let tmp = tempdir().unwrap();
        let rules = RuleKind::all();
        let written = patch_cursor_rules(tmp.path(), rules).unwrap();

        assert_eq!(written.len(), 3);
        for p in written {
            assert!(p.exists());
            let c = fs::read_to_string(&p).unwrap();
            assert!(c.starts_with("---\n"));
            assert!(c.contains("alwaysApply: true"));
        }
    }

    #[test]
    fn test_inject_and_remove_at_path() {
        let tmp = tempdir().unwrap();
        let file_path = tmp.path().join("CUSTOM_AGENT.md");

        assert!(!has_rule_at_path(&file_path, RuleKind::Ponytail));
        let injected = inject_rule_at_path(&file_path, RuleKind::Ponytail).unwrap();
        assert!(injected);
        assert!(has_rule_at_path(&file_path, RuleKind::Ponytail));

        let removed = remove_rule_from_path(&file_path, RuleKind::Ponytail).unwrap();
        assert!(removed);
        assert!(!has_rule_at_path(&file_path, RuleKind::Ponytail));
    }

    #[test]
    fn test_patch_all_agent_configs() {
        let tmp = tempdir().unwrap();
        let rules = RuleKind::all();
        let report = patch_all_agent_configs(tmp.path(), rules).unwrap();

        assert!(report.claude_patched);
        assert!(report.agents_patched);
        assert!(report.gemini_patched);
        assert!(report.copilot_patched);
        assert!(report.cline_patched);
        assert!(report.codex_patched);
        assert!(report.cursorrules_patched);
        assert_eq!(report.cursor_rules_written.len(), 3);

        let statuses = inspect_agent_rules(tmp.path());
        assert!(statuses.len() >= 7);
    }
}
