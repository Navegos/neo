// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/main.rs
// created: 2026-10-05
// lastModified: 2026-11-18

#![deny(unsafe_code)]

use std::collections::HashMap;
use std::env;
use std::process;

use toksi::agents;
use toksi::commands::{
    run_aimemory_hook, run_codegraph_index_hook, run_codex_perm_hook, run_ctx_hook,
    run_cursor_project_rules_hook, run_daemon_cli, run_disable, run_doctor,
    run_doctor_with_options, run_grok_session_start_hook, run_icm_hook, run_index, run_info,
    run_init, run_mcp, run_prime, run_projectmem_hook, run_proxy_cli, run_rtk_cli, run_rtk_hook,
    run_rtk_hook_cline, run_rtk_hook_codex, run_rtk_hook_copilot, run_rtk_hook_cursor,
    run_rtk_hook_droid, run_rtk_hook_dsh, run_rtk_hook_grok, run_rtk_rewrite, run_self_update,
    run_top, run_tui_cli, run_uninstall, run_update, run_gain, DoctorOptions, InitOptions,
    PrimeOptions,
};

use toksi::core::{agent_ids, tool_ids};
use toksi::headroom::autostart::grok_oauth_proxy_owned;
use toksi::headroom::byok_gateway::run_byok_gateway_serve;
use toksi::headroom::proxy::{
    ensure_copilot_proxy_up, ensure_proxy_up, run_proxy_foreground, run_proxy_watchdog,
    start_proxy, stop_proxy,
};
use toksi::tools;
use toksi::util::colors::*;
use toksi::util::headroom_proxy::proxy_routing_enabled;
use toksi::util::logger::{set_verbose, L};
use toksi::util::paths::ensure_process_path;
use toksi::util::version::toksi_version;

fn parse_port_arg(args: &[String]) -> Option<u16> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--port" && i + 1 < args.len() {
            return args[i + 1].trim().parse::<u16>().ok().filter(|p| *p > 0);
        }
        if let Some(raw) = args[i].strip_prefix("--port=") {
            return raw.trim().parse::<u16>().ok().filter(|p| *p > 0);
        }
        i += 1;
    }
    None
}

#[derive(Default)]
struct ParsedArgs {
    cmd: String,
    flags: HashMap<String, String>,
    bools: HashMap<String, bool>,
}

fn parse_args(argv: &[String]) -> ParsedArgs {
    let mut p = ParsedArgs::default();
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        if let Some(key) = a.strip_prefix("--") {
            if let Some(eq) = key.find('=') {
                p.flags.insert(key[..eq].to_string(), key[eq + 1..].to_string());
            } else if i + 1 < argv.len() && !argv[i + 1].starts_with('-') {
                p.flags.insert(key.to_string(), argv[i + 1].clone());
                i += 1;
            } else if key == "agents" || key == "tools" || key == "agent" {
                p.flags.insert(key.to_string(), String::new());
            } else {
                p.bools.insert(key.to_string(), true);
            }
        } else if let Some(jobs_val) = a.strip_prefix("-j") {
            if !jobs_val.is_empty() {
                p.flags.insert("jobs".to_string(), jobs_val.to_string());
            } else if i + 1 < argv.len() && !argv[i + 1].starts_with('-') {
                p.flags.insert("jobs".to_string(), argv[i + 1].clone());
                i += 1;
            } else {
                p.bools.insert("parallel".to_string(), true);
            }
        } else if let Some(flag_ch) = a.strip_prefix('-')
            && flag_ch.len() == 1
        {
            p.bools.insert(flag_ch.to_string(), true);
        } else if p.cmd.is_empty() {
            p.cmd = a.clone();
        }
        i += 1;
    }
    p
}

fn help_text() -> String {
    let cy = |s: &str| C.cyan(s);
    let yl = |s: &str| C.yellow(s);
    let gr = |s: &str| C.gray(s);
    let bd = |s: &str| C.bold(s);

    format!(
        "{title} \u{2014} 35-Component <toksi-siagent> Runtime, Headroom Proxy & Multi-Protocol AI Gateway\n\
        {tagline}\n\n\
        {sec_usage}\n\
          {cmd_chat}              Interactive <toksi-siagent> coding CLI (chat|run|exec|swarm)\n\
          {cmd_run}               Single-shot autonomous task execution with durable checkpoints\n\
          {cmd_exec}              Execute task inside 5-backend isolated agent sandbox\n\
          {cmd_swarm}             Multi-agent parallel swarm orchestrator with DirectWireBus\n\
          {cmd_init}              Install + wire configured agents and tools (default; safe to re-run)\n\
          {cmd_update}            Update Toksi CLI, inspect version diff, and upgrade tools\n\
          {cmd_doctor}            Audit 18+ agents, consolidate <repo>/.toksi/<tool>, fix regressions (--fix, --workspace)\n\
          {cmd_gain}              Display ground-truth token savings & effort-tier tokview attribution\n\
          {cmd_top}               Live interactive terminal monitor for proxies and active agent requests\n\
          {cmd_tui}               Full mouse-capable 10-tab async terminal control center\n\
          {cmd_dashboard}         Web telemetry cockpit on :9100 (detached; start|stop|restart --port --open)\n\
          {cmd_ide_bridge}        External 13-IDE plugin host bridge (--list | --ide <id> --transport <t>)\n\
          {cmd_prime}             Generate unified context primer for AI agent sessions\n\
          {cmd_daemon}            Unified 8-port supervisor (start|stop|restart|status --agents)\n\
          {cmd_proxy}             Manage streaming Headroom/Copilot/Grok proxies (start|stop|restart|status --agents)\n\
          {cmd_config}            Manage ~/.toksi/config.toml ([repositories], [plugins], [security], [ports], [auth.gcp_adc])\n\
          {cmd_byok}              Multi-instance <byok, model, effort> profiles & read-only quota_windows (zero paid-tier blocks)\n\
          {cmd_auth}              OS Keyring & Google Cloud ADC (AGY_ADC_AUTH=true) manager: status|get|set|delete|sync\n\
          {cmd_db}                SQLite ~/.toksi/toksi.db manager: status|export|import|backup|restore\n\
          {cmd_security}          OPA/Cedar/SPIRE IAM, Guardrails, ADR, 41-lang SAST & OSV/EPSS scanner\n\
          {cmd_compile_blind}     Zero-Plaintext Blind Signature Engine (BLAKE3 + sparse::DFA)\n\
          {cmd_advisory}          Native Git/PR Validator & 12-DB UpstreamDeduplicator for Navegos/advisory\n\
          {cmd_skills}            Externalized zero-bloat <skills> sync, skilldoctor & agentskills YAML healer\n\
          {cmd_sandbox}           5-backend isolated sandbox (native|sandbox-runtime|OpenShell|E2B|sbx CLI)\n\
          {cmd_plugin}            Toksi Unified Plugin System (<enforce> scanned, 7 mount surfaces)\n\
          {cmd_test}              Incremental BLAKE3 test runner (--all | --force via .toksi/test-baseline.json)\n\
          {cmd_agent}             Agent directory lifecycle: install|health|mismatch|upgrade|fix|restore|remove|edit\n\
          {cmd_mem}               ProjectMem (<repo>/.toksi/projectmem/) persistent memory & plan_checkpoints\n\
          {cmd_ctx}               CtxMode (<repo>/.toksi/ctxmode/) isolated sandbox & SQLite FTS5 chunker\n\
          {cmd_graph}             CodeGraph (<repo>/.toksi/codegraph/) 45-lang Tree-sitter AST, SCIP & OpenWiki\n\
          {cmd_icm}               Instant Context Memory (<repo>/.toksi/icm/) FTS5 BM25 & temporal recall\n\
          {cmd_handoff}           Hybrid Graph-Vector Memory (Cognee/Graphiti/Qdrant/Lance/Letta) & handoffs\n\
          {cmd_rtk}               Execute command with 100+ token-reduction filters and ANSI stripping\n\
          {cmd_rules}             Sync externalized <enforce> Karpathy/Caveman v4/Ponytail guidelines\n\
          toksi refactor-router   Non-destructive <toksi-siagent> prompt router & mode classifier\n\
          toksi heal-encoding     Strict 7-bit ASCII, CRLF & mojibake scanner/healer (--check|--apply)\n\
          {cmd_info}              Show installation details, paths, config locations, and database status\n\
          {cmd_index}             Build per-project AST code graph index under <repo>/.toksi/codegraph/\n\
          {cmd_disable}           Disable agent hooks and proxy routing without removing files\n\
          {cmd_uninstall}         Remove everything Toksi ever touched, hooks, and environment variables\n\
          {cmd_self_update}       In-place binary self-update to latest release\n\n\
        {sec_ports}\n\
          {p8787}           Streaming Headroom Proxy (live_zone byte surgery, effort scaling & CcrStore)\n\
          {p8788}           Grok OAuth Dedicated Proxy (xAI failover)\n\
          {p8789}           GitHub Copilot VS Code Proxy (DEFAULT_COPILOT_PROXY_PORT)\n\
          {p8790}           GitHub Copilot CLI Proxy (DEFAULT_COPILOT_CLI_PROXY_PORT)\n\
          {p9098}           Unified Protocol Bus (MCP, A2A v1.0, ACP v2.0, stdio, SSE, HTTP + Headroom)\n\
          {p9099}           Enterprise AI Gateway & Drop-in SDKs (/v1/chat/completions, /v1/messages, /v1/responses, /metrics)\n\
          {p9100}           Web Telemetry & Control Dashboard Cockpit (detached 10-tab SPA + SSE)\n\
          {p18787}          BYOK Multi-Profile & Vertex ADC Gateway (AGY_ADC_AUTH=true + Headroom)\n\n\
        {sec_slash}\n\
          /byok, /model, /effort, /byokmodel, /mode, /sampling, /router, /projectmem, /ctxmode,\n\
          /codegraph, /icm, /aimemory, /rtk, /security, /advisory, /skills, /sandbox, /plugin,\n\
          /resume, /workforce, /spec, /dataset, /train, /eval, /compress, /serve, /cluster,\n\
          /otel, /voice\n\n\
        {sec_config}\n\
          ~/.toksi/config.toml : [ports], [repositories] (neo/advisory/skills), [plugins], [security], [auth.gcp_adc], [optimization]\n\
          ~/.toksi/toksi.db    : byok_profiles, quota_windows, plugins_registry, blind_signatures, advisory_embargoes, adr_audit_events\n\
          <repo>/.toksi/<tool> : strict repo-only storage (codegraph|ctxmode|projectmem|icm|aimemory|rtk|headroom|security)\n\n\
        {sec_agents}\n\
          claude, opencode, opencode2, codex, antigravity (antigravity-cli|ide), copilot (copilot-cli|vscode),\n\
          cursor, droid, grok, pi, omp, kilo, cline, amp, kimi, zcode, dsh, openagents (.agents + Category 1-5)\n\n\
        {sec_tools}\n\
          rtk, codegraph, ctxmode, projectmem, icm, aimemory, headroom, security, advisory, skills, sandbox, plugin\n\n\
        {sec_flags}\n\
          --agents <list>     Limit to a subset of user-configured agents (comma-separated)\n\
          --tools <list>      Limit to a subset of tools (comma-separated)\n\
          -j, --jobs <n>      Number of parallel threads for agent wiring\n\
          --dry-run           Show proposed changes without writing anything to disk\n\
          --verbose           Show detailed execution steps and debug information\n\
          -v, --version       Show version and build metadata\n\
          -h, --help          Show this comprehensive usage help\n\n\
        {sec_disciplines}\n\
          * Safe Rust (Edition 2024): #![deny(unsafe_code)] enforced; zero panics (.unwrap/.expect/panic! prohibited).\n\
          * Architecture: 35-component <toksi-siagent> across 502 mandated vaults (61 .agents/brain/*.md guides PHASE_01..PHASE_22_6).\n\
          * Bus & Attribution: direct-wired DirectWireBus (zero-hop) + effort-tier tokview attribution (Low/Medium/High/XHigh/Max).\n\
          * Externalized Zero-Bloat: <skills> & <advisory> staged outside crates/toksi/ (<neo>/agents/ & <neo>/agents/rules/).\n\
          * Zero Paid-Tier Restrictions: all enabled BYOK, ADC, OAuth, and CLI profiles route freely.\n\
          * Ground-Truth Token Accounting: real tokens parsed from live SSE streams; 0 when idle.\n\
          * Network Reconnect Healing: ArcSwap<reqwest::Client> watchdog recovers from drops, sleep/wake & VPN toggles.\n\n\
        {footer}",
        title = bd(&cy("toksi")),
        tagline = gr("Slashes token consumption by 30-70% via Headroom compression, 45-lang AST indexing, hybrid memory & <enforce> security"),
        sec_usage = bd("Commands:"),
        cmd_chat = cy("toksi chat"),
        cmd_run = cy("toksi run"),
        cmd_exec = cy("toksi exec"),
        cmd_swarm = cy("toksi swarm"),
        cmd_init = cy("toksi [init]"),
        cmd_update = cy("toksi update"),
        cmd_doctor = cy("toksi doctor"),
        cmd_gain = cy("toksi gain"),
        cmd_top = cy("toksi top"),
        cmd_tui = cy("toksi tui"),
        cmd_dashboard = cy("toksi dashboard"),
        cmd_ide_bridge = cy("toksi ide-bridge"),
        cmd_prime = cy("toksi prime"),
        cmd_daemon = cy("toksi daemon"),
        cmd_proxy = cy("toksi proxy"),
        cmd_config = cy("toksi config"),
        cmd_byok = cy("toksi byok"),
        cmd_auth = cy("toksi auth"),
        cmd_db = cy("toksi db"),
        cmd_security = cy("toksi security"),
        cmd_compile_blind = cy("toksi compile-blind"),
        cmd_advisory = cy("toksi advisory"),
        cmd_skills = cy("toksi skills"),
        cmd_sandbox = cy("toksi sandbox"),
        cmd_plugin = cy("toksi plugin"),
        cmd_test = cy("toksi test"),
        cmd_agent = cy("toksi agent"),
        cmd_mem = cy("toksi mem"),
        cmd_ctx = cy("toksi ctxmode"),
        cmd_graph = cy("toksi graph"),
        cmd_icm = cy("toksi icm"),
        cmd_handoff = cy("toksi handoff"),
        cmd_rtk = cy("toksi rtk"),
        cmd_rules = cy("toksi rules"),
        cmd_info = cy("toksi info"),
        cmd_index = cy("toksi index"),
        cmd_disable = cy("toksi disable"),
        cmd_uninstall = cy("toksi uninstall"),
        cmd_self_update = cy("toksi self-update"),
        sec_ports = bd("Dedicated 8-Port Network Topology:"),
        p8787 = yl("Port 8787"),
        p8788 = yl("Port 8788"),
        p8789 = yl("Port 8789"),
        p8790 = yl("Port 8790"),
        p9098 = yl("Port 9098"),
        p9099 = yl("Port 9099"),
        p9100 = yl("Port 9100"),
        p18787 = yl("Port 18787"),
        sec_slash = bd("29 Universal In-Chat Slash Commands (<5ms):"),
        sec_config = bd("Configuration & Storage Conventions:"),
        sec_agents = bd("Supported Agents (18+ & Category 1-5):"),
        sec_tools = bd("Managed Tools:"),
        sec_flags = bd("Flags & Options:"),
        sec_disciplines = bd("Disciplinary Standards & Wave 21 (v8.0) Architecture:"),
        footer = gr("Docs: https://github.com/Navegos/neo/#toksi")
    )
}

fn parse_list(raw: Option<&String>, allowed: &[String]) -> Result<Option<Vec<String>>, String> {
    let s = match raw {
        Some(s) if !s.is_empty() => s,
        _ => return Ok(None),
    };
    let mut items = Vec::new();
    let mut invalid = Vec::new();
    for item in s.split(',') {
        let trimmed = item.trim().to_lowercase();
        if trimmed.is_empty() {
            continue;
        }
        if allowed.contains(&trimmed) {
            items.push(trimmed);
        } else {
            invalid.push(trimmed);
        }
    }
    if !invalid.is_empty() {
        return Err(format!("Invalid value(s): {}. Allowed: {}", invalid.join(", "), allowed.join(", ")));
    }
    if items.is_empty() {
        return Err("value must not be empty".into());
    }
    Ok(Some(items))
}

fn is_session_boot_arg(args: &[String]) -> bool {
    match args {
        [cmd, ..] if cmd == "run-mcp" || cmd == "rtk-hook" || cmd == "grok-hook" || cmd == "codex-perm"
            || cmd == "codegraph-hook" || cmd == "cursor-hook" || cmd == "copilot-hook"
            || cmd == "projectmem-hook"
            || cmd == "ctxmode-hook"
            || cmd == "ctx-hook"
            || cmd == "context-hook"
            || cmd == "context-mode-hook"
            || cmd == "aimemory-hook"
            || cmd == "ai-memory-hook"
            || cmd == "icm-hook" => true,
        [a, b, ..] if (a == "codegraph" || a == "ctxmode" || a == "ctx" || a == "context" || a == "context-mode" || a == "icm" || a == "aimemory" || a == "ai-memory") && b == "hook" => true,
        [a, b, ..] if a == "mem" && b == "mcp" => true,
        [a, b, ..] if (a == "ctxmode" || a == "ctx" || a == "context" || a == "context-mode") && b == "mcp" => true,
        [a, b, ..] if a == "graph" && b == "mcp" => true,
        [a, b, ..] if (a == "icm" || a == "handoff" || a == "aimemory" || a == "ai-memory") && b == "mcp" => true,
        _ => false,
    }
}

fn main() {
    let code = run();
    process::exit(code);
}

fn run() -> i32 {
    agents::register();
    tools::register();
    ensure_process_path();

    let args: Vec<String> = env::args().collect();
    if args.len() >= 2 {
        match args[1].as_str() {
            "__proxy-ensure" => {
                if !proxy_routing_enabled() {
                    return 1;
                }
                if let Err(e) = start_proxy() {
                    L.err(&e.to_string());
                    return 1;
                }
                return 0;
            }
            "__byok-gateway-serve" => {
                let rt = match tokio::runtime::Runtime::new() {
                    Ok(r) => r,
                    Err(e) => {
                        L.err(&e.to_string());
                        return 1;
                    }
                };
                if let Err(e) = rt.block_on(run_byok_gateway_serve()) {
                    L.err(&e.to_string());
                    return 1;
                }
                return 0;
            }
            "__grok-proxy-owned" => {
                return if grok_oauth_proxy_owned() { 0 } else { 1 };
            }
            "__proxy-run" => {
                if let Err(e) = run_proxy_foreground() {
                    L.err(&e.to_string());
                    return 1;
                }
                return 0;
            }
            "__grok-proxy" => {
                let port = parse_port_arg(&args[2..])
                    .unwrap_or_else(toksi::headroom::grok_daemon::grok_oauth_proxy_port);
                if let Err(e) = toksi::headroom::grok_daemon::run_grok_proxy_foreground(port) {
                    L.err(&e.to_string());
                    return 1;
                }
                return 0;
            }
            "__copilot-proxy" | "__copilot-cli-proxy" => {
                let is_cli = args[1] == "__copilot-cli-proxy";
                let port = parse_port_arg(&args[2..]).unwrap_or_else(|| {
                    if is_cli {
                        toksi::headroom::copilot_daemon::copilot_cli_proxy_port()
                    } else {
                        toksi::headroom::copilot_daemon::copilot_proxy_port()
                    }
                });
                let rt = match tokio::runtime::Runtime::new() {
                    Ok(r) => r,
                    Err(e) => {
                        L.err(&e.to_string());
                        return 1;
                    }
                };
                if let Err(e) = rt.block_on(toksi::headroom::copilot_daemon::run_native_copilot_proxy(port, is_cli)) {
                    L.err(&e.to_string());
                    return 1;
                }
                return 0;
            }
            "__proxy-watch" => {
                if let Err(e) = run_proxy_watchdog() {
                    L.err(&e.to_string());
                    return 1;
                }
                return 0;
            }
            "__proxy-stop" => {
                if let Err(e) = stop_proxy() {
                    L.err(&e.to_string());
                    return 1;
                }
                return 0;
            }
            "__copilot" => {
                return 0;
            }
            _ => {}
        }
    }

    if args.len() >= 2 && args[1] == "_worker" {
        return toksi::commands::run_worker_cli(&args[2..]);
    }
    if is_session_boot_arg(&args[1..]) {
        if args.len() >= 4 && args[1] == "codegraph-hook" && args[2] == "copilot" && args[3] == "--vscode" {
            ensure_copilot_proxy_up();
        } else {
            ensure_proxy_up();
        }
    }

    if args.len() >= 3 && args[1] == "run-mcp" {
        return run_mcp(&args[2..]);
    }
    if args.len() >= 3 && args[1] == "rtk-rewrite" {
        return run_rtk_rewrite();
    }
    if args.len() == 2 && args[1] == "rtk-hook" {
        eprintln!("Usage: toksi rtk-hook <agent> (e.g., agy, antigravity-cli, copilot, cursor, claude, codex, droid, cline, grok)");
        return 1;
    }
    if args.len() >= 3 && args[1] == "rtk-hook" {
        return match args[2].as_str() {
            "agy" | "antigravity-cli" | "antigravity" | "antigravity-ide" => run_rtk_hook(),
            "codex" | "codex-cli" | "claude" | "claude-cli" | "claude-code" | "omp" | "zcode" | "opencode" => run_rtk_hook_codex(),
            "dsh" | "cmd" | "kimi" => run_rtk_hook_dsh(),
            "copilot" | "copilot-cli" | "copilot-vscode" | "copilot-ide" => run_rtk_hook_copilot(),
            "droid" => run_rtk_hook_droid(),
            "cline" => run_rtk_hook_cline(),
            "grok" | "grok-cli" | "grok-ide" => run_rtk_hook_grok(),
            "cursor" | "cursor-cli" | "cursor-ide" => run_rtk_hook_cursor(),
            _ => 1,
        };
    }
    if args.len() >= 4 && args[1] == "rtk" && args[2] == "rtk-hook" {
        return match args[3].as_str() {
            "agy" | "antigravity-cli" | "antigravity" | "antigravity-ide" => run_rtk_hook(),
            "codex" | "codex-cli" | "claude" | "claude-cli" | "claude-code" | "omp" | "zcode" | "opencode" => run_rtk_hook_codex(),
            "dsh" | "cmd" | "kimi" => run_rtk_hook_dsh(),
            "copilot" | "copilot-cli" | "copilot-vscode" | "copilot-ide" => run_rtk_hook_copilot(),
            "droid" => run_rtk_hook_droid(),
            "cline" => run_rtk_hook_cline(),
            "grok" | "grok-cli" | "grok-ide" => run_rtk_hook_grok(),
            "cursor" | "cursor-cli" | "cursor-ide" => run_rtk_hook_cursor(),
            _ => 1,
        };
    }
    if args.len() >= 3 && args[1] == "projectmem-hook" {
        return run_projectmem_hook(&args[2]);
    }
    if args.len() >= 3 && args[1] == "icm-hook" {
        return run_icm_hook(&args[2]);
    }
    if args.len() >= 3 && args[1] == "icm" && args[2] == "hook" {
        let agent = args.get(3).map(|s| s.as_str()).unwrap_or("generic");
        return run_icm_hook(agent);
    }
    if args.len() >= 3 && (args[1] == "aimemory-hook" || args[1] == "ai-memory-hook") {
        return run_aimemory_hook(&args[2]);
    }
    if args.len() >= 3 && (args[1] == "aimemory" || args[1] == "ai-memory") && args[2] == "hook" {
        let agent = args.get(3).map(|s| s.as_str()).unwrap_or("generic");
        return run_aimemory_hook(agent);
    }
    if args.len() >= 2
        && (args[1] == "ctxmode-hook"
            || args[1] == "ctx-hook"
            || args[1] == "context-hook"
            || args[1] == "context-mode-hook")
    {
        return run_ctx_hook(&args[2..]);
    }
    if args.len() >= 3
        && (args[1] == "ctxmode"
            || args[1] == "ctx"
            || args[1] == "context"
            || args[1] == "context-mode")
        && args[2] == "hook"
    {
        return run_ctx_hook(&args[3..]);
    }
    if args.len() >= 3 && args[1] == "grok-hook" && args[2] == "session-start" {
        return run_grok_session_start_hook();
    }
    if args.len() >= 2 && args[1] == "rtk" {
        return run_rtk_cli(&args[2..]);
    }
    if args.len() >= 3 && args[1] == "codex-perm" && args[2] == "codex" {
        return run_codex_perm_hook();
    }
    if args.len() >= 2 && args[1].starts_with('/') {
        let full = args[1..].join(" ");
        let res = toksi::agent_runtime::global_slash_engine().execute(&full, "toksi-cli");
        if res.handled {
            println!("{}", res.output);
            return 0;
        }
        if args[1].starts_with("/codegraph") {
            println!("{}", toksi::codegraph::handle_slash_command(&full, None));
            return 0;
        }
    }
    if args.len() >= 2 && args[1] == "chat" {
        return toksi::commands::run_chat_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "run" {
        return toksi::commands::run_runtime_run_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "exec" {
        return toksi::commands::run_runtime_exec_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "swarm" {
        return toksi::commands::run_runtime_swarm_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "resume" {
        return toksi::commands::run_runtime_resume_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "plugin" {
        return toksi::commands::run_plugin_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "security" {
        return toksi::commands::run_security_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "compile-blind" {
        return toksi::commands::run_compile_blind_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "advisory" {
        return toksi::commands::run_advisory_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "skills" {
        return toksi::commands::run_skills_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "sandbox" {
        return toksi::commands::run_sandbox_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "test" {
        return toksi::commands::run_test_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "train" {
        return toksi::commands::run_train_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "serve" {
        return toksi::commands::run_serve_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "eval" {
        return toksi::commands::run_eval_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "dataset" {
        return toksi::commands::run_dataset_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "compress" {
        return toksi::commands::run_compress_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "cluster" {
        return toksi::commands::run_cluster_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "otel" {
        return toksi::commands::run_otel_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "orchestrator" {
        return toksi::commands::run_orchestrator_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "ide-bridge" {
        return toksi::commands::run_ide_bridge_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "codegraph-hook" {
        return run_codegraph_index_hook();
    }
    if args.len() >= 3 && args[1] == "codegraph" && args[2] == "hook" {
        return run_codegraph_index_hook();
    }
    if args.len() >= 3 && args[1] == "cursor-hook" && args[2] == "project-rules" {
        return run_cursor_project_rules_hook();
    }
    if args.len() >= 2 && args[1] == "proxy" {
        return run_proxy_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "daemon" {
        return run_daemon_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "config" {
        return toksi::commands::run_config_cli(&args[2..]);
    }
    if args.len() >= 2 && (args[1] == "mem" || args[1] == "projectmem") {
        return toksi::projectmem::run_mem_cli(&args[2..]);
    }
    if args.len() >= 2
        && (args[1] == "ctxmode"
            || args[1] == "ctx"
            || args[1] == "context"
            || args[1] == "context-mode")
    {
        if args[1] == "context" || args[1] == "context-mode" {
            eprintln!("[deprecated] 'toksi {}' is renamed to 'toksi ctxmode'.", args[1]);
        }
        return toksi::contextmode::run_ctx_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "graph" {
        return toksi::codegraph::run_graph_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "icm" {
        return toksi::icm::run_icm_cli(&args[2..]);
    }
    if args.len() >= 2 && (args[1] == "aimemory" || args[1] == "handoff" || args[1] == "ai-memory") {
        if args[1] == "ai-memory" {
            eprintln!("[deprecated] 'toksi ai-memory' is renamed to 'toksi aimemory'.");
        }
        return toksi::aimemory::run_aimemory_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "tui" {
        return run_tui_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "dashboard" {
        return toksi::dashboard::run_dashboard_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "rules" {
        return toksi::rules::run_rules_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "refactor-router" {
        return toksi::commands::run_refactor_router_cli(&args[2..]);
    }
    if args.len() >= 2 && (args[1] == "heal-encoding" || args[1] == "heal-ascii") {
        return toksi::commands::run_heal_encoding_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "auth" {
        return toksi::commands::run_auth_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "byok" {
        return toksi::commands::run_byok_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "db" {
        return toksi::commands::run_db_cli(&args[2..]);
    }
    if args.len() >= 2 && args[1] == "agent" {
        return toksi::commands::run_agent_cli(&args[2..]);
    }

    let p = parse_args(&args[1..]);
    if p.bools.get("verbose") == Some(&true) {
        set_verbose(true);
    }
    if p.bools.get("version") == Some(&true) || p.bools.get("v") == Some(&true) || p.cmd == "version" {
        println!("{}", toksi_version());
        return 0;
    }
    if p.bools.get("help") == Some(&true) || p.cmd == "help" {
        println!("{}", help_text());
        return 0;
    }

    let agent_raw = p.flags.get("agents");
    let tool_raw = p.flags.get("tools");
    let agent_list = match parse_list(agent_raw, &agent_ids()) {
        Ok(l) => l,
        Err(e) => {
            L.err(&e);
            return 2;
        }
    };
    let tool_list = match parse_list(tool_raw, &tool_ids()) {
        Ok(l) => l,
        Err(e) => {
            L.err(&e);
            return 2;
        }
    };

    let command = if p.cmd.is_empty() { "init" } else { p.cmd.as_str() };
    let jobs = p.flags.get("jobs").and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
    let parallel = p.bools.get("parallel") == Some(&true) || jobs > 1;
    let opts = InitOptions {
        agents: agent_list,
        tools: tool_list,
        agent: p.flags.get("agent").map(|s| s.trim().to_lowercase()).unwrap_or_default(),
        yes: p.bools.get("yes") == Some(&true),
        dry_run: p.bools.get("dry-run") == Some(&true) || p.bools.get("dryrun") == Some(&true),
        verbose: p.bools.get("verbose") == Some(&true),
        jobs,
        parallel,
        ..Default::default()
    };

    match command {
        "init" => run_init(opts),
        "update" => run_update(opts),
        "doctor" => {
            let ws_flag = p.flags.get("workspace").cloned();
            let include_ws =
                ws_flag.is_some() || p.bools.get("workspace") == Some(&true) || p.bools.get("w") == Some(&true);
            run_doctor_with_options(DoctorOptions {
                offline: p.bools.get("offline") == Some(&true),
                json_output: p.bools.get("json") == Some(&true),
                fix: p.bools.get("fix") == Some(&true),
                workspace: ws_flag.filter(|s| !s.is_empty()).map(std::path::PathBuf::from),
                include_workspace: include_ws,
            })
        }
        "stats" => run_doctor(true, true, false),
        "gain" => run_gain(),
        "top" => run_top(p.bools.get("once") == Some(&true) || p.bools.get("1") == Some(&true)),
        "tui" => run_tui_cli(&args[2..]),
        "dashboard" => toksi::dashboard::run_dashboard_cli(&args[2..]),
        "prime" => run_prime(PrimeOptions {
            copy: p.bools.get("copy") == Some(&true) || p.bools.get("c") == Some(&true),
            json: p.bools.get("json") == Some(&true),
            output_file: p.flags.get("output").or_else(|| p.flags.get("o")).cloned(),
        }),
        "daemon" => run_daemon_cli(&args[2..]),
        "config" => toksi::commands::run_config_cli(&args[2..]),
        "info" => run_info(),
        "index" => run_index(opts, p.bools.get("auto") == Some(&true)),
        "disable" => run_disable(opts),
        "uninstall" => run_uninstall(opts),
        "rtk" => run_rtk_cli(&args[2..]),
        "mem" | "projectmem" => toksi::projectmem::run_mem_cli(&args[2..]),
        "ctx" => toksi::contextmode::run_ctx_cli(&args[2..]),
        "graph" | "codegraph" => toksi::codegraph::run_graph_cli(&args[2..]),
        "icm" => toksi::icm::run_icm_cli(&args[2..]),
        "handoff" | "aimemory" => toksi::aimemory::run_handoff_cli(&args[2..]),
        "rules" => toksi::rules::run_rules_cli(&args[2..]),
        "auth" => toksi::commands::run_auth_cli(&args[2..]),
        "byok" => toksi::commands::run_byok_cli(&args[2..]),
        "db" => toksi::commands::run_db_cli(&args[2..]),
        "agent" => toksi::commands::run_agent_cli(&args[2..]),
        "self-update" => run_self_update(p.bools.get("check") == Some(&true)),
        _ => {
            println!("{}", help_text());
            L.err(&format!("Unknown command: {}", command));
            1
        }
    }
}
