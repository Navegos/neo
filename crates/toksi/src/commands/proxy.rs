// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/commands/proxy.rs
// created: 2026-10-05
// lastModified: 2026-11-16

#![deny(unsafe_code)]

use std::collections::HashSet;

use crate::agents::proxy_agent::{
    active_proxy_agents, configure_proxy_agent, detect_proxy, proxy_agent_applicable,
    proxy_agent_uses_headroom, proxy_spec_for, proxy_state_label, remove_proxy_agent, ProxyState,
};
use crate::agents::proxy_protocol::ProxyWireKind;
use crate::agents::{copilot_cli_proxy_port, copilot_proxy_port};
use crate::commands::helpers::*;
use crate::core::get_agent;
use crate::headroom::autostart::{
    disable_proxy_autostart, enable_proxy_autostart, proxy_autostart_enabled, start_proxy,
    stop_proxy,
};
use crate::headroom::proxy::{acquire_proxy_lifecycle_lock, proxy_port, proxy_running};
use crate::util::colors::*;
use crate::util::headroom_proxy::set_proxy_routing_enabled;
use crate::util::logger::L;
use crate::util::progress::*;

pub fn proxy_agent_ids() -> Vec<String> {
    crate::agents::proxy_agent::proxy_agent_ids()
}

pub fn resolve_proxy_agents(requested: &Option<Vec<String>>, for_up: bool) -> (Vec<String>, Vec<String>) {
    let valid_ids = proxy_agent_ids();
    let valid_set: HashSet<&str> = valid_ids.iter().map(|s| s.as_str()).collect();

    if let Some(req) = requested {
        let mut selected = Vec::new();
        let mut unknown = Vec::new();
        for id in req {
            if valid_set.contains(id.as_str()) {
                selected.push(id.clone());
            } else {
                unknown.push(id.clone());
            }
        }
        return (selected, unknown);
    }

    let cfg_defaults = crate::config::resolve_default_agents();
    if !cfg_defaults.is_empty() {
        let mut selected = Vec::new();
        for id in cfg_defaults {
            let norm = match id.as_str() {
                "antigravity-cli" | "antigravity-ide" | "agy" => "antigravity".to_string(),
                "copilot-cli" | "copilot-vscode" | "copilot-ide" => "copilot".to_string(),
                "claude-cli" | "claude-code" | "claude-desktop" => "claude".to_string(),
                "cursor-cli" | "cursor-ide" => "cursor".to_string(),
                "grok-cli" | "grok-ide" => "grok".to_string(),
                _ => id,
            };
            if valid_set.contains(norm.as_str())
                && !selected.contains(&norm)
                && (!for_up || (norm != "grok" && proxy_agent_applicable(&norm)))
            {
                selected.push(norm);
            }
        }
        if !selected.is_empty() {
            return (selected, Vec::new());
        }
    }

    let mut auto = Vec::new();
    for id in valid_ids {
        if for_up && id == "grok" {
            continue;
        }
        if !for_up || proxy_agent_applicable(&id) {
            auto.push(id);
        }
    }
    (auto, Vec::new())
}

pub fn validate_proxy_up_agents(targets: &[String], explicit: bool) -> Result<(), String> {
    for id in targets {
        if id == "grok" {
            if explicit {
                return Err("grok does not support proxy routing".into());
            }
            continue;
        }
        if explicit && !proxy_agent_applicable(id) {
            return Err(format!("agent '{}' is not installed or configured on this machine", id));
        }
    }
    Ok(())
}

pub fn validate_proxy_lane_ports() -> Result<(), String> {
    let main_p = proxy_port();
    let cop_p = copilot_proxy_port();
    let cop_cli_p = copilot_cli_proxy_port();
    if main_p == cop_p || main_p == cop_cli_p || cop_p == cop_cli_p {
        return Err(format!(
            "conflicting proxy lane ports: headroom={}, copilot={}, copilot-cli={}",
            main_p, cop_p, cop_cli_p
        ));
    }
    crate::config::resolved_ports()
        .validate()
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn proxy_instructions(agent_id: &str) -> Vec<String> {
    let port = proxy_port();
    match agent_id {
        "cursor" => vec![
            format!("Cursor settings \u{2192} Models \u{2192} Override OpenAI Base URL: http://127.0.0.1:{}/v1", port),
        ],
        _ => Vec::new(),
    }
}

pub fn run_proxy_up(opts: InitOptions) -> i32 {
    cmd_header("proxy up", "route agents through headroom");

    let explicit = opts.agents.is_some();
    let (targets, unknown) = resolve_proxy_agents(&opts.agents, true);
    if !unknown.is_empty() {
        L.err(&format!("unknown proxy agent(s): {}", join_comma(&unknown)));
        return 1;
    }
    if let Err(e) = validate_proxy_up_agents(&targets, explicit) {
        L.err(&e);
        return 1;
    }
    if let Err(e) = validate_proxy_lane_ports() {
        L.err(&e);
        return 1;
    }

    if opts.dry_run {
        L.raw(&format!(
            "  {} Dry run \u{2014} would start headroom and configure agents.",
            C.cyan(Sym::INFO)
        ));
        L.raw("");
        return 0;
    }

    let _lifecycle_lock = match acquire_proxy_lifecycle_lock() {
        Ok(l) => l,
        Err(e) => {
            L.err(&format!("proxy lifecycle lock: {}", e));
            return 1;
        }
    };

    let _ = set_proxy_routing_enabled(true);
    let needs_headroom = targets.iter().any(|id| proxy_agent_uses_headroom(id));
    if needs_headroom {
        if let Err(e) = start_proxy() {
            L.err(&format!("failed to start headroom proxy: {}", e));
            return 1;
        }
        let _ = enable_proxy_autostart();
    }

    tree_top("Agents");
    let mut configured = Vec::new();
    let mut manual_notes = Vec::new();

    for id in &targets {
        let label = get_agent(id)
            .map(|a| a.label.clone())
            .unwrap_or_else(|| id.clone());
        if let Some(spec) = proxy_spec_for(id)
            && spec.wire_kind == ProxyWireKind::Manual
        {
            tree_leaf(&format!(
                "{} {} {}",
                C.cyan(Sym::INFO),
                paint_name(&pad_end(&label, 16)),
                C.cyan("manual setup required")
            ));
            manual_notes.extend(proxy_instructions(id));
            continue;
        }
        let ok = configure_proxy_agent(id);
        if ok {
            if id == "copilot" && crate::agents::copilot::copilot_vscode_proxy_wired() && !crate::headroom::copilot_proxy_running() {
                let _ = crate::headroom::start_copilot_proxy();
            }
            configured.push(id.clone());
            tree_leaf(&format!(
                "{} {} {}",
                C.green(Sym::CHECK),
                paint_name(&pad_end(&label, 16)),
                C.green("routed")
            ));
        } else {
            tree_leaf(&format!(
                "{} {} {}",
                C.yellow(Sym::WARN),
                paint_name(&pad_end(&label, 16)),
                C.yellow("could not route")
            ));
            for prev in configured.iter().rev() {
                let _ = remove_proxy_agent(prev);
            }
            tree_close();
            L.err(&format!("failed to configure proxy for {}", id));
            return 1;
        }
    }
    tree_close();

    if !manual_notes.is_empty() {
        tree_corner("Manual Steps");
        for note in manual_notes {
            tree_leaf(&C.gray(&note));
        }
        tree_close();
    }

    let _ = crate::env_injector::inject_proxy_env();
    tree_status(&[status_ok(&format!(
        "Headroom running on port {}.",
        proxy_port()
    ))]);
    print_repo_footer(true);
    L.raw("");
    0
}

pub fn run_proxy_down(opts: InitOptions) -> i32 {
    cmd_header("proxy down", "restore direct agent connections");

    let explicit = opts.agents.is_some();
    let (targets, unknown) = resolve_proxy_agents(&opts.agents, false);
    if !unknown.is_empty() {
        L.err(&format!("unknown proxy agent(s): {}", join_comma(&unknown)));
        return 1;
    }

    if opts.dry_run {
        L.raw(&format!(
            "  {} Dry run \u{2014} would restore direct routing and stop headroom.",
            C.cyan(Sym::INFO)
        ));
        L.raw("");
        return 0;
    }

    let _lifecycle_lock = match acquire_proxy_lifecycle_lock() {
        Ok(l) => l,
        Err(e) => {
            L.err(&format!("proxy lifecycle lock: {}", e));
            return 1;
        }
    };

    tree_top("Agents");
    for id in &targets {
        let label = get_agent(id)
            .map(|a| a.label.clone())
            .unwrap_or_else(|| id.clone());
        if id == "copilot" {
            let _ = crate::headroom::stop_copilot_proxy();
        }
        let ok = remove_proxy_agent(id);
        let mark = if ok { C.green(Sym::CHECK) } else { C.gray(Sym::BULLET) };
        let status = if ok {
            C.green("restored")
        } else {
            C.gray("untouched")
        };
        tree_leaf(&format!("{} {} {}", mark, paint_name(&pad_end(&label, 16)), status));
    }
    tree_close();

    if !explicit || active_proxy_agents().is_empty() {
        let _ = disable_proxy_autostart();
        let _ = stop_proxy();
        let _ = set_proxy_routing_enabled(false);
        let _ = crate::env_injector::teardown_proxy_env();
        tree_status(&[status_ok("Headroom stopped and agent routing restored.")]);
    } else {
        tree_status(&[status_ok("Selected agent routing restored.")]);
    }

    print_repo_footer(true);
    L.raw("");
    0
}

pub fn run_proxy_status(opts: InitOptions) -> i32 {
    cmd_header("proxy status", "headroom proxy routing");

    let running = proxy_running();
    let autostart = proxy_autostart_enabled();

    tree_top("Daemon");
    let status_str = if running {
        format!("{} on port {}", C.green("running"), proxy_port())
    } else {
        C.dim("stopped")
    };
    tree_leaf(&format!("{}{}", paint_key(&pad_end("status", 12)), status_str));
    let autostart_str = if autostart {
        C.green("enabled")
    } else {
        C.dim("disabled")
    };
    tree_leaf(&format!(
        "{}{}",
        paint_key(&pad_end("autostart", 12)),
        autostart_str
    ));
    tree_close();

    let (targets, _) = resolve_proxy_agents(&opts.agents, false);
    tree_corner("Agents");
    for id in &targets {
        let label_name = get_agent(id)
            .map(|a| a.label.clone())
            .unwrap_or_else(|| id.clone());
        let det = detect_proxy(id);
        let state_label = proxy_state_label(det.state);
        let mark = match det.state {
            ProxyState::ProxyStateManaged
            | ProxyState::ProxyStateManagedBYOK
            | ProxyState::ProxyStateManagedOAuth => C.green(Sym::CHECK),
            ProxyState::ProxyStateNativeDirect
            | ProxyState::ProxyStateNativeUnconfigured
            | ProxyState::ProxyStateAbsent => C.gray(Sym::BULLET),
            _ => C.yellow(Sym::WARN),
        };
        let detail_suffix = if !det.detail.is_empty() {
            format!(" {}", C.gray(&format!("({})", det.detail)))
        } else {
            String::new()
        };
        tree_leaf(&format!(
            "{} {} {}{}",
            mark,
            paint_name(&pad_end(&label_name, 16)),
            state_label,
            detail_suffix
        ));
    }
    tree_close();

    print_repo_footer(true);
    L.raw("");
    0
}

pub fn proxy_help_text() -> String {
    let cy = |s: &str| C.cyan(s);
    format!(
        "{} \u{2014} headroom HTTP-proxy daemon (cache mode)\n\n\
        {}\n  {}   Start local Headroom and route agents through it\n\
          {}   Restore Toksi-owned routing and stop Headroom\n\
          {}        Restart local Headroom and re-apply agent routing\n\
          {}         Show daemon + per-agent wiring state\n\n\
        {}\n  Native agent settings are changed; shell startup files are not.\n\
          Existing OAuth/BYOK settings are preserved where supported.\n\
          If you edit a managed setting, down refuses to overwrite it.\n\n\
          down --agents <list> leaves shared Headroom running for other agents.\n\
        {}\n  --agents <list>    Limit to: claude,codex,opencode,omp,kilo,pi,droid,grok,copilot,cline,cursor,antigravity (default: all; --agent alias)\n\
          --dry-run          Show what would be wired without changing anything\n\
          --help             Show this help\n",
        C.bold(&cy("toksi proxy")),
        C.bold("Usage:"),
        cy("toksi proxy up|start"),
        cy("toksi proxy down|stop"),
        cy("toksi proxy restart"),
        cy("toksi proxy status"),
        C.bold("Safety:"),
        C.bold("Flags:")
    )
}

fn parse_agents_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn run_proxy_cli(argv: &[String]) -> i32 {
    let mut cmd = String::new();
    let mut dry_run = false;
    let mut verbose = false;
    let mut help = false;
    let mut agents_opt: Option<Vec<String>> = None;
    let mut serve_mode = false;
    let mut i = 0;
    while i < argv.len() {
        let a = &argv[i];
        if a == "--help" || a == "-h" || a == "help" {
            help = true;
        } else if a == "--dry-run" || a == "--dryrun" {
            dry_run = true;
        } else if a == "--verbose" {
            verbose = true;
        } else if (a == "--agents" || a == "--agent") && i + 1 < argv.len() {
            agents_opt = Some(parse_agents_csv(&argv[i + 1]));
            i += 1;
        } else if let Some(raw) = a
            .strip_prefix("--agents=")
            .or_else(|| a.strip_prefix("--agent="))
        {
            agents_opt = Some(parse_agents_csv(raw));
        } else if (a == "--port" || a == "-p") && i + 1 < argv.len() {
            if let Ok(p) = argv[i + 1].parse::<u16>()
                && p > 0
            {
                crate::config::set_runtime_headroom_port_override(Some(p));
            }
            serve_mode = true;
            i += 1;
        } else if let Some(p_str) = a.strip_prefix("--port=") {
            if let Ok(p) = p_str.parse::<u16>()
                && p > 0
            {
                crate::config::set_runtime_headroom_port_override(Some(p));
            }
            serve_mode = true;
        } else if a == "--anthropic-api-url" && i + 1 < argv.len() {
            crate::config::set_runtime_base_url_override("anthropic", &argv[i + 1]);
            serve_mode = true;
            i += 1;
        } else if a == "--openai-api-url" && i + 1 < argv.len() {
            crate::config::set_runtime_base_url_override("openai", &argv[i + 1]);
            serve_mode = true;
            i += 1;
        } else if a == "--gemini-api-url" && i + 1 < argv.len() {
            crate::config::set_runtime_base_url_override("gemini", &argv[i + 1]);
            serve_mode = true;
            i += 1;
        } else if a == "--cloudcode-api-url" && i + 1 < argv.len() {
            crate::config::set_runtime_base_url_override("cloudcode", &argv[i + 1]);
            serve_mode = true;
            i += 1;
        } else if a == "--no-cache" {
            serve_mode = true;
        } else if cmd.is_empty() && !a.starts_with('-') {
            if let Ok(p) = a.parse::<u16>()
                && p > 0
            {
                crate::config::set_runtime_headroom_port_override(Some(p));
                serve_mode = true;
            } else {
                cmd = a.clone();
            }
        }
        i += 1;
    }

    if cmd.is_empty() && serve_mode {
        cmd = "serve".to_string();
    }

    if help || cmd == "help" {
        println!("{}", proxy_help_text());
        return 0;
    }

    let opts = InitOptions {
        agents: agents_opt,
        dry_run,
        verbose,
        ..Default::default()
    };

    match cmd.as_str() {
        "up" | "start" => run_proxy_up(opts),
        "down" | "stop" => run_proxy_down(opts),
        "restart" => {
            let down_code = run_proxy_down(opts.clone());
            if down_code != 0 {
                return down_code;
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
            run_proxy_up(opts)
        }
        "status" | "" => run_proxy_status(opts),
        "serve" => {
            if let Err(e) = crate::headroom::proxy::run_proxy_foreground() {
                L.err(&e.to_string());
                1
            } else {
                0
            }
        }
        _ => {
            L.err(&format!("Unknown proxy subcommand: {}", cmd));
            println!("{}", proxy_help_text());
            1
        }
    }
}
