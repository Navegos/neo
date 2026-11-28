# Phase 16.1: High-Performance 10-Tab Async Mouse-Capable TUI

> **Status (Wave 20 / v7.0):** `[DEEP-RESEARCH-DONE]` `[PLAN-DONE]` `[PLAN-IMPLEMENTED]` `[PLAN-FIXED]` `[SOURCE-CODE-IMPLEMENTED-AND-FULLY-COMPLETE]`

## Ready-to-Run Chat Prompt
```text
Read crates/toksi/CONSOLIDATION_PLAN.md, crates/toksi/PLAN.md, .toksi/projectmem/plan.md, .toksi/projectmem/PROJECT_MAP.md, .toksi/projectmem/summary.md, .agents/brain/PHASE_16_1_MOUSE_CAPABLE_TUI.md first to understand the global master architecture, cross-tool coupling, directory topology, features, etc.

Execute Phase 16.1: High-Performance 10-Tab Async Mouse-Capable Interactive TUI.
Targets:
  - crates/toksi/src/tui/mod.rs
  - crates/toksi/src/tui/app.rs
  - crates/toksi/src/tui/views/mod.rs
  - crates/toksi/src/tui/views/* (align exact 10 tabs matching Web Cockpit)
  - crates/toksi/src/tui/widgets/button.rs
  - crates/toksi/src/commands/tui.rs

Disciplinary & Portability Requirements:
1. Safe Rust (Edition 2024): `#![deny(unsafe_code)]` enforced strictly. Zero compiler warnings (`RUSTFLAGS="-D warnings"`).
2. Zero Panics Policy: Strictly prohibit `.unwrap()`, `.expect()`, `panic!()`. Use `thiserror` for domain errors.
3. Mouse-Capable 10-Tab Interactive TUI: Enable crossterm `EnableMouseCapture`. Align exact 9 views matching the Web Cockpit (`Savings`, `The War Room`, `AI Agent Fleet & Quotas`, `Memory Decision DAG`, `CodeGraph Explorer`, `Sandbox Inspector`, `System Controls`, `AI Gateway & Quotas`, `Keyring & Database`).
4. Non-Blocking 60 FPS Event Loop: Receive lock-free snapshots via `tokio::sync::watch::Receiver<DashboardSnapshot>`; never run synchronous SQLite/HTTP calls inside the render/event loop so keys (`1..9`, `Tab`, `Shift+Tab`, arrows) and mouse clicks respond in `< 5ms` with zero hangs.
5. Authentic Telemetry & Zero Paid-Tier Gates: True token consumption (`0` when idle; delete `init_waterfall_samples()` fake data), configured-only visibility in Savings/Gateway/Keyring, PATH availability grey-out in Fleet, clickable heatmap detail popup, multi-instance `<byok, model, effort>` routing controls, normalized Keyring (`gemini:antigravity`), DB export/import controls, and ZERO `[PAID]`/`[DISQUALIFIED-FREE]` badges.

Requirements:
1. Mouse-Enabled 10-Tab Interactive TUI:
   - Enable mouse capture in Crossterm (`EnableMouseCapture` on start, `DisableMouseCapture` on exit).
   - Route mouse click events in `app.rs`:
     * Clicking tabs instantly switches all 9 views (`Savings`, `The War Room`, `AI Agent Fleet & Quotas`, `Memory Decision DAG`, `CodeGraph Explorer`, `Sandbox Inspector`, `System Controls`, `AI Gateway & Quotas`, `Keyring & Database`).
     * Clicking table rows selects configured agents, `<byok, model, effort>` profiles, or memory DAG nodes/heatmap cells for drilldown inspection.
     * Clicking action buttons triggers operations (`Direct-Wire`, `Config-Wire`, `Unwire`, `Fix`, `Refresh Models`, `Export/Import DB`, `Daemon Start/Stop`).
     * Mouse wheel smoothly scrolls logs and inspection panels.
2. Fix Terminal Hangs & Input Locking:
   - Replace blocking event/DB calls with `crossterm::event::poll(Duration::from_millis(16))` reading background-collected `watch::Receiver<DashboardSnapshot>`.
   - Ensure keyboard navigation (`1..9`, `Tab`, arrows) and mouse clicks never hang or lock up.
3. Futuristic Telemetry UI & Clean Configured Data:
   - High-contrast cyber-slate/cyan/emerald/amber aesthetic matching Web Cockpit.
   - Show true configured token savings, `direct-wired` vs `config-wired` badges, PATH availability, read-only plan & `hour..year` quota windows without `[PAID]`/`[DISQUALIFIED-FREE]` restrictions.
4. Verification:
   - Run `cargo check -p toksi`, `cargo clippy -p toksi --all-targets -- -D warnings`, and targeted `cargo test -p toksi` honoring **35-component `<toksi-siagent>`**, **495 mandated vaults**, **43** `.agents/brain/*.md` guides (`PHASE_01`..`PHASE_19_6`), `DirectWireBus`, shared 7-entrypoint `HeadroomEffortCompressor`, zero paid-tier restrictions, canonical `<repo>/.toksi/projectmem/`, and externalized zero-bloat `<skills>` & `<advisory>`.
```

---

## Technical Specifications & Details

### 1. Architectural Scope & Subsystems
- **Mouse Capture Lifecycle** (`src/tui/mod.rs`): Initializes terminal in alternate screen with raw mode and `EnableMouseCapture`. Clean exit hook guarantees terminal restoration.
- **Event Dispatcher & Click Hit-Testing** (`src/tui/app.rs`): Maps screen coordinates `(x, y)` to UI element hit-boxes (tabs, table rows, buttons) to trigger actions.
- **Asynchronous Loop Architecture**: Uses `tokio::select!` interleaving terminal input events, background metric updates, and periodic redraws.

### 2. Disciplinary Standards & Invariants
- Terminal state must be restored cleanly even on abnormal termination or panic via custom panic hook.
- CPU usage of the idle TUI must remain <0.5%.

### 3. Verification Criteria
- `cargo check -p toksi` passes with 0 warnings.
- `cargo test -p toksi -- tui` passes 100%.
- TUI launches cleanly with `toksi tui` and responds to mouse clicks and arrow keys without freezing.

---

## Wave 18 (v5.2) Synchronization Addendum
- Tab 1 surfaces `tokview` + `phoenix` OpenInference savings/effort telemetry (`Low`/`Medium`/`High`), `tokenspeed` percentiles, `vmon`/`cuda-rust` GPU metrics, and `:9098` Protocol Bus status across **495 mandated vaults** and **35-component `<toksi-siagent>`** (**43** `.agents/brain/*.md` guides, shared 7-entrypoint `HeadroomEffortCompressor`, zero paid-tier restrictions, canonical `<repo>/.toksi/projectmem/`, externalized `<skills>` & `<advisory>`).
- Tab 4 displays paused `temporal`/`restate`/`langgraph`/`<repo>/.toksi/projectmem/plan_checkpoints/<plan_id>.json` states with one-click `/resume` trigger.
- Tab 5 surfaces `skill-scanner` multi-engine/CEL policy findings (SARIF 2.1.0), built-in 41-language SAST/OSV findings (`src/security/`), `Navegos/advisory` O(1) prefix search + `publish-pr` status, and `skilldoctor`/`agentskills` YAML frontmatter healing status; Tab 6 surfaces 5-backend OS sandbox (`native` / `sandbox-runtime` / `OpenShell` / `E2B` / `sbx`), ADR interception & quarantine events (`adr.rs`), `CommandGuard` offensive-policy + bypass kill-switch audit log (`guard.rs`), `opa`/`cedar` Policy-as-Code + `spire` IAM attestation + `Guardrails`/`llm-guard` + `defenseclaw` fail-closed hookguard/`tool-chains.json`/`audit-evidence`, `<enforce>` violations, and `sage` threat blocks; Tab 7 exposes Interactive Plugin Manager (`src/plugins/`), External `<skills>` Sync Manager (`Navegos/skills` + user skills dir, `[repositories]`), Google Cloud ADC (`AGY_ADC_AUTH=true`) project/location & `/effort` controls; Tab 9 exposes `plugins_registry`, `blind_signatures`, `advisory_embargoes`, `adr_audit_events` + `byok_profiles` DB export/import.

## Wave 19 (v6.0) Synchronization Addendum
- **Verified 8-State Status:** `[DEEP-RESEARCH-DONE]` `[PLAN-DONE]` `[PLAN-FIXED]`
- **Wave 19 Reconciliation:** 10-Tab Ratatui TUI rendered; Wave 19 extends async live telemetry panels for dedicated `_worker` subprocesses, `/workforce`, `/spec`, and `toksi train | serve | eval` (`PHASE_19_2`, `19_5`, `19_6`).

## Wave 20 (v7.0) Synchronization Addendum
- Synchronized against **493 unique mandated vaults** (Sections 2.1-2.17 `[DEEP-RESEARCH-DONE]`) and all **49** `.agents/brain/*.md` guides (`INDEX_AND_EXECUTION_GUIDE.md` + `PHASE_01..PHASE_20_6`).
- Enforces `<toksi-siagent>` (`_worker siagent`, 22 Orchestrator Modes, 29 slash commands), decoupled 10-Tab UI, `~/.toksi/services/*.db`, `ctxmode`/`aimemory` renames, `docker/compose.test.yaml`, 11 AI/ML Pillars, Distributed Cluster Stack (`src/cluster/`), and OpenTelemetry Rust (`gen_ai.*`).
