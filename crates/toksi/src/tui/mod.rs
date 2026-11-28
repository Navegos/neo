// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/tui/mod.rs
// created: 2026-10-30
// lastModified: 2026-11-18

#![deny(unsafe_code)]

pub mod app;
pub mod r3bl_engine;
pub mod views;
pub mod widgets;

#[cfg(test)]
mod tests;

use std::io::stdout;
use std::time::Duration;

use crossterm::{
    cursor::{Hide, Show},
    event::{self, DisableMouseCapture, EnableMouseCapture, Event},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    Frame, Terminal,
};

pub use app::App;
pub use r3bl_engine::{
    sanitize_ui_ascii, FlexBox, FlexConstraint, FlexDirection, GraphicsProtocol, HoverHitMap,
    InputGateDecision, PixelCharBuffer, R3blSurfaceDocument, RealmFocusTree, WinitInputGate,
};
use views::*;
use widgets::{render_footer, render_header, render_tab_bar};

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), Show, LeaveAlternateScreen, DisableMouseCapture);
    }
}

pub fn run_tui() -> i32 {
    run_tui_with_tab(0)
}

pub fn run_tui_with_tab(initial_tab: usize) -> i32 {
    let is_tty = crossterm::tty::IsTty::is_tty(&stdout());
    if !is_tty {
        eprintln!("toksi tui requires an interactive terminal (TTY)");
        return 1;
    }

    if enable_raw_mode().is_err() {
        eprintln!("Failed to enable terminal raw mode");
        return 1;
    }

    let _guard = TerminalGuard;
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), Show, LeaveAlternateScreen, DisableMouseCapture);
        prev_hook(info);
    }));

    let mut stdout = stdout();
    if execute!(stdout, EnterAlternateScreen, Hide, EnableMouseCapture).is_err() {
        return 1;
    }

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("Failed to initialize ratatui terminal backend: {}", e);
            return 1;
        }
    };

    let mut app = App::new();
    app.current_tab = initial_tab.min(app.tab_names.len().saturating_sub(1));

    let poll_timeout = Duration::from_millis(16);

    while !app.should_quit {
        if let Err(e) = terminal.draw(|f| render_ui(f, &mut app)) {
            eprintln!("Terminal draw error: {}", e);
            break;
        }

        // Non-blocking 60 FPS event polling (16ms timeout)
        if let Ok(true) = event::poll(poll_timeout)
            && let Ok(ev) = event::read()
        {
                match ev {
                    Event::Key(key) => {
                        if !matches!(
                            app.r3bl_gate.evaluate_key(key),
                            InputGateDecision::RejectReleaseOrBounce
                        ) {
                            app.handle_key(key);
                        }
                    }
                    Event::Mouse(mouse) => {
                        let area = terminal
                            .size()
                            .map(|s| ratatui::layout::Rect::new(0, 0, s.width, s.height))
                            .unwrap_or_default();
                        app.handle_mouse(mouse, area);
                    }
                    Event::Resize(_, _) => {
                        // Terminal resize is automatically redrawn next loop iteration
                    }
                    _ => {}
                }
        }

        app.tick();
    }

    0
}

/// Deterministic ASCII `r3bl_engine` snapshot for `toksi tui --plain` or non-TTY scripts.
pub fn render_plain_dashboard(initial_tab: usize) -> String {
    let mut app = App::new();
    app.current_tab = initial_tab.min(app.tab_names.len().saturating_sub(1));
    let tab_name = app.tab_names[app.current_tab];
    let mut doc = R3blSurfaceDocument::new(
        "toksi tui",
        format!(
            "tab=[{}:{}] proxy={} daemon={}",
            app.current_tab + 1,
            tab_name,
            if app.monitor.proxy_up { "UP" } else { "DOWN" },
            if app.monitor.daemon_up { "OK" } else { "OFF" }
        ),
    );
    doc.hovered_region = app.hovered_region.clone();
    doc.push_section(
        "Metrics",
        vec![
            r3bl_engine::render_ascii_gauge("Compression", app.monitor.compression_pct, 16),
            r3bl_engine::render_ascii_gauge("Cache Warmth", app.monitor.cache_warmth_pct, 16),
            format!(
                "lifetime_saved={} today_saved={} total_calls={} cost_saved=${:.2}",
                app.monitor.tokens_saved_lifetime,
                app.monitor.tokens_saved_today,
                app.monitor.total_calls,
                app.monitor.cost_saved_usd
            ),
        ],
    );
    doc.push_section(
        "Tabs",
        app.tab_names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let marker = if i == app.current_tab { "*" } else { " " };
                format!("[{marker}] {}: {n}", i + 1)
            })
            .collect(),
    );
    doc.footer = "Tabs: [1..0/Tab] | [?] Help | [q] Quit".to_string();
    doc.render_plain()
}

fn render_ui(f: &mut Frame, app: &mut App) {
    let size = f.area();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // Top Status Bar
            Constraint::Length(2), // Navigation Tabs
            Constraint::Min(10),   // Active Tab Viewport
            Constraint::Length(2), // Bottom Keybindings Footer
        ])
        .split(size);

    app.hover_map.clear();
    app.hover_map.register("header", "Header Status", chunks[0]);
    app.hover_map.register("tabs", "Navigation Tabs", chunks[1]);
    app.hover_map.register("viewport", app.tab_names[app.current_tab], chunks[2]);
    app.hover_map.register("footer", "Keybindings Footer", chunks[3]);

    render_header(f, chunks[0], app);
    render_tab_bar(f, chunks[1], app);

    match app.current_tab {
        0 => render_monitor_view(f, chunks[2], app),
        1 => render_warroom_view(f, chunks[2], app),
        2 => render_agents_view(f, chunks[2], app),
        3 => render_quotas_view(f, chunks[2], app),
        4 => render_memory_view(f, chunks[2], app),
        5 => render_graph_view(f, chunks[2], app),
        6 => render_sandbox_view(f, chunks[2], app),
        7 => render_headroom_view(f, chunks[2], app),
        8 => render_governance_view(f, chunks[2], app),
        9 => render_logs_view(f, chunks[2], app),
        _ => {}
    }

    render_footer(f, chunks[3], app);
}
