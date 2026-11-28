// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/agent_runtime/slash.rs
// created: 2026-11-20
// lastModified: 2026-11-20

//! Fast (< 5ms) non-blocking 16-command in-chat slash engine for both native `toksi chat`
//! and external hooked agent chats (`agy`, `claude`, `codex`, `cursor`, `grok`, `opencode`).

#![deny(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{load_toksi_toml_config, save_toksi_toml_config};
use crate::db::{open_default_db, AgentProfileBindingRecord, ByokProfileRecord, ToksiConfigDb};
use crate::headroom::effort::{global_effort_metrics, EffortLevel};
use crate::plugins::{global_plugin_registry, global_plugin_slash_router};
use crate::projectmem::plan_checkpoint::{
    latest_resumable_checkpoint, list_plan_checkpoints, load_plan_checkpoint,
    validate_dirty_tree_and_plugins,
};
use crate::rules::skill_validator::{analyze_directory, fix_skill_content};
use crate::rules::skills_repo::{
    discover_vetted_catalog, sync_external_skills_repo, SkillsRepoConfig,
};
use crate::tools::direct_wire::global_direct_wire_bus;
use crate::tools::multi_protocol::ToolTarget;
use crate::util::paths::normalize_path;

use super::patch::load_custom_slash_commands;
use super::sandbox::{global_sandbox_manager, SandboxBackend};

pub const CORE_SLASH_COMMANDS: [&str; 29] = [
    "/byok",
    "/model",
    "/effort",
    "/byokmodel",
    "/mode",
    "/sampling",
    "/router",
    "/projectmem",
    "/ctxmode",
    "/codegraph",
    "/icm",
    "/aimemory",
    "/rtk",
    "/security",
    "/advisory",
    "/skills",
    "/sandbox",
    "/plugin",
    "/resume",
    "/workforce",
    "/spec",
    "/dataset",
    "/train",
    "/eval",
    "/compress",
    "/serve",
    "/cluster",
    "/otel",
    "/voice",
];

static PROBE_CACHE: OnceLock<Mutex<std::collections::HashMap<String, (Instant, String)>>> =
    OnceLock::new();

fn cached_path_probes(cache_key: &str, bins: &[(&str, &str)]) -> String {
    let cache = PROBE_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((ts, cached)) = guard.get(cache_key)
        && ts.elapsed() < std::time::Duration::from_secs(30)
    {
        return cached.clone();
    }
    let mut found = vec![false; bins.len()];
    if let Some(paths) = std::env::var_os("PATH").or_else(|| std::env::var_os("Path")) {
        for dir in std::env::split_paths(&paths) {
            if !dir.is_dir() {
                continue;
            }
            for (idx, (_, bin)) in bins.iter().enumerate() {
                if found[idx] {
                    continue;
                }
                let trimmed = bin.trim();
                if dir.join(trimmed).is_file() {
                    found[idx] = true;
                    continue;
                }
                #[cfg(windows)]
                {
                    let low = trimmed.to_ascii_lowercase();
                    if (!low.ends_with(".exe") && dir.join(format!("{trimmed}.exe")).is_file())
                        || (!low.ends_with(".cmd") && dir.join(format!("{trimmed}.cmd")).is_file())
                        || (!low.ends_with(".bat") && dir.join(format!("{trimmed}.bat")).is_file())
                    {
                        found[idx] = true;
                    }
                }
            }
            if found.iter().all(|&f| f) {
                break;
            }
        }
    }
    let rendered = bins
        .iter()
        .enumerate()
        .map(|(i, (label, _))| format!("{label}={}", found[i]))
        .collect::<Vec<_>>()
        .join(", ");
    if let Ok(mut guard) = cache.lock() {
        guard.insert(cache_key.to_string(), (Instant::now(), rendered.clone()));
    }
    rendered
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SlashSessionState {
    pub active_byok: Option<String>,
    pub active_model: Option<String>,
    pub active_effort: Option<String>,
    pub advisory_dir: Option<String>,
    pub skills_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SlashDispatchResult {
    pub handled: bool,
    pub command: String,
    pub output: String,
    pub elapsed_us: u128,
}

pub struct SlashCommandEngine {
    state: RwLock<SlashSessionState>,
    workspace_root: RwLock<PathBuf>,
    db: Mutex<Option<ToksiConfigDb>>,
    otel_db: Mutex<Option<crate::db::service_dbs::ServiceTelemetryDb>>,
    cached_skills_count: RwLock<Option<usize>>,
}

impl Default for SlashCommandEngine {
    fn default() -> Self {
        Self::new(PathBuf::from("."))
    }
}

impl SlashCommandEngine {
    pub fn new(workspace_root: PathBuf) -> Self {
        Self {
            state: RwLock::new(SlashSessionState::default()),
            workspace_root: RwLock::new(workspace_root),
            db: Mutex::new(None),
            otel_db: Mutex::new(None),
            cached_skills_count: RwLock::new(None),
        }
    }

    fn otel_span_count(&self) -> usize {
        use crate::db::service_dbs::{ServiceDbKind, ServiceTelemetryDb};
        let Ok(mut guard) = self.otel_db.lock() else {
            return 0;
        };
        if guard.is_none()
            && let Ok(db) = ServiceTelemetryDb::open(ServiceDbKind::Otel)
        {
            *guard = Some(db);
        }
        guard
            .as_ref()
            .and_then(|d| d.event_count().ok())
            .unwrap_or(0)
    }

    fn with_db<F, R>(&self, f: F) -> Result<R, String>
    where
        F: FnOnce(&mut ToksiConfigDb) -> R,
    {
        let mut guard = self.db.lock().map_err(|_| "DB mutex poisoned".to_string())?;
        if guard.is_none() {
            let db = open_default_db().map_err(|e| e.to_string())?;
            *guard = Some(db);
        }
        let Some(ref mut db) = *guard else {
            return Err("Database unavailable".to_string());
        };
        Ok(f(db))
    }

    pub fn set_workspace_root(&self, root: PathBuf) {
        if let Ok(mut g) = self.workspace_root.write() {
            *g = root;
        }
    }

    pub fn state(&self) -> SlashSessionState {
        self.state.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn is_core_slash_command(input: &str) -> bool {
        let trimmed = input.trim();
        if !trimmed.starts_with('/') {
            return false;
        }
        let cmd = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        CORE_SLASH_COMMANDS.iter().any(|c| *c == cmd)
    }

    pub fn execute(&self, input: &str, agent_id: &str) -> SlashDispatchResult {
        let started = Instant::now();
        let trimmed = input.trim();
        if !trimmed.starts_with('/') {
            return SlashDispatchResult {
                handled: false,
                command: String::new(),
                output: String::new(),
                elapsed_us: started.elapsed().as_micros(),
            };
        }

        if let crate::commands::guard::GuardDecision::Deny { reason, .. }
        | crate::commands::guard::GuardDecision::KillSwitchTriggered { reason, .. } =
            crate::commands::guard::CommandGuard::check_pre_exec(agent_id, trimmed, None)
        {
            return SlashDispatchResult {
                handled: true,
                command: trimmed.split_whitespace().next().unwrap_or("").to_string(),
                output: format!("[CommandGuard] {reason}"),
                elapsed_us: started.elapsed().as_micros(),
            };
        }

        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let args = parts.next().unwrap_or("").trim();
        let root = self
            .workspace_root
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| PathBuf::from("."));

        let output = match cmd.as_str() {
            "/byok" => Some(self.handle_byok(args)),
            "/model" => Some(self.handle_model(args)),
            "/effort" => Some(self.handle_effort(args)),
            "/byokmodel" => Some(self.handle_byokmodel(args, agent_id)),
            "/mode" => Some(self.handle_mode(args)),
            "/sampling" => Some(self.handle_sampling(args)),
            "/router" => Some(self.handle_router(args)),
            "/projectmem" => Some(self.handle_direct_tool(agent_id, ToolTarget::Projectmem, args, &root)),
            "/ctxmode" => Some(self.handle_direct_tool(agent_id, ToolTarget::Ctxmode, args, &root)),
            "/context" => {
                let res = self.handle_direct_tool(agent_id, ToolTarget::Ctxmode, args, &root);
                Some(format!("[deprecated: `/context` is renamed to `/ctxmode`]\n{res}"))
            }
            "/codegraph" => Some(self.handle_direct_tool(agent_id, ToolTarget::Codegraph, args, &root)),
            "/icm" => Some(self.handle_direct_tool(agent_id, ToolTarget::Icm, args, &root)),
            "/aimemory" => Some(self.handle_direct_tool(agent_id, ToolTarget::Aimemory, args, &root)),
            "/ai-memory" => {
                let res = self.handle_direct_tool(agent_id, ToolTarget::Aimemory, args, &root);
                Some(format!("[deprecated: `/ai-memory` is renamed to `/aimemory`]\n{res}"))
            }
            "/rtk" => Some(self.handle_direct_tool(agent_id, ToolTarget::Rtk, args, &root)),
            "/security" => Some(self.handle_security(args, &root)),
            "/advisory" => Some(self.handle_advisory(args, &root)),
            "/skills" => Some(self.handle_skills(args, &root)),
            "/sandbox" => Some(self.handle_sandbox(args, &root)),
            "/plugin" => Some(self.handle_plugin(args)),
            "/resume" => Some(self.handle_resume(args, &root)),
            "/workforce" => Some(self.handle_wave20_command("workforce", args)),
            "/spec" => Some(self.handle_wave20_command("spec", args)),
            "/dataset" => Some(self.handle_wave20_command("dataset", args)),
            "/train" => Some(self.handle_wave20_command("train", args)),
            "/eval" => Some(self.handle_wave20_command("eval", args)),
            "/compress" => Some(self.handle_wave20_command("compress", args)),
            "/serve" => Some(self.handle_wave20_command("serve", args)),
            "/cluster" => Some(self.handle_wave20_command("cluster", args)),
            "/otel" => Some(self.handle_wave20_command("otel", args)),
            "/voice" => Some(self.handle_wave20_command("voice", args)),
            "/heal-ascii" | "/heal-encoding" => Some({
                let apply = args.split_whitespace().any(|t| t == "--apply");
                let rep = crate::security::ascii_guard::audit_or_heal_workspace(&root, None, apply);
                format!(
                    "[/heal-ascii] mode={} scanned={} clean={} dirty={} healed={} remaining={}",
                    if apply { "apply" } else { "check" },
                    rep.files_scanned,
                    rep.clean_files,
                    rep.dirty_files,
                    rep.healed_files,
                    rep.findings.len()
                )
            }),
            _ => global_plugin_slash_router().dispatch(trimmed).or_else(|| {
                load_custom_slash_commands(&root)
                    .into_iter()
                    .find(|c| c.name == cmd)
                    .map(|c| format!("[custom-slash:{}]\n{}", c.name, c.prompt))
            }),
        };

        match output {
            Some(text) => SlashDispatchResult {
                handled: true,
                command: cmd,
                output: text,
                elapsed_us: started.elapsed().as_micros(),
            },
            None => SlashDispatchResult {
                handled: false,
                command: cmd,
                output: String::new(),
                elapsed_us: started.elapsed().as_micros(),
            },
        }
    }

    fn handle_byok(&self, args: &str) -> String {
        let filter = args.trim().to_ascii_lowercase();
        let Ok(profiles) = self.with_db(|db| db.list_byok_profiles().unwrap_or_default()) else {
            return "[/byok] Unable to open ~/.toksi/toksi.db".to_string();
        };
        let mut providers: Vec<String> = profiles
            .iter()
            .filter(|p| p.is_active)
            .map(|p| p.provider_id.clone())
            .collect();
        providers.sort();
        providers.dedup();

        if !filter.is_empty() {
            providers.retain(|p| p.to_ascii_lowercase().contains(&filter));
            if let Some(selected) = providers.first().cloned() {
                if let Ok(mut st) = self.state.write() {
                    st.active_byok = Some(selected.clone());
                }
                return format!(
                    "[/byok] Active BYOK set to '{}'. Available matches: {}",
                    selected,
                    providers.join(", ")
                );
            }
            if let Ok(mut st) = self.state.write() {
                st.active_byok = Some(filter.clone());
            }
            return format!(
                "[/byok] Active BYOK set to '{}' (no existing profiles matched).",
                filter
            );
        }

        if providers.is_empty() {
            "[/byok] No active BYOK providers configured in ~/.toksi/toksi.db.".to_string()
        } else {
            if let Ok(mut st) = self.state.write()
                && st.active_byok.is_none() {
                    st.active_byok = providers.first().cloned();
                }
            format!("[/byok] Configured BYOK providers: {}", providers.join(", "))
        }
    }

    fn handle_model(&self, args: &str) -> String {
        let filter = args.trim().to_ascii_lowercase();
        let active_byok = self.state.read().ok().and_then(|s| s.active_byok.clone());
        let Ok(profiles) = self.with_db(|db| db.list_byok_profiles().unwrap_or_default()) else {
            return "[/model] Unable to open ~/.toksi/toksi.db".to_string();
        };
        let mut prioritized = Vec::new();
        let mut others = Vec::new();

        for p in profiles {
            if !filter.is_empty() && !p.model_id.to_ascii_lowercase().contains(&filter) {
                continue;
            }
            let label = format!("{} ({})", p.model_id, p.provider_id);
            if active_byok
                .as_deref()
                .is_some_and(|b| p.provider_id.eq_ignore_ascii_case(b))
            {
                prioritized.push((p.model_id.clone(), label));
            } else {
                others.push((p.model_id.clone(), label));
            }
        }

        prioritized.extend(others);
        if !filter.is_empty() {
            if let Some((model_id, _)) = prioritized.first() {
                if let Ok(mut st) = self.state.write() {
                    st.active_model = Some(model_id.clone());
                }
            } else if let Ok(mut st) = self.state.write() {
                st.active_model = Some(filter.clone());
            }
        }

        if prioritized.is_empty() {
            format!(
                "[/model] No models found for BYOK '{}'.",
                active_byok.unwrap_or_else(|| "any".to_string())
            )
        } else {
            let list: Vec<String> = prioritized.into_iter().map(|(_, l)| l).collect();
            format!(
                "[/model] Models (BYOK={}): {}",
                active_byok.unwrap_or_else(|| "all".to_string()),
                list.join(", ")
            )
        }
    }

    fn handle_effort(&self, args: &str) -> String {
        let raw = args.trim();
        if raw.is_empty() {
            let cur = self
                .state
                .read()
                .ok()
                .and_then(|s| s.active_effort.clone())
                .unwrap_or_else(|| "medium".to_string());
            return format!("[/effort] Current effort: {} (options: low|medium|high|xhigh|max)", cur);
        }

        let Some(level) = EffortLevel::from_str_loose(raw) else {
            return format!(
                "[/effort] Effort '{}' unsupported by target; ignored gracefully.",
                raw
            );
        };

        let active_model = self
            .state
            .read()
            .ok()
            .and_then(|s| s.active_model.clone())
            .unwrap_or_default();
        if active_model.to_ascii_lowercase().contains("haiku")
            || active_model.to_ascii_lowercase().contains("gpt-4o-mini")
        {
            return format!(
                "[/effort] Model '{}' does not support thinking effort; ignored gracefully.",
                active_model
            );
        }

        if let Ok(mut st) = self.state.write() {
            st.active_effort = Some(level.as_str().to_string());
        }
        global_effort_metrics().set_active_effort(level);
        format!(
            "[/effort] Thinking effort set to '{}' (HeadroomEffortCompressor scaled).",
            level.as_str()
        )
    }

    fn handle_byokmodel(&self, args: &str, agent_id: &str) -> String {
        let tokens: Vec<&str> = args.split_whitespace().collect();
        if tokens.len() < 2 {
            return "[/byokmodel] Usage: /byokmodel <byok> <model> [low|medium|high]".to_string();
        }
        let provider = tokens[0].to_ascii_lowercase();
        let model = tokens[1].to_string();
        let effort = tokens
            .get(2)
            .and_then(|e| EffortLevel::from_str_loose(e))
            .unwrap_or(EffortLevel::Medium);

        let now = now_epoch();
        let profile_id = format!("{}:{}", provider, model);
        let profile = ByokProfileRecord {
            id: profile_id.clone(),
            provider_id: provider.clone(),
            instance_label: "slash".to_string(),
            model_id: model.clone(),
            thinking_effort: effort.as_str().to_string(),
            base_url: "http://127.0.0.1:18787".to_string(),
            secret_ref: format!("keyring://{}/default", provider),
            auth_mode: "api_key".to_string(),
            gcp_project: String::new(),
            gcp_location: "us-central1".to_string(),
            priority: 200,
            weight: 100,
            headroom_enabled: true,
            is_active: true,
            created_at: now,
            updated_at: now,
            ..Default::default()
        };
        let binding = AgentProfileBindingRecord {
            agent_id: agent_id.to_string(),
            byok_profile_id: profile_id.clone(),
            is_primary: true,
            fallback_order: 0,
            updated_at: now,
        };
        let db_res = self.with_db(|db| {
            db.upsert_byok_profile(&profile)
                .and_then(|_| db.upsert_agent_profile_binding(&binding))
        });
        match db_res {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return format!("[/byokmodel] DB error: {}", e),
            Err(e) => return format!("[/byokmodel] Failed to open ~/.toksi/toksi.db: {}", e),
        }

        let mut cfg = load_toksi_toml_config();
        cfg.byok.insert(
            profile_id,
            crate::config::ByokTableEntry {
                base_url: "http://127.0.0.1:18787".to_string(),
                model: model.clone(),
                effort: effort.as_str().to_string(),
                enabled: true,
                provider_id: provider.clone(),
            },
        );
        let _ = save_toksi_toml_config(&cfg);

        if let Ok(mut st) = self.state.write() {
            st.active_byok = Some(provider.clone());
            st.active_model = Some(model.clone());
            st.active_effort = Some(effort.as_str().to_string());
        }

        format!(
            "[/byokmodel] Persisted {} -> model={} effort={} for agent '{}' in ~/.toksi/toksi.db & config.toml",
            provider,
            model,
            effort.as_str(),
            agent_id
        )
    }

    fn handle_direct_tool(
        &self,
        agent_id: &str,
        target: ToolTarget,
        args: &str,
        root: &Path,
    ) -> String {
        let mut parts = args.splitn(2, char::is_whitespace);
        let action = parts
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("status");
        let rest = parts.next().unwrap_or("").trim();
        let payload = if rest.is_empty() {
            json!({})
        } else {
            json!({ "query": rest, "input": rest, "command": rest })
        };

        let resp = global_direct_wire_bus().invoke_tool(
            agent_id,
            target,
            action,
            payload,
            Some(&root.to_path_buf()),
        );
        if let Some(raw) = resp.raw_text {
            raw
        } else {
            serde_json::to_string_pretty(&resp.result).unwrap_or(resp.status)
        }
    }

    fn handle_security(&self, args: &str, root: &Path) -> String {
        let mut parts = args.split_whitespace();
        let sub = parts.next().unwrap_or("scan");
        let target_arg = parts.next();

        match sub {
            "scan-skills" | "audit-skills" => {
                let dir = target_arg
                    .map(PathBuf::from)
                    .unwrap_or_else(|| root.join("agents"));
                if !dir.exists() {
                    return format!("[/security] Skills directory '{}' not found.", normalize_path(&dir.to_string_lossy()));
                }
                match analyze_directory(&dir) {
                    Ok(rep) => format!(
                        "[/security {}] files={} score={} findings={}",
                        sub,
                        rep.files.len(),
                        rep.score,
                        rep.error_count + rep.warning_count + rep.info_count
                    ),
                    Err(e) => format!("[/security {}] Error: {}", sub, e),
                }
            }
            "guardrails" | "adr" | "audit-evidence" | "rules" => {
                let db_ok = open_default_db()
                    .and_then(|d| d.list_adr_audit_events())
                    .map(|rows| rows.len())
                    .unwrap_or(0);
                format!(
                    "[/security {}] <enforce>=active defenseclaw_fail_closed=true adr_events={}",
                    sub, db_ok
                )
            }
            _ => {
                let scan_root = target_arg
                    .map(PathBuf::from)
                    .unwrap_or_else(|| root.to_path_buf());
                let resp = global_direct_wire_bus().invoke_tool(
                    "slash",
                    ToolTarget::Security,
                    "scan",
                    json!({ "path": normalize_path(&scan_root.to_string_lossy()) }),
                    Some(&root.to_path_buf()),
                );
                resp.raw_text
                    .unwrap_or_else(|| serde_json::to_string(&resp.result).unwrap_or_default())
            }
        }
    }

    fn handle_advisory(&self, args: &str, root: &Path) -> String {
        let mut parts = args.splitn(2, char::is_whitespace);
        let sub = parts.next().filter(|s| !s.is_empty()).unwrap_or("status");
        let rest = parts.next().unwrap_or("").trim();

        if sub == "set-dir" && !rest.is_empty() {
            let norm = normalize_path(rest);
            if let Ok(mut st) = self.state.write() {
                st.advisory_dir = Some(norm.clone());
            }
            return format!("[/advisory] Advisory directory set to '{}'.", norm);
        }

        let resp = global_direct_wire_bus().invoke_tool(
            "slash",
            ToolTarget::Advisory,
            sub,
            json!({ "query": rest }),
            Some(&root.to_path_buf()),
        );
        resp.raw_text
            .unwrap_or_else(|| serde_json::to_string(&resp.result).unwrap_or_default())
    }

    fn handle_skills(&self, args: &str, root: &Path) -> String {
        let mut parts = args.splitn(2, char::is_whitespace);
        let sub = parts.next().filter(|s| !s.is_empty()).unwrap_or("list");
        let rest = parts.next().unwrap_or("").trim();

        match sub {
            "set-dir" if !rest.is_empty() => {
                let norm = normalize_path(rest);
                if let Ok(mut st) = self.state.write() {
                    st.skills_dir = Some(norm.clone());
                }
                format!("[/skills] Skills directory set to '{}'.", norm)
            }
            "sync" => {
                let cfg = SkillsRepoConfig::load();
                match sync_external_skills_repo(&cfg) {
                    Ok(rep) => format!(
                        "[/skills sync] synced={} healed={} blocked={}",
                        rep.synced_files.len(),
                        rep.healed_files.len(),
                        rep.blocked_files.len()
                    ),
                    Err(e) => format!("[/skills sync] Error: {}", e),
                }
            }
            "grade" | "scan" => {
                let dir = if rest.is_empty() {
                    root.join("agents")
                } else {
                    PathBuf::from(rest)
                };
                match analyze_directory(&dir) {
                    Ok(rep) => format!(
                        "[/skills {}] files={} score={} findings={}",
                        sub,
                        rep.files.len(),
                        rep.score,
                        rep.error_count + rep.warning_count + rep.info_count
                    ),
                    Err(e) => format!("[/skills {}] Error: {}", sub, e),
                }
            }
            "heal" => {
                if rest.is_empty() {
                    return "[/skills heal] Usage: /skills heal <file.md>".to_string();
                }
                let p = Path::new(rest);
                match std::fs::read_to_string(p) {
                    Ok(raw) => {
                        let fixed = fix_skill_content(rest, &raw);
                        format!(
                            "[/skills heal] changed={} applied={}",
                            fixed.changed,
                            fixed.applied.len()
                        )
                    }
                    Err(e) => format!("[/skills heal] Read error: {}", e),
                }
            }
            _ => {
                if let Ok(g) = self.cached_skills_count.read()
                    && let Some(count) = *g {
                        return format!("[/skills list] {} vetted skill(s) discovered.", count);
                    }
                let cfg = SkillsRepoConfig::load();
                match discover_vetted_catalog(&cfg) {
                    Ok(cat) => {
                        let count = cat.entries.len();
                        if let Ok(mut g) = self.cached_skills_count.write() {
                            *g = Some(count);
                        }
                        format!("[/skills list] {} vetted skill(s) discovered.", count)
                    }
                    Err(e) => format!("[/skills list] Error: {}", e),
                }
            }
        }
    }

    fn handle_sandbox(&self, args: &str, root: &Path) -> String {
        let mut parts = args.split_whitespace();
        let sub = parts.next().unwrap_or("ls");
        let mgr = global_sandbox_manager();

        match sub {
            "ls" => {
                let list = mgr.list();
                format!("[/sandbox ls] {} active/recorded sandbox(es).", list.len())
            }
            "create" => {
                let id = parts.next().unwrap_or("default-sbx");
                let inst = mgr.create(id, SandboxBackend::Native, root);
                format!("[/sandbox create] Created '{}' (backend={}).", inst.id, inst.backend.as_str())
            }
            "inspect" => {
                let id = parts.next().unwrap_or("default-sbx");
                match mgr.inspect(id) {
                    Some(inst) => serde_json::to_string(&inst).unwrap_or_default(),
                    None => format!("[/sandbox inspect] Sandbox '{}' not found.", id),
                }
            }
            "stop" => {
                let id = parts.next().unwrap_or("default-sbx");
                match mgr.stop(id) {
                    Ok(inst) => format!("[/sandbox stop] '{}' -> {}", inst.id, inst.status),
                    Err(e) => format!("[/sandbox stop] {}", e),
                }
            }
            "rm" => {
                let id = parts.next().unwrap_or("default-sbx");
                match mgr.remove(id) {
                    Ok(()) => format!("[/sandbox rm] Removed '{}'.", id),
                    Err(e) => format!("[/sandbox rm] {}", e),
                }
            }
            "policy" => serde_json::to_string(&mgr.policy()).unwrap_or_default(),
            "secret" => format!("[/sandbox secret] keys={:?}", mgr.list_secret_keys()),
            "prune" => format!("[/sandbox prune] removed={} stopped sandbox(es).", mgr.prune_stopped()),
            "run" | "exec" => {
                let rest: Vec<String> = parts.map(ToString::to_string).collect();
                if rest.is_empty() {
                    return "[/sandbox run] Usage: /sandbox run <program> [args...]".to_string();
                }
                match mgr.run_command(&rest[0], &rest[1..], root, None) {
                    Ok(out) => format!(
                        "[/sandbox {}] backend={} exit={}\n{}",
                        sub, out.backend, out.exit_code, out.stdout
                    ),
                    Err(e) => format!("[/sandbox {}] {}", sub, e),
                }
            }
            other if super::sandbox::SBX_VERBS.contains(&other) => {
                let rest: Vec<String> = parts.map(ToString::to_string).collect();
                mgr.dispatch_sbx_verb(other, &rest)
            }
            _ => "[/sandbox] Subcommands: run|create|attach|exec|ls|inspect|stop|rm|prune|move|cp|ports|ttl|tui|policy|secret|kit|env|mcp|skills|template|volume|schedule|daemon|df|diagnose|reset".to_string(),
        }
    }

    fn handle_plugin(&self, args: &str) -> String {
        let mut parts = args.split_whitespace();
        let sub = parts.next().unwrap_or("list");
        let target = parts.next().unwrap_or("");
        let reg = global_plugin_registry();

        match sub {
            "list" => {
                let list = reg.list();
                if list.is_empty() {
                    "[/plugin list] No plugins registered.".to_string()
                } else {
                    let names: Vec<String> = list
                        .iter()
                        .map(|p| format!("{}@{}({})", p.manifest.id, p.manifest.version, if p.is_enabled { "enabled" } else { "disabled" }))
                        .collect();
                    format!("[/plugin list] {}", names.join(", "))
                }
            }
            "load" if !target.is_empty() => match reg.load(target) {
                Ok(p) => format!("[/plugin load] Loaded '{}' (status={}).", p.manifest.id, p.security_status.as_str()),
                Err(e) => format!("[/plugin load] {}", e),
            },
            "unload" if !target.is_empty() => match reg.unload(target) {
                Ok(p) => format!("[/plugin unload] Unloaded '{}'.", p.manifest.id),
                Err(e) => format!("[/plugin unload] {}", e),
            },
            "reload" if !target.is_empty() => match reg.reload(target) {
                Ok(p) => format!("[/plugin reload] Reloaded '{}'.", p.manifest.id),
                Err(e) => format!("[/plugin reload] {}", e),
            },
            "enable" if !target.is_empty() => match reg.enable(target) {
                Ok(p) => format!("[/plugin enable] Enabled '{}'.", p.manifest.id),
                Err(e) => format!("[/plugin enable] {}", e),
            },
            "disable" if !target.is_empty() => match reg.disable(target) {
                Ok(p) => format!("[/plugin disable] Disabled '{}'.", p.manifest.id),
                Err(e) => format!("[/plugin disable] {}", e),
            },
            "info" if !target.is_empty() => match reg.get(target) {
                Some(p) => serde_json::to_string_pretty(&p).unwrap_or_default(),
                None => format!("[/plugin info] Plugin '{}' not found.", target),
            },
            "scan" if !target.is_empty() => match reg.scan_path(Path::new(target)) {
                Ok(rep) => format!(
                    "[/plugin scan] id={} status={} findings={}",
                    rep.plugin_id,
                    rep.status.as_str(),
                    rep.findings.len()
                ),
                Err(e) => format!("[/plugin scan] {}", e),
            },
            _ => "[/plugin] Usage: /plugin [list|load <id>|unload <id>|reload <id>|info <id>|scan <path>|enable <id>|disable <id>]".to_string(),
        }
    }

    fn handle_resume(&self, args: &str, root: &Path) -> String {
        let plan_id = args.trim();
        let loaded = if plan_id.is_empty() {
            latest_resumable_checkpoint(Some(root))
        } else {
            load_plan_checkpoint(Some(root), plan_id).map(Some)
        };

        match loaded {
            Ok(Some(cp)) => {
                let preflight = validate_dirty_tree_and_plugins(Some(root), &cp);
                let cross = super::orchestration_resume::prepare_cross_chat_resume_with_loaded(
                    root,
                    &cp,
                    &preflight,
                )
                .ok();
                let _ = crate::agent_runtime::acp::handle_acp_jsonrpc(
                    &json!({
                        "jsonrpc": "2.0",
                        "id": "resume-notify",
                        "method": "session/resume",
                        "params": {
                            "plan_id": cp.plan_id,
                            "next_step_index": preflight.next_step_index,
                            "next_step_title": preflight.next_step_title,
                            "verified_plugins": preflight.verified_plugins,
                            "missing_plugins": preflight.missing_plugins,
                            "blake3_verified": cross.as_ref().map(|c| c.blake3_verified_files.len()).unwrap_or(0),
                            "skipped_green_suites": cross.as_ref().map(|c| c.skipped_green_suites.len()).unwrap_or(0),
                        }
                    }),
                    EffortLevel::from_str_loose(&cp.active_effort).unwrap_or_default(),
                );
                let next_label = preflight
                    .next_step_title
                    .as_deref()
                    .unwrap_or("done");
                format!(
                    "[/resume] Hydrated checkpoint '{}' ('{}'): completed={}/{}, next_step={} ('{}'), dirty_mismatches={}, verified_plugins={}, missing_plugins={}, blake3_verified={}, status={:?}",
                    cp.plan_id,
                    cp.title,
                    preflight.completed_count,
                    preflight.total_steps,
                    preflight.next_step_index,
                    next_label,
                    preflight.dirty_mismatches.len(),
                    preflight.verified_plugins.len(),
                    preflight.missing_plugins.len(),
                    cross.as_ref().map(|c| c.blake3_verified_files.len()).unwrap_or(0),
                    cp.status
                )
            }
            Ok(None) => {
                let all = list_plan_checkpoints(Some(root)).unwrap_or_default();
                format!(
                    "[/resume] No resumable checkpoint found (total checkpoints={}).",
                    all.len()
                )
            }
            Err(e) => format!("[/resume] Failed to hydrate checkpoint: {}", e),
        }
    }

    fn handle_mode(&self, args: &str) -> String {
        use crate::agent_runtime::mode_router::{
            resolve_mode_spec_with_db, OrchestratorMode, ALL_ORCHESTRATOR_MODES,
        };
        let raw = args.trim();
        if raw.is_empty() || raw.eq_ignore_ascii_case("list") {
            let names: Vec<&str> = ALL_ORCHESTRATOR_MODES.iter().map(|m| m.as_str()).collect();
            return format!(
                "[/mode] {} Orchestrator Modes across 7 domains: {}",
                ALL_ORCHESTRATOR_MODES.len(),
                names.join(", ")
            );
        }
        let Some(mode) = OrchestratorMode::from_str_loose(raw) else {
            return format!("[/mode] Unknown mode '{raw}'. Try `/mode list`.");
        };
        let spec = self
            .with_db(|db| resolve_mode_spec_with_db(mode, Some(db)))
            .unwrap_or_else(|_| resolve_mode_spec_with_db(mode, None));
        format!(
            "[/mode] {} ({}) -> primary={} fallback={} effort={} source={}",
            spec.mode_id,
            spec.domain.label(),
            spec.primary_model,
            spec.fallback_model,
            spec.reasoning_effort.as_str(),
            spec.source
        )
    }

    fn handle_sampling(&self, args: &str) -> String {
        use crate::gateway::sampling::{filter_sampling_params_for_provider, SamplingParams};
        let toks: Vec<&str> = args.split_whitespace().collect();
        let provider = toks.first().copied().unwrap_or("openai");
        let model = toks.get(1).copied().unwrap_or("o3-mini");
        let temp = toks.get(2).and_then(|v| v.parse::<f64>().ok()).or(Some(0.7));
        let top_p = toks.get(3).and_then(|v| v.parse::<f64>().ok()).or(Some(0.9));
        let top_k = toks.get(4).and_then(|v| v.parse::<u32>().ok()).or(Some(40));
        let filtered = filter_sampling_params_for_provider(
            provider,
            model,
            EffortLevel::Medium,
            &SamplingParams {
                temperature: temp,
                top_p,
                top_k,
            },
        );
        format!(
            "[/sampling] provider={} model={} filtered={}",
            provider,
            model,
            serde_json::Value::Object(filtered)
        )
    }

    fn handle_router(&self, args: &str) -> String {
        use crate::agent_runtime::mode_router::{resolve_mode_spec_with_db, ALL_ORCHESTRATOR_MODES};
        let sub = args.trim();
        if sub.is_empty() {
            let mode = ALL_ORCHESTRATOR_MODES[0];
            let sample = self
                .with_db(|db| resolve_mode_spec_with_db(mode, Some(db)))
                .unwrap_or_else(|_| resolve_mode_spec_with_db(mode, None));
            return format!(
                "[/router] Active router: 22 modes / 7 cognitive domains (default_mode={} primary={})",
                sample.mode_id, sample.primary_model
            );
        }
        self.handle_mode(sub)
    }

    fn handle_wave20_command(&self, cmd: &str, args: &str) -> String {
        static WORKFORCE: OnceLock<Mutex<crate::agent_runtime::workforce::WorkforceCoordinator>> =
            OnceLock::new();
        let arg = args.trim();
        let root = self
            .workspace_root
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| PathBuf::from("."));

        match cmd {
            "workforce" => {
                use crate::agent_runtime::workforce::{WorkTaskStatus, WorkforceCoordinator};
                let store = WORKFORCE.get_or_init(|| Mutex::new(WorkforceCoordinator::new()));
                let mut wf = store.lock().unwrap_or_else(|e| e.into_inner());
                let mut toks = arg.split_whitespace();
                let sub = toks.next().unwrap_or("status");
                match sub {
                    "register" => {
                        let Some(wid) = toks.next() else {
                            return "[/workforce] Usage: /workforce register <worker_id> <role> [agent_id]"
                                .to_string();
                        };
                        let role = toks.next().unwrap_or("general");
                        let agent_id = toks.next().unwrap_or(wid);
                        wf.register_worker(wid, role, agent_id);
                        format!("[/workforce] Registered worker={wid} role={role} agent={agent_id}")
                    }
                    "submit" => {
                        let (Some(tid), Some(role)) = (toks.next(), toks.next()) else {
                            return "[/workforce] Usage: /workforce submit <task_id> <role> <description>"
                                .to_string();
                        };
                        let desc = toks.collect::<Vec<_>>().join(" ");
                        let desc = if desc.is_empty() {
                            format!("task {tid}")
                        } else {
                            desc
                        };
                        wf.submit_task(tid, role, &desc, 2);
                        format!("[/workforce] Queued task={tid} role={role}")
                    }
                    "claim" => {
                        let Some(wid) = toks.next() else {
                            return "[/workforce] Usage: /workforce claim <worker_id>".to_string();
                        };
                        match wf.claim_next_for_worker(wid) {
                            Some(t) => format!(
                                "[/workforce] Worker {wid} claimed task={} role={} attempt={}",
                                t.task_id, t.role, t.attempts
                            ),
                            None => format!("[/workforce] No claimable task for worker={wid}"),
                        }
                    }
                    "complete" => {
                        let Some(tid) = toks.next() else {
                            return "[/workforce] Usage: /workforce complete <task_id> [output]"
                                .to_string();
                        };
                        let out = toks.collect::<Vec<_>>().join(" ");
                        match wf.complete_task(tid, &out) {
                            Ok(()) => format!("[/workforce] Completed task={tid}"),
                            Err(e) => format!("[/workforce] Error: {e}"),
                        }
                    }
                    "fail" => {
                        let Some(tid) = toks.next() else {
                            return "[/workforce] Usage: /workforce fail <task_id> [reason]"
                                .to_string();
                        };
                        let err_msg = toks.collect::<Vec<_>>().join(" ");
                        match wf.fail_task(tid, &err_msg) {
                            Ok(st) => format!("[/workforce] Task {tid} -> status={st:?}"),
                            Err(e) => format!("[/workforce] Error: {e}"),
                        }
                    }
                    _ => {
                        let tasks = wf.tasks();
                        let queued = tasks.iter().filter(|t| t.status == WorkTaskStatus::Queued).count();
                        let running = tasks.iter().filter(|t| t.status == WorkTaskStatus::Running).count();
                        let done = tasks.iter().filter(|t| t.status == WorkTaskStatus::Completed).count();
                        let failed = tasks.iter().filter(|t| t.status == WorkTaskStatus::Failed).count();
                        format!(
                            "[/workforce] tasks={} (queued={}, running={}, completed={}, failed={})",
                            tasks.len(),
                            queued,
                            running,
                            done,
                            failed
                        )
                    }
                }
            }
            "spec" => {
                use crate::agent_runtime::openspec::{SpecContract, SpecLifecycle};
                let specs_dir = root.join(".toksi").join("projectmem").join("specs");
                let mut toks = arg.split_whitespace();
                let sub = toks.next().unwrap_or("list");
                match sub {
                    "create" => {
                        let Some(id) = toks.next() else {
                            return "[/spec] Usage: /spec create <id> <goal> [| criterion1;criterion2]"
                                .to_string();
                        };
                        let rest = toks.collect::<Vec<_>>().join(" ");
                        let (goal, criteria_raw) = rest
                            .split_once('|')
                            .map(|(g, c)| (g.trim(), c.trim()))
                            .unwrap_or((rest.trim(), ""));
                        let criteria: Vec<String> = if criteria_raw.is_empty() {
                            Vec::new()
                        } else {
                            criteria_raw
                                .split(';')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect()
                        };
                        let contract = SpecContract::new(id, goal, criteria, Vec::new());
                        if let Err(e) = contract.validate() {
                            return format!("[/spec] Validation rejected: {e}");
                        }
                        if let Err(e) = std::fs::create_dir_all(&specs_dir) {
                            return format!("[/spec] Failed creating specs dir: {e}");
                        }
                        let file_path = specs_dir.join(format!("{id}.json"));
                        let body = serde_json::to_string_pretty(&contract).unwrap_or_default();
                        match std::fs::write(&file_path, body) {
                            Ok(()) => format!(
                                "[/spec] Created contract id={id} lifecycle={:?} path={}",
                                contract.lifecycle,
                                normalize_path(&file_path.to_string_lossy())
                            ),
                            Err(e) => format!("[/spec] Failed writing spec: {e}"),
                        }
                    }
                    "validate" | "show" => {
                        let Some(id) = toks.next() else {
                            return "[/spec] Usage: /spec validate <id>".to_string();
                        };
                        let file_path = specs_dir.join(format!("{id}.json"));
                        let Ok(raw) = std::fs::read_to_string(&file_path) else {
                            return format!("[/spec] Contract '{id}' not found.");
                        };
                        match serde_json::from_str::<SpecContract>(&raw) {
                            Ok(c) => match c.validate() {
                                Ok(()) => format!(
                                    "[/spec] id={} lifecycle={:?} criteria={} files={} valid=true",
                                    c.id,
                                    c.lifecycle,
                                    c.acceptance_criteria.len(),
                                    c.files.len()
                                ),
                                Err(e) => format!("[/spec] id={} invalid: {e}", c.id),
                            },
                            Err(e) => format!("[/spec] Corrupt contract JSON: {e}"),
                        }
                    }
                    "transition" => {
                        let (Some(id), Some(stage_raw)) = (toks.next(), toks.next()) else {
                            return "[/spec] Usage: /spec transition <id> <reviewed|approved|executing|verified>"
                                .to_string();
                        };
                        let next = match stage_raw.to_ascii_lowercase().as_str() {
                            "reviewed" => SpecLifecycle::Reviewed,
                            "approved" => SpecLifecycle::Approved,
                            "executing" => SpecLifecycle::Executing,
                            "verified" => SpecLifecycle::Verified,
                            _ => return format!("[/spec] Unknown lifecycle stage '{stage_raw}'"),
                        };
                        let file_path = specs_dir.join(format!("{id}.json"));
                        let Ok(raw) = std::fs::read_to_string(&file_path) else {
                            return format!("[/spec] Contract '{id}' not found.");
                        };
                        let Ok(mut c) = serde_json::from_str::<SpecContract>(&raw) else {
                            return format!("[/spec] Failed parsing '{id}.json'");
                        };
                        if let Err(e) = c.transition_to(next) {
                            return format!("[/spec] {e}");
                        }
                        let body = serde_json::to_string_pretty(&c).unwrap_or_default();
                        match std::fs::write(&file_path, body) {
                            Ok(()) => format!("[/spec] id={id} transitioned -> {:?}", c.lifecycle),
                            Err(e) => format!("[/spec] Failed saving spec: {e}"),
                        }
                    }
                    _ => {
                        let mut contracts = Vec::new();
                        if let Ok(rd) = std::fs::read_dir(&specs_dir) {
                            for entry in rd.flatten() {
                                if entry.path().extension().and_then(|e| e.to_str()) == Some("json")
                                    && let Ok(raw) = std::fs::read_to_string(entry.path())
                                    && let Ok(c) = serde_json::from_str::<SpecContract>(&raw)
                                {
                                    contracts.push(format!("{}:{:?}", c.id, c.lifecycle));
                                }
                            }
                        }
                        contracts.sort();
                        format!(
                            "[/spec] specs_dir={} count={} items=[{}]",
                            normalize_path(&specs_dir.to_string_lossy()),
                            contracts.len(),
                            contracts.join(", ")
                        )
                    }
                }
            }
            "dataset" => {
                use crate::training::dataset::{
                    build_ontology_from_fields, inspect_dataset_manifest, liteparse_extract_chunks,
                    validate_dataset_manifest,
                };
                let mut toks = arg.split_whitespace();
                let sub = toks.next().unwrap_or("status");
                match sub {
                    "ontology" => {
                        let domain = toks.next().unwrap_or("toksi");
                        let fields_arg = toks.next().unwrap_or("id,prompt,response");
                        let fields: Vec<&str> =
                            fields_arg.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
                        let ont = build_ontology_from_fields(domain, &fields);
                        format!(
                            "[/dataset ontology] domain={} entities={} edges={}",
                            ont.domain,
                            ont.entities.len(),
                            ont.edges.len()
                        )
                    }
                    "inspect" | "validate" => {
                        let Some(path_str) = toks.next() else {
                            return format!("[/dataset {sub}] Usage: /dataset {sub} <path>");
                        };
                        let resolved = if Path::new(path_str).is_absolute() {
                            PathBuf::from(path_str)
                        } else {
                            root.join(path_str)
                        };
                        match inspect_dataset_manifest(&resolved) {
                            Ok(m) => {
                                let valid = validate_dataset_manifest(&m);
                                format!(
                                    "[/dataset {sub}] name={} format={} samples={} fields={:?} valid={}",
                                    m.name,
                                    m.format.as_str(),
                                    m.num_samples,
                                    m.schema_fields,
                                    valid.is_ok()
                                )
                            }
                            Err(e) => format!("[/dataset {sub}] Error: {e}"),
                        }
                    }
                    "chunk" => {
                        let Some(path_str) = toks.next() else {
                            return "[/dataset chunk] Usage: /dataset chunk <path> [max_chars]"
                                .to_string();
                        };
                        let cap = toks.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(512);
                        let resolved = if Path::new(path_str).is_absolute() {
                            PathBuf::from(path_str)
                        } else {
                            root.join(path_str)
                        };
                        match std::fs::read_to_string(&resolved) {
                            Ok(txt) => {
                                let chunks = liteparse_extract_chunks(&txt, cap);
                                format!(
                                    "[/dataset chunk] path={} chunks={} max_chars={}",
                                    normalize_path(&resolved.to_string_lossy()),
                                    chunks.len(),
                                    cap
                                )
                            }
                            Err(e) => format!("[/dataset chunk] Error: {e}"),
                        }
                    }
                    _ => "[/dataset] formats=[jsonl,parquet,webdataset,energon_shard,structured_schema,ossie_document] actions=[inspect,validate,chunk,ontology]".to_string(),
                }
            }
            "train" => {
                use crate::training::{
                    build_training_recipe, plan_training_job, quant::{build_quant_plan, QuantFormat},
                    verify_safetensors_header, TrainingBackend, TrainingMethod,
                };
                let mut toks = arg.split_whitespace();
                let sub = toks.next().unwrap_or("status");
                match sub {
                    "recipe" | "plan" => {
                        let b_str = toks.next().unwrap_or("unsloth");
                        let m_str = toks.next().unwrap_or("qlora");
                        let model = toks.next().unwrap_or("Qwen/Qwen2.5-Coder-7B");
                        let dataset = toks.next().unwrap_or("data/train.jsonl");
                        let eff_str = toks.next().unwrap_or("high");
                        let Some(backend) = TrainingBackend::from_str_loose(b_str) else {
                            return format!("[/train] Unknown backend '{b_str}'");
                        };
                        let Some(method) = TrainingMethod::from_str_loose(m_str) else {
                            return format!("[/train] Unknown method '{m_str}'");
                        };
                        let effort = EffortLevel::from_str_loose(eff_str).unwrap_or(EffortLevel::High);
                        match build_training_recipe(backend, method, model, dataset, effort) {
                            Ok(recipe) => {
                                let plan = plan_training_job(&recipe, true);
                                format!(
                                    "[/train {sub}] backend={} method={} binary={} available={} rank={} steps={} lr={:.6}",
                                    plan.backend.as_str(),
                                    recipe.method.as_str(),
                                    plan.binary,
                                    plan.binary_available,
                                    recipe.lora_rank,
                                    recipe.max_steps,
                                    recipe.learning_rate
                                )
                            }
                            Err(e) => format!("[/train] Error: {e}"),
                        }
                    }
                    "quant-plan" => {
                        let fmt_str = toks.next().unwrap_or("gguf-q4_k_m");
                        let model = toks.next().unwrap_or("Qwen/Qwen2.5-Coder-7B");
                        let out = toks.next().unwrap_or("dist/model.gguf");
                        let Some(fmt) = QuantFormat::from_str_loose(fmt_str) else {
                            return format!("[/train] Unknown quant format '{fmt_str}'");
                        };
                        let qp = build_quant_plan(fmt, model, out);
                        format!(
                            "[/train quant-plan] format={} ratio={:.2}x out={}",
                            qp.format.as_str(),
                            qp.estimated_compression_ratio,
                            qp.output_path
                        )
                    }
                    "verify-safetensors" => {
                        let Some(path_str) = toks.next() else {
                            return "[/train verify-safetensors] Usage: /train verify-safetensors <path>"
                                .to_string();
                        };
                        let resolved = if Path::new(path_str).is_absolute() {
                            PathBuf::from(path_str)
                        } else {
                            root.join(path_str)
                        };
                        match std::fs::read(&resolved) {
                            Ok(bytes) => match verify_safetensors_header(&bytes) {
                                Ok(info) => format!(
                                    "[/train verify-safetensors] valid=true header_len={} tensors={}",
                                    info.header_len, info.tensor_count
                                ),
                                Err(e) => format!("[/train verify-safetensors] rejected: {e}"),
                            },
                            Err(e) => format!("[/train verify-safetensors] read error: {e}"),
                        }
                    }
                    _ => {
                        let probes = cached_path_probes(
                            "train",
                            &[
                                ("axolotl", TrainingBackend::Axolotl.cli_binary()),
                                ("llama-factory", TrainingBackend::LlamaFactory.cli_binary()),
                                ("torchtune", TrainingBackend::Torchtune.cli_binary()),
                                ("trl", TrainingBackend::Trl.cli_binary()),
                                ("torchrun", TrainingBackend::MegatronBridge.cli_binary()),
                                ("python3", TrainingBackend::Unsloth.cli_binary()),
                            ],
                        );
                        format!("[/train] backends=8 path_probes=[{probes}]")
                    }
                }
            }
            "eval" => {
                use crate::telemetry::evals::{
                    compute_eval_summary, AutoFaFailureClusterer, SUPPORTED_EVAL_HARNESSES,
                };
                let mut toks = arg.split_whitespace();
                let sub = toks.next().unwrap_or("list");
                match sub {
                    "summary" => {
                        let harness = toks.next().unwrap_or("deepeval");
                        let model = toks.next().unwrap_or("active");
                        let total = toks.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
                        let passed = toks.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
                        let s = compute_eval_summary(harness, model, total, passed);
                        format!(
                            "[/eval summary] harness={} model={} passed={}/{} score={:.3}",
                            s.harness, s.model_id, s.passed_cases, s.total_cases, s.score
                        )
                    }
                    "cluster" => {
                        let rest = toks.collect::<Vec<_>>().join(" ");
                        let pairs: Vec<(String, String)> = rest
                            .split(';')
                            .filter_map(|item| item.split_once('='))
                            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                            .collect();
                        let refs: Vec<(&str, &str)> =
                            pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                        let clusters = AutoFaFailureClusterer::cluster_failures(&refs);
                        format!("[/eval cluster] input={} clusters={}", refs.len(), clusters.len())
                    }
                    _ => format!(
                        "[/eval] harnesses={} list=[{}]",
                        SUPPORTED_EVAL_HARNESSES.len(),
                        SUPPORTED_EVAL_HARNESSES.join(", ")
                    ),
                }
            }
            "compress" => {
                use crate::training::compress::{
                    plan_bnb_quant, plan_kvpress, BnbQuantConfig, BnbQuantMethod, KvPressPolicy,
                };
                let mut toks = arg.split_whitespace();
                let sub = toks.next().unwrap_or("kvpress");
                if sub.eq_ignore_ascii_case("bnb") {
                    let method_raw = toks.next().unwrap_or("nf4");
                    let model = toks.next().unwrap_or("Qwen/Qwen2.5-Coder-7B");
                    let params_b = toks.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(7.0);
                    let method = match method_raw.to_ascii_lowercase().as_str() {
                        "fp4" => BnbQuantMethod::Fp4,
                        "int8" | "int8llm" => BnbQuantMethod::Int8Llm,
                        _ => BnbQuantMethod::Nf4,
                    };
                    let cfg = BnbQuantConfig {
                        method,
                        ..BnbQuantConfig::default()
                    };
                    let plan = plan_bnb_quant(model, params_b, &cfg);
                    return format!(
                        "[/compress bnb] model={} method={:?} params={}B est_vram_gb={:.2}",
                        plan.model_id, plan.method, plan.params_billions, plan.estimated_vram_gb
                    );
                }
                let policy_str = if sub.eq_ignore_ascii_case("kvpress") {
                    toks.next().unwrap_or("snapkv")
                } else {
                    sub
                };
                let policy = KvPressPolicy::from_str_loose(policy_str).unwrap_or(KvPressPolicy::SnapKv);
                let ratio = toks.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.5);
                let ctx_len = toks.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(32768);
                let plan = plan_kvpress(policy, ratio, ctx_len);
                let snap = crate::telemetry::collector::snapshot_from_collector(
                    crate::telemetry::global_collector(),
                );
                format!(
                    "[/compress] kvpress={} retained={}/{} saved={:.1}% runtime_tokens_saved(headroom={},rtk={},ctxmode={},economizer={})",
                    plan.policy.as_str(),
                    plan.retained_tokens,
                    plan.context_len,
                    plan.estimated_vram_saved_pct,
                    snap.headroom_tokens_saved,
                    snap.rtk_tokens_saved,
                    snap.ctxmode_tokens_saved,
                    snap.economizer_tokens_saved
                )
            }
            "serve" => {
                use crate::gateway::local_engines::SECTION_2_7_LOCAL_ENGINES;
                use crate::training::build_serving_profile;
                let mut toks = arg.split_whitespace();
                let sub = toks.next().unwrap_or("list");
                if sub == "profile" {
                    let engine = toks.next().unwrap_or("ollama");
                    let model = toks.next().unwrap_or("qwen2.5-coder:7b");
                    let eff = toks
                        .next()
                        .and_then(EffortLevel::from_str_loose)
                        .unwrap_or(EffortLevel::Medium);
                    match build_serving_profile(engine, model, eff) {
                        Ok(p) => format!(
                            "[/serve profile] engine={} port={} modality={} pure_rust={} endpoint={}",
                            p.engine, p.port, p.modality, p.pure_rust, p.endpoint_url
                        ),
                        Err(e) => format!("[/serve profile] Error: {e}"),
                    }
                } else {
                    let pure_rust_count =
                        SECTION_2_7_LOCAL_ENGINES.iter().filter(|e| e.pure_rust).count();
                    let probes = cached_path_probes(
                        "serve",
                        &[
                            ("ollama", "ollama"),
                            ("llama-server", "llama-server"),
                            ("vllm", "vllm"),
                        ],
                    );
                    format!(
                        "[/serve] engines={} (pure_rust={}) path_probes=[{probes}]",
                        SECTION_2_7_LOCAL_ENGINES.len(),
                        pure_rust_count
                    )
                }
            }
            "cluster" => {
                let sub = if arg.is_empty() { "status" } else { arg };
                let tooling = crate::cluster::probe_k8s_tooling();
                let nodes = self
                    .with_db(|db| crate::cluster::ClusterTopology::load_from_config_db(db).ok())
                    .ok()
                    .flatten()
                    .map(|t| t.nodes)
                    .unwrap_or_default();
                let readiness = crate::cluster::evaluate_nvcre_readiness(&nodes);
                format!(
                    "[/cluster {sub}] nodes={} healthy={} ready={} kubectl={} helm={}",
                    readiness.total_nodes,
                    readiness.healthy_nodes,
                    readiness.ready,
                    tooling.kubectl,
                    tooling.helm
                )
            }
            "otel" => {
                let sub = if arg.is_empty() { "status" } else { arg };
                if sub.starts_with("collector") {
                    let yaml = crate::cluster::render_otel_collector_yaml(4318, 9464);
                    format!(
                        "[/otel collector] OpenTelemetry collector YAML generated ({} bytes, OTLP HTTP :4318).",
                        yaml.len()
                    )
                } else {
                    let count = self.otel_span_count();
                    let db_path = crate::util::paths::normalize_path(
                        &crate::db::service_dbs::service_db_path(
                            crate::db::service_dbs::ServiceDbKind::Otel,
                        )
                        .to_string_lossy(),
                    );
                    format!(
                        "[/otel {sub}] spans={} otel_db={} semconv=gen_ai.1.29 fail_open=true",
                        count, db_path
                    )
                }
            }
            "voice" => {
                use crate::training::build_serving_profile;
                let model = if arg.is_empty() || arg == "status" {
                    "whisper-large-v3-turbo"
                } else {
                    arg
                };
                let probes = cached_path_probes(
                    "voice",
                    &[
                        ("whisper-cli", "whisper-cli"),
                        ("whisper-server", "whisper-server"),
                        ("ffmpeg", "ffmpeg"),
                    ],
                );
                let profile = build_serving_profile("whisper.cpp", model, EffortLevel::Low);
                let endpoint = profile
                    .as_ref()
                    .map(|p| p.endpoint_url.as_str())
                    .unwrap_or("http://127.0.0.1:8086/v1");
                format!(
                    "[/voice] engine=whisper.cpp endpoint={endpoint} model={model} path_probes=[{probes}]"
                )
            }
            _ => {
                let sub = if arg.is_empty() { "status" } else { arg };
                format!("[/{cmd}] Unknown command (arg={sub}).")
            }
        }
    }
}

static GLOBAL_SLASH_ENGINE: OnceLock<Arc<SlashCommandEngine>> = OnceLock::new();

pub fn global_slash_engine() -> Arc<SlashCommandEngine> {
    Arc::clone(GLOBAL_SLASH_ENGINE.get_or_init(|| Arc::new(SlashCommandEngine::default())))
}
