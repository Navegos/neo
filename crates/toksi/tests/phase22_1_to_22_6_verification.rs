// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/tests/phase22_1_to_22_6_verification.rs
// created: 2026-11-28

#![deny(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::Terminal;
use serde_json::json;
use tempfile::TempDir;

use toksi::agent_runtime::chat_ui::{ChatUiAction, ChatUiState, TurnState};
use toksi::agent_runtime::loop_engine::AgentRuntimeEngine;
use toksi::agent_runtime::mode_router::{resolve_mode_spec, OrchestratorMode, ALL_ORCHESTRATOR_MODES};
use toksi::agent_runtime::prompt_router::{classify_prompt_mode, plan_prompt_route, route_prompt_file};
use toksi::agent_runtime::slash::global_slash_engine;
use toksi::commands::top::build_top_surface;
use toksi::config::{
    detect_deprecated_config_keys, sync_byok_bidirectional, ByokProfileConfig, PortsConfig,
    RepositoriesConfig, ToksiTomlConfig,
};
use toksi::dashboard::api::handle_plugins_mounts;
use toksi::db::{ByokProfileRecord, ToksiConfigDb};
use toksi::gateway::local_engines::{total_mandated_vault_count, WAVE22_VAULTS};
use toksi::gateway::providers::ProviderId;
use toksi::gateway::server::resolve_candidates_for_model;
use toksi::headroom::proxy::classify_consolidated_copilot_route;
use toksi::ipc::network_manager::NetworkServiceRouteTable;
use toksi::plugins::PluginCapability;
use toksi::rtk::tracker::{build_gain_surface, GainSummary};
use toksi::rules::skills_repo::{detect_ecosystem_repos, SkillsRepoConfig};
use toksi::security::analyzer::scan_inline_source;
use toksi::security::ascii_guard::audit_or_heal_workspace;
use toksi::tools::git_engineer::{
    classify_remote_url, discover_sibling_ecosystem_repos, inspect_repo, EcosystemRepoRole,
};
use toksi::tools::multi_protocol::{
    MultiProtocolDispatcher, ProtocolKind, ToolTarget, UnifiedRequest, CONSOLIDATED_VAULT_COUNT,
};
use toksi::tui::{
    render_plain_dashboard, FlexBox, FlexConstraint, FlexDirection, HoverHitMap, InputGateDecision,
    PixelCharBuffer, RealmFocusTree, WinitInputGate,
};
use toksi::util::ftfy::{heal_rust_source_to_strict_ascii, heal_text_to_strict_ascii};
use toksi::util::mojibake::repair_mojibake;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[test]
fn test_phase22_1_chat_press_gating_headroom_routing_gateway_and_git_engineer() {
    let mut ui = ChatUiState::new("wave22-chat", repo_root());
    assert!(ui.git_context.contains("neo:"));

    // 1. KeyEventKind::Press only for text (Windows crossterm Repeat/Release drop)
    let mut release = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE);
    release.kind = KeyEventKind::Release;
    let mut repeat = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE);
    repeat.kind = KeyEventKind::Repeat;
    ui.handle_key_event(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE));
    ui.handle_key_event(repeat);
    ui.handle_key_event(release);
    assert_eq!(ui.input_buffer, "z");

    // 2. Line editor motions, kill/yank, Shift+Enter newline, Pause/Resume/QueueEdit/Abort
    ui.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    ui.insert_text_at_cursor("line2");
    assert_eq!(ui.input_buffer, "z\nline2");
    ui.handle_key_event(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert_eq!(ui.kill_ring, "line2");
    ui.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
    assert_eq!(ui.input_buffer, "z\nline2");

    ui.streaming_active = true;
    assert_eq!(
        ui.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        Some(ChatUiAction::PauseTurn)
    );
    assert_eq!(ui.turn_state, TurnState::Paused);
    assert_eq!(
        ui.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
        Some(ChatUiAction::ResumeTurn)
    );

    // Mouse hover + middle click diff toggle
    ui.handle_mouse_event_in_area(
        MouseEvent {
            kind: MouseEventKind::Moved,
            column: 5,
            row: 1,
            modifiers: KeyModifiers::NONE,
        },
        Rect::new(0, 0, 100, 30),
    );
    assert_eq!(ui.hovered_area.as_deref(), Some("status"));

    // 3. No synthetic gpt-6.2-astra / claude-fable-5.2 in mode_router; loop_engine targets Headroom :8787
    for mode in ALL_ORCHESTRATOR_MODES {
        let spec = resolve_mode_spec(mode);
        assert!(!spec.primary_model.contains("gpt-6"));
        assert!(!spec.primary_model.contains("claude-fable"));
    }
    let engine = AgentRuntimeEngine::new(repo_root(), "siagent-wave22")
        .with_mode_and_effort(OrchestratorMode::WriteCodeBuild, toksi::headroom::effort::EffortLevel::Medium);
    let url = engine.effective_chat_completions_url();
    let expected_hr_port = toksi::config::resolved_ports().headroom_proxy.to_string();
    assert!(url.contains(&expected_hr_port), "expected Headroom port in {url}");

    // 4. Gateway provider/prefix resolution without synthetic 502 traps
    let cands = resolve_candidates_for_model(None, "anthropic/claude-sonnet-4-6", ProviderId::OpenAI);
    assert!(!cands.is_empty());

    // 5. Git engineer remote classification + current repo inspection
    assert_eq!(
        classify_remote_url("git@github.com:Navegos/neo.git"),
        EcosystemRepoRole::Neo
    );
    let snap = inspect_repo(&repo_root()).expect("inspect neo git repo");
    assert_eq!(snap.role, EcosystemRepoRole::Neo);
    let discovered = discover_sibling_ecosystem_repos(&repo_root());
    assert!(discovered.iter().any(|r| r.role == EcosystemRepoRole::Neo));
}

#[test]
fn test_phase22_2_r3bl_open_core_tui_and_mouse_hover_across_surfaces() {
    let mut gate = WinitInputGate::default();
    let mut bounce = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
    bounce.kind = KeyEventKind::Repeat;
    assert_eq!(gate.evaluate_key(bounce), InputGateDecision::RejectReleaseOrBounce);
    assert_eq!(
        gate.evaluate_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
        InputGateDecision::AcceptPress
    );

    let rects = FlexBox::new(
        FlexDirection::Column,
        vec![FlexConstraint::Fixed(3), FlexConstraint::Fill(1)],
    )
    .split(Rect::new(0, 0, 80, 20));
    let mut hit = HoverHitMap::default();
    hit.register("top", "Top Bar", rects[0]);
    hit.register("body", "Main Surface", rects[1]);

    let mut focus = RealmFocusTree::with_nodes(vec![("top", "Top"), ("body", "Body")]);
    let hovered = focus.handle_mouse_focus(
        MouseEvent {
            kind: MouseEventKind::Moved,
            column: 4,
            row: 6,
            modifiers: KeyModifiers::NONE,
        },
        &mut hit,
    );
    assert_eq!(hovered.as_deref(), Some("body"));

    let mut pix = PixelCharBuffer::new(32, 6);
    pix.draw_box(Rect::new(0, 0, 32, 6), "r3bl", ratatui::style::Color::Cyan);
    assert!(pix.to_plain_text().is_ascii());

    let plain_tui = render_plain_dashboard(0);
    assert!(plain_tui.is_ascii());
    assert!(plain_tui.contains("toksi tui"));

    let top_doc = build_top_surface(".");
    assert!(top_doc.render_plain().is_ascii());

    let gain_doc = build_gain_surface(
        &GainSummary {
            total_commands: 4,
            total_input: 1000,
            total_output: 250,
            total_saved: 750,
            avg_savings_pct: 75.0,
            total_time_ms: 40,
            avg_time_ms: 10,
            by_command: Vec::new(),
            by_day: Vec::new(),
        },
        ".toksi/rtk/tracking.db",
    );
    let mut term = Terminal::new(TestBackend::new(80, 20)).expect("test backend");
    term.draw(|f| gain_doc.render_ratatui(f)).expect("draw gain surface");

    let chat = ChatUiState::new("r3bl-chat", repo_root());
    assert!(chat.to_r3bl_surface().render_plain().is_ascii());
}

#[test]
fn test_phase22_3_dynamic_git_repos_agents_rules_and_non_destructive_prompt_router() {
    let repos = RepositoriesConfig::default();
    let serialized = toml::to_string(&repos).expect("serialize RepositoriesConfig");
    assert!(!serialized.contains("neo_dir"));

    let legacy_warns = detect_deprecated_config_keys("[repositories]\nneo_dir = \"d:/AI/neo\"\n");
    assert_eq!(legacy_warns.len(), 1);

    let cfg = SkillsRepoConfig::load();
    assert!(cfg.stage_rules_dir.join("principles.md").is_file());
    assert!(cfg.stage_agents_dir.join("agent_instructions.md").is_file());

    let eco = detect_ecosystem_repos(Some(&repo_root()));
    assert!(eco.neo_root.is_some());

    assert_eq!(
        classify_prompt_mode("Run SAST security audit across plugins"),
        OrchestratorMode::AuditRedTeam
    );
    let plan = plan_prompt_route("Refactor router cleanly and verify tests");
    assert!(plan.non_destructive);
    assert!(plan.instructions_template_found);

    let tmp = TempDir::new().expect("tempdir");
    let prompt_file = tmp.path().join("prompt.txt");
    fs::write(&prompt_file, "Debug gateway 502 error\n").expect("write prompt");
    let dry = route_prompt_file(&prompt_file, false).expect("dry run");
    assert_eq!(dry.recommended_mode, "debug_heal");
    assert_eq!(
        fs::read_to_string(&prompt_file).expect("read original"),
        "Debug gateway 502 error\n"
    );

    let applied = route_prompt_file(&prompt_file, true).expect("apply route");
    assert!(fs::read_to_string(&prompt_file).expect("read updated").contains(&applied.recommended_mode));
}

#[test]
fn test_phase22_4_mojibake_ftfy_ascii_guard_and_zero_non_ascii_source() {
    let (uncorrupted, passes) = repair_mojibake("alpha \u{00E2}\u{20AC}\u{201D} beta");
    assert_eq!(passes, 1);
    assert_eq!(uncorrupted, "alpha \u{2014} beta");

    let (clean_doc, stats) = heal_text_to_strict_ascii("\u{FEFF}A \u{2192} B\r\n");
    assert!(stats.stripped_bom);
    assert_eq!(clean_doc, "A -> B\n");

    let (clean_rs, _) = heal_rust_source_to_strict_ascii(
        "// note \u{2014} test\nconst ICON: char = '\u{2501}';\n",
    );
    assert!(clean_rs.is_ascii());
    assert!(clean_rs.contains("const ICON: char = '\\u{2501}';"));

    let tmp = TempDir::new().expect("tempdir");
    let dirty_rs = tmp.path().join("crates/toksi/src/mod_dirty.rs");
    fs::create_dir_all(dirty_rs.parent().expect("parent")).expect("mkdir");
    fs::write(&dirty_rs, "// hi \u{2014} there\r\nfn ok() {}\r\n").expect("write");
    let healed = audit_or_heal_workspace(tmp.path(), None, true);
    assert_eq!(healed.healed_files, 1);
    assert!(healed.findings.is_empty());

    let slash = global_slash_engine().execute("/heal-ascii", "wave22-agent");
    assert!(slash.handled);
    assert!(slash.output.contains("[/heal-ascii]"));

    // Verify all enforced workspace files currently pass strict 7-bit ASCII / LF / no-BOM check.
    let src_audit = audit_or_heal_workspace(
        &repo_root(),
        Some(&[PathBuf::from("crates/toksi/src")]),
        false,
    );
    assert!(
        src_audit.findings.is_empty(),
        "Expected 0 non-ASCII findings in crates/toksi/src: {:?}",
        src_audit.findings
    );
}

#[test]
fn test_phase22_5_ports_copilot_consolidation_sast_plugins_byok_sync_and_502_vaults() {
    // 1. 12 distinct separate service ports + collision guard
    let ports = PortsConfig::default();
    assert_eq!(ports.all_service_ports().len(), 12);
    assert!(ports.validate().is_ok());

    let mut table = NetworkServiceRouteTable::new();
    let count = table
        .register_unified_service_ports(&ports)
        .expect("register 12 distinct service ports");
    assert_eq!(count, 12);

    // 2. Copilot consolidation onto Headroom :8787
    let hdrs = vec![("X-Toksi-Agent".to_string(), "copilot-cli".to_string())];
    assert_eq!(
        classify_consolidated_copilot_route("/v1/chat/completions", &hdrs),
        Some((true, "/v1/chat/completions".to_string()))
    );
    assert_eq!(
        classify_consolidated_copilot_route("/copilot/vscode/chat/completions", &[]),
        Some((false, "/chat/completions".to_string()))
    );

    // 3. Multi-surface SAST parity (inline analyzer, MCP :9098 MultiProtocolDispatcher, <toksi-siagent>)
    let snippet = "function run(x) { return eval(x); }";
    let inline = scan_inline_source("src/demo.js", "javascript", snippet, None);
    assert!(!inline.findings.is_empty());

    let bus = MultiProtocolDispatcher::new(Some(repo_root()));
    let mcp_res = bus.dispatch(
        &UnifiedRequest::new(
            ProtocolKind::Mcp,
            ToolTarget::Security,
            "scan",
            json!({ "path": "src/demo.js", "lang": "javascript", "content": snippet }),
        )
        .with_workspace(&repo_root()),
    );
    assert_eq!(mcp_res.result.get("status").and_then(|v| v.as_str()), Some("ok"));
    assert!(
        mcp_res.result.get("findings_count").and_then(|v| v.as_u64()).unwrap_or(0) >= 1,
        "MCP security scan must detect AST finding"
    );

    let engine = AgentRuntimeEngine::new(repo_root(), "wave22-sast");
    let agent_sast = engine.run_sast_check_inline("src/demo.js", "javascript", snippet);
    assert_eq!(agent_sast.findings.len(), inline.findings.len());

    // 4. Expanded PluginCapability 10 mount surfaces + Cockpit handler
    assert_eq!(PluginCapability::ALL_MOUNT_SURFACES.len(), 10);
    let mounts = handle_plugins_mounts();
    assert_eq!(
        mounts.get("mount_surfaces_count").and_then(|v| v.as_u64()),
        Some(10)
    );

    // 5. Bidirectional DB <-> TOML BYOK sync without overwriting keyring secret_ref
    let mut db = ToksiConfigDb::open_in_memory().expect("in-memory db");
    let existing_rec = ByokProfileRecord {
        id: "openai:work".to_string(),
        provider_id: "openai".to_string(),
        instance_label: "work".to_string(),
        model_id: "gpt-5.4".to_string(),
        secret_ref: "keyring://toksi/openai/work".to_string(),
        ..Default::default()
    };
    db.upsert_byok_profile(&existing_rec).expect("seed db profile");

    let mut cfg = ToksiTomlConfig::default();
    cfg.byok_profiles.push(ByokProfileConfig {
        id: "anthropic:main".to_string(),
        provider_id: "anthropic".to_string(),
        instance_label: "main".to_string(),
        model_id: "claude-sonnet-4-6".to_string(),
        thinking_effort: "high".to_string(),
        temperature: Some(0.2),
        top_p: None,
        top_k: None,
        base_url: "https://api.anthropic.com".to_string(),
        enabled: true,
        auth_mode: "api_key".to_string(),
        gcp_project: String::new(),
        gcp_location: "us-central1".to_string(),
    });

    let sync_rep = sync_byok_bidirectional(&mut cfg, &mut db).expect("bidirectional sync");
    assert_eq!(sync_rep.imported_to_db, 1);
    assert_eq!(sync_rep.exported_to_toml, 1);
    assert!(cfg.byok_profiles.iter().any(|p| p.id == "openai:work"));
    let persisted = db.list_byok_profiles().expect("list profiles");
    let openai_row = persisted.iter().find(|r| r.id == "openai:work").expect("openai row");
    assert_eq!(openai_row.secret_ref, "keyring://toksi/openai/work");

    // 6. 502 Vault count promotion
    assert_eq!(WAVE22_VAULTS.len(), 7);
    assert_eq!(CONSOLIDATED_VAULT_COUNT, 502);
    assert_eq!(total_mandated_vault_count(), 502);
}

#[test]
fn test_phase22_6_all_61_guides_present_and_strict_ascii() {
    let brain_dir = repo_root().join(".agents").join("brain");
    let md_files: Vec<PathBuf> = fs::read_dir(&brain_dir)
        .expect("read .agents/brain")
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    assert_eq!(md_files.len(), 61, "Expected 61 total markdown guides in .agents/brain");

    let brain_audit = audit_or_heal_workspace(
        &repo_root(),
        Some(&[PathBuf::from(".agents/brain")]),
        false,
    );
    assert!(
        brain_audit.findings.is_empty(),
        "Expected 0 ASCII/CRLF/BOM findings across .agents/brain: {:?}",
        brain_audit.findings
    );
}
