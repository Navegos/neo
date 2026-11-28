// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/dashboard/assets/app.js
// created: 2026-10-30
// lastModified: 2026-11-18

// toksi dashboard client application - pure vanilla ES6+ with zero external npm dependencies

class ToksiApp {
  constructor() {
    this.state = {
      overview: {
        proxy_up: false,
        daemon_up: false,
        tokens_saved_lifetime: 0,
        tokens_saved_today: 0,
        tokens_saved_7d: 0,
        cost_saved_usd: 0.00,
        total_calls: 0,
        compression_pct: 0.0,
        cache_warmth_pct: 0.0,
      },
      waterfall: [],
      agents: [],
      memory: {
        items: [],
        dag_nodes: [],
        dag_links: [],
        heatmap: [],
      },
      codegraph: {
        symbols: [],
        selected_symbol: null,
        blast_depth: 3,
      },
      byok_routes: [],
      sse_connected: false,
    };

    this.presets = {
      cargo: `   Compiling toksi v0.4.0 (D:\\AI\\neo\\crates\\toksi)
   Compiling syn v2.0.98
   Compiling quote v1.0.38
warning: unused variable: \`x\`
  --> crates\\toksi\\src\\temp.rs:14:9
   |
14 |     let x = 42;
   |         ^ help: if this is intentional, prefix it with an underscore: \`_x\`
   |
   = note: \`#[warn(unused_variables)]\` on by default

test commands::doctor::tests::test_doctor_probe ... ok
test commands::init::tests::test_init_all ... ok
test headroom::cache_align::tests::test_1024_alignment ... ok
test projectmem::fts::tests::test_fts5_search ... ok
test rtk::filter::tests::test_ansi_strip ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s`,

      git: `On branch main
Your branch is up to date with 'origin/main'.

Changes not staged for commit:
  (use "git add <file>..." to update what will be committed)
  (use "git restore <file>..." to discard changes in working directory)
	modified:   crates/toksi/CONSOLIDATION_PLAN.md
	modified:   crates/toksi/src/main.rs

Untracked files:
  (use "git add <file>..." to include in what will be committed)
	crates/toksi/src/dashboard/

no changes added to commit (use "git add" to track)`,

      npm: `npm warn deprecated rimraf@2.6.3: Rimraf versions prior to v4 are no longer supported
npm warn deprecated inflight@1.0.6: This module is not supported, and leaks memory.
npm warn deprecated glob@7.2.3: Glob versions prior to v9 are no longer supported
added 842 packages from 612 contributors and audited 845 packages in 14.821s
112 packages are looking for funding
  run \`npm fund\` for details
found 0 vulnerabilities`,

      json: `{\n  "status": "success",\n  "data": [\n    {"id": 1, "name": "Item A", "details": "Unused debug metadata in payload", "timestamp": "2026-10-30T12:00:00Z"},\n    {"id": 2, "name": "Item B", "details": "Redundant nested dictionary fields", "timestamp": "2026-10-30T12:01:00Z"}\n  ],\n  "paging": {"page": 1, "total": 1000, "has_more": true}\n}`
    };
  }

  init() {
    this.setupTabs();
    this.connectSSE();
    this.loadOverview();
    this.loadWaterfall();
    this.loadAgents();
    this.loadMemory();
    this.loadCodeGraph();
    this.loadByokRoutes();
    this.loadSystemConfig();
    this.loadWarRoom();
    this.loadGatewayControls();
    this.loadKeyringAndDb();
    this.loadSandboxSecurity();
    this.loadPlugins();
    this.loadSkillsStatus();
    this.loadSystemLogs();
    this.loadActivityRoom();
    this.loadOrchestratorModes();
    this.browseDbTable();
    this.applySandboxPreset('cargo');

    // Polling fallback if SSE drops
    setInterval(() => {
      if (!this.state.sse_connected) {
        this.loadOverview();
      }
    }, 5000);
  }

  // --- Tabs Navigation ---
  setupTabs() {
    document.querySelectorAll('.tab-btn').forEach(btn => {
      btn.addEventListener('click', () => {
        const tabId = btn.getAttribute('data-tab');
        document.querySelectorAll('.tab-btn').forEach(b => b.classList.remove('active'));
        document.querySelectorAll('.tab-pane').forEach(p => p.classList.remove('active'));
        btn.classList.add('active');
        const target = document.getElementById(tabId);
        if (target) target.classList.add('active');
      });
    });
  }

  // --- SSE Real-time Stream ---
  connectSSE() {
    const ssePill = document.getElementById('sse-pill');
    const sseText = document.getElementById('sse-text');

    try {
      const evtSource = new EventSource('/api/events');
      evtSource.onopen = () => {
        this.state.sse_connected = true;
        if (ssePill) {
          ssePill.className = 'status-pill online';
          sseText.textContent = 'LIVE SSE (9100)';
        }
      };

      evtSource.onmessage = (e) => {
        try {
          const data = JSON.parse(e.data);
          if (data.type === 'tick' || data.type === 'snapshot') {
            if (data.payload) {
              this.handleLiveTick(data.payload);
              if (data.payload.quotas) {
                this.renderQuotaGauges(data.payload.quotas);
              }
            }
          } else if (data.type === 'waterfall_item') {
            this.prependWaterfallItem(data.payload);
          }
        } catch (err) {
          console.error('SSE parse error:', err);
        }
      };

      evtSource.onerror = () => {
        this.state.sse_connected = false;
        if (ssePill) {
          ssePill.className = 'status-pill offline';
          sseText.textContent = 'RECONNECTING...';
        }
      };
    } catch (e) {
      console.warn('EventSource unsupported or blocked:', e);
    }
  }

  handleLiveTick(payload) {
    if (payload.tokens_saved_lifetime) {
      this.state.overview = { ...this.state.overview, ...payload };
      this.renderOverview();
    }
  }

  // --- API Calls & Data Loaders ---
  async loadOverview() {
    try {
      const res = await fetch('/api/overview');
      if (res.ok) {
        const data = await res.json();
        this.state.overview = data;
        this.renderOverview();
      }
    } catch (e) {
      console.error('loadOverview failed:', e);
    }
  }

  renderOverview() {
    const o = this.state.overview;
    const fmt = n => Number(n).toLocaleString();

    document.getElementById('stat-tokens-lifetime').textContent = fmt(o.tokens_saved_lifetime || 0);
    document.getElementById('stat-tokens-today').textContent = `+${fmt(o.tokens_saved_today || 0)} today (7d: ${fmt(o.tokens_saved_7d || 0)})`;
    document.getElementById('stat-cost-saved').textContent = `$${Number(o.cost_saved_usd || 0).toFixed(2)}`;
    document.getElementById('hero-usd-val').textContent = `$${Number(o.cost_saved_usd || 0).toFixed(2)}`;
    document.getElementById('stat-compression-pct').textContent = `${Number(o.compression_pct || 0).toFixed(1)}%`;
    document.getElementById('stat-total-calls').textContent = `${fmt(o.total_calls || 0)} calls processed`;
    document.getElementById('stat-cache-warmth').textContent = `${Number(o.cache_warmth_pct || 0).toFixed(1)}%`;

    const proxyPill = document.getElementById('proxy-pill');
    const proxyText = document.getElementById('proxy-text');
    const sysBadge = document.getElementById('sys-proxy-badge');
    if (o.proxy_up) {
      if (proxyPill) proxyPill.className = 'status-pill online';
      if (proxyText) proxyText.textContent = 'PROXY :8787';
      if (sysBadge) { sysBadge.className = 'badge badge-green'; sysBadge.textContent = 'RUNNING'; }
    } else {
      if (proxyPill) proxyPill.className = 'status-pill offline';
      if (proxyText) proxyText.textContent = 'PROXY DOWN';
      if (sysBadge) { sysBadge.className = 'badge badge-red'; sysBadge.textContent = 'STOPPED'; }
    }
  }

  async loadWaterfall() {
    try {
      const res = await fetch('/api/waterfall');
      if (res.ok) {
        const data = await res.json();
        this.state.waterfall = data.items || [];
        this.renderWaterfall();
        if (data.layers) {
          this.renderLayers(data.layers);
        }
      }
    } catch (e) {
      console.error('loadWaterfall error:', e);
    }
  }

  renderLayers(layers) {
    if (layers.rtk) {
      document.getElementById('layer-rtk-share').textContent = `${layers.rtk.share}% Share`;
      document.getElementById('layer-rtk-saved').textContent = `Saved: ${Number(layers.rtk.saved).toLocaleString()} tokens`;
    }
    if (layers.headroom) {
      document.getElementById('layer-headroom-share').textContent = `${layers.headroom.share}% Share`;
      document.getElementById('layer-headroom-saved').textContent = `Saved: ${Number(layers.headroom.saved).toLocaleString()} tokens`;
    }
    if (layers.caveman) {
      document.getElementById('layer-caveman-share').textContent = `${layers.caveman.share}% Share`;
      document.getElementById('layer-caveman-saved').textContent = `Saved: ${Number(layers.caveman.saved).toLocaleString()} tokens`;
    }
    const setAttr = (id, key) => {
      const el = document.getElementById(id);
      if (el && layers[key]) el.textContent = Number(layers[key].saved || 0).toLocaleString();
    };
    setAttr('attr-mcp-pruner', 'mcp_pruner');
    setAttr('attr-ccr', 'ccr');
    setAttr('attr-cache-align', 'cache_align');
    setAttr('attr-context', 'context');
    setAttr('attr-economizer', 'economizer');
  }

  renderWaterfall() {
    const tbody = document.getElementById('waterfall-tbody');
    if (!tbody) return;
    tbody.innerHTML = '';

    this.state.waterfall.forEach(item => {
      const tr = document.createElement('tr');
      tr.innerHTML = `
        <td style="font-family: var(--font-mono); color: var(--text-muted);">${item.time}</td>
        <td><strong>${item.agent}</strong></td>
        <td style="font-family: var(--font-mono); font-size: 0.8rem; color: var(--text-secondary);">${item.endpoint}</td>
        <td style="font-family: var(--font-mono);">${Number(item.raw_tokens).toLocaleString()}</td>
        <td style="font-family: var(--font-mono); color: var(--accent-cyan);">${Number(item.compressed_tokens).toLocaleString()}</td>
        <td><span class="badge badge-green">${item.savings_pct.toFixed(1)}%</span></td>
        <td style="font-size: 0.75rem; color: var(--text-secondary);">${item.pipeline}</td>
        <td style="font-family: var(--font-mono); font-weight: 600; color: #34d399;">+$${item.saved_usd.toFixed(3)}</td>
      `;
      tbody.appendChild(tr);
    });
  }

  prependWaterfallItem(item) {
    this.state.waterfall.unshift(item);
    if (this.state.waterfall.length > 50) this.state.waterfall.pop();
    this.renderWaterfall();
  }

  refreshWaterfall() {
    this.loadWaterfall();
    this.showToast('Waterfall stream refreshed', 'success');
  }

  // --- Agents Fleet ---
  async loadAgents() {
    try {
      const res = await fetch('/api/agents');
      if (res.ok) {
        this.state.agents = await res.json();
        this.renderAgents();
      }
    } catch (e) {
      console.error('loadAgents error:', e);
    }
  }

  renderAgents() {
    const grid = document.getElementById('agent-fleet-grid');
    if (!grid) return;
    grid.innerHTML = '';

    this.state.agents.forEach(ag => {
      const inPath = ag.in_path !== false;
      const card = document.createElement('div');
      card.className = `agent-card ${ag.wired ? 'wired' : 'unwired'}${inPath ? '' : ' missing-in-path'}`;
      const pathHint = inPath ? '' : `<div style="font-size: 0.7rem; color: var(--accent-amber);" title="${ag.remediation_hint || ''}">PATH: missing (${ag.cli_bin || ag.id})</div>`;
      card.innerHTML = `
        <div class="agent-head">
          <div>
            <div class="agent-name">${ag.label}</div>
            <div class="agent-id">ID: ${ag.id}</div>
          </div>
          <span class="badge ${!inPath ? 'badge-gray' : (ag.installed ? 'badge-cyan' : 'badge-gray')}">
            ${!inPath ? 'NOT IN PATH' : (ag.installed ? (ag.source || 'INSTALLED') : 'NOT DETECTED')}
          </span>
        </div>
        <div class="agent-details">
          <div>Port: <strong style="color: ${ag.wired ? 'var(--accent-green)' : 'var(--text-muted)'};">${ag.port}</strong></div>
          <div>Provider: <strong style="color: var(--accent-cyan);">${ag.connected_provider || 'Bifrost'}</strong> (${ag.active_model || 'auto'})</div>
          <div>Latency: <span style="font-family: var(--font-mono); font-size: 0.75rem;">${ag.latency_breakdown_ms ? ag.latency_breakdown_ms.total_roundtrip_ms.toFixed(1) + 'ms (AST: ' + ag.latency_breakdown_ms.ast_compression_ms.toFixed(2) + 'ms)' : 'idle'}</span></div>
          <div>Savings: <span style="color: #34d399; font-weight: 600;">+${Number(ag.tokens_saved_ground_truth || 0).toLocaleString()} tok ($${(ag.cost_saved_usd || 0).toFixed(2)})</span></div>
          ${pathHint}
          <div style="font-family: var(--font-mono); font-size: 0.7rem; color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title="${ag.config_path}">
            Cfg: ${ag.config_path}
          </div>
        </div>
        <div class="agent-action">
          <div style="display: flex; gap: 0.4rem; align-items: center;">
            <span class="badge ${ag.wired ? 'badge-green' : 'badge-amber'}">${ag.wired ? 'WIRED' : 'UNWIRED'}</span>
            <span class="badge badge-cyan">${ag.paid_quota_status || '[BYOK]'}</span>
          </div>
          <button class="btn ${ag.wired ? 'btn-danger' : 'btn-success'}" onclick="app.toggleAgent('${ag.id}')">
            ${ag.wired ? 'Unwire' : 'Wire Agent'}
          </button>
        </div>
      `;
      grid.appendChild(card);
    });
  }

  async toggleAgent(agentId) {
    try {
      const res = await fetch('/api/agents/toggle', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ agent_id: agentId })
      });
      if (res.ok) {
        const result = await res.json();
        this.showToast(`Agent ${agentId} ${result.wired ? 'wired' : 'unwired'} successfully`, 'success');
        this.loadAgents();
      } else {
        this.showToast(`Failed to toggle agent ${agentId}`, 'error');
      }
    } catch (e) {
      this.showToast(`Error: ${e.message}`, 'error');
    }
  }

  async wireAllAgents() {
    for (const ag of this.state.agents) {
      if (ag.installed && !ag.wired) {
        await this.toggleAgent(ag.id);
      }
    }
    this.showToast('All installed agents wired', 'success');
  }

  async unwireAllAgents() {
    for (const ag of this.state.agents) {
      if (ag.wired) {
        await this.toggleAgent(ag.id);
      }
    }
    this.showToast('All agents unwired', 'success');
  }

  // --- Memory Decision DAG ---
  async loadMemory(query = '') {
    try {
      const subSel = document.getElementById('memory-subproject-filter');
      const sub = subSel ? subSel.value : 'all';
      const params = new URLSearchParams();
      if (query) params.set('q', query);
      if (sub && sub !== 'all') params.set('subproject', sub);
      const url = params.toString() ? `/api/memory?${params.toString()}` : '/api/memory';
      const res = await fetch(url);
      if (res.ok) {
        this.state.memory = await res.json();
        if (subSel && Array.isArray(this.state.memory.subprojects)) {
          const cur = subSel.value;
          subSel.innerHTML = '<option value="all">All Subprojects</option>' +
            this.state.memory.subprojects.map(s => `<option value="${s}">${s}</option>`).join('');
          if (cur) subSel.value = cur;
        }
        this.renderMemoryDAG();
        this.renderHeatmap();
      }
    } catch (e) {
      console.error('loadMemory error:', e);
    }
  }

  searchMemory(q) {
    clearTimeout(this._searchTimer);
    this._searchTimer = setTimeout(() => {
      this.loadMemory(q);
    }, 250);
  }

  renderMemoryDAG() {
    const svg = document.getElementById('dag-svg');
    if (!svg) return;
    svg.innerHTML = '';

    const nodes = this.state.memory.dag_nodes || [];
    const links = this.state.memory.dag_links || [];

    // SVG definitions for arrow markers
    const defs = document.createElementNS('http://www.w3.org/2000/svg', 'defs');
    defs.innerHTML = `
      <marker id="arrow" viewBox="0 0 10 10" refX="22" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
        <path d="M 0 0 L 10 5 L 0 10 z" fill="#06b6d4" />
      </marker>
    `;
    svg.appendChild(defs);

    // Draw links
    links.forEach(link => {
      const source = nodes.find(n => n.id === link.source);
      const target = nodes.find(n => n.id === link.target);
      if (source && target) {
        const line = document.createElementNS('http://www.w3.org/2000/svg', 'line');
        line.setAttribute('x1', source.x);
        line.setAttribute('y1', source.y);
        line.setAttribute('x2', target.x);
        line.setAttribute('y2', target.y);
        line.setAttribute('class', 'dag-link');
        line.setAttribute('marker-end', 'url(#arrow)');
        svg.appendChild(line);
      }
    });

    // Draw nodes
    nodes.forEach(node => {
      const g = document.createElementNS('http://www.w3.org/2000/svg', 'g');
      g.setAttribute('class', 'dag-node');
      g.setAttribute('transform', `translate(${node.x}, ${node.y})`);

      const circle = document.createElementNS('http://www.w3.org/2000/svg', 'circle');
      circle.setAttribute('r', '18');
      circle.setAttribute('fill', node.type === 'decision' ? '#06b6d4' : (node.type === 'fix' ? '#10b981' : '#f59e0b'));
      circle.setAttribute('stroke', '#0d1322');
      circle.setAttribute('stroke-width', '3');
      g.appendChild(circle);

      const idText = document.createElementNS('http://www.w3.org/2000/svg', 'text');
      idText.setAttribute('text-anchor', 'middle');
      idText.setAttribute('dy', '4');
      idText.setAttribute('fill', '#090d16');
      idText.setAttribute('font-size', '10');
      idText.setAttribute('font-weight', 'bold');
      idText.textContent = node.id.slice(0, 4);
      g.appendChild(idText);

      const label = document.createElementNS('http://www.w3.org/2000/svg', 'text');
      label.setAttribute('x', '26');
      label.setAttribute('y', '4');
      label.setAttribute('fill', '#f8fafc');
      label.setAttribute('font-size', '12');
      label.setAttribute('font-family', 'var(--font-sans)');
      label.textContent = node.summary.length > 40 ? node.summary.slice(0, 40) + '...' : node.summary;
      g.appendChild(label);

      g.addEventListener('click', () => {
        this.showToast(`[${node.type.toUpperCase()}] ${node.summary} (${node.location})`, 'info');
      });

      svg.appendChild(g);
    });
  }

  renderHeatmap() {
    const grid = document.getElementById('heatmap-grid');
    if (!grid) return;
    grid.innerHTML = '';

    const items = this.state.memory.heatmap || [];
    if (items.length === 0) {
      grid.innerHTML = '<div style="color: var(--text-muted); font-size: 0.85rem;">No projectmem heatmap events recorded yet.</div>';
      return;
    }
    items.forEach(h => {
      const cell = document.createElement('div');
      cell.className = `heatmap-cell ${h.level}`;
      const cellId = h.cell_id || h.component;
      cell.onclick = () => this.openHeatmapDrilldown(cellId);
      cell.innerHTML = `
        <div style="font-weight: 700; font-size: 0.85rem; overflow: hidden; text-overflow: ellipsis;">${h.component}</div>
        <div style="font-size: 0.75rem; color: var(--text-muted); margin-top: 0.25rem;">
          ${h.issues} open / ${h.fixes} fixes
        </div>
      `;
      grid.appendChild(cell);
    });
  }

  async openHeatmapDrilldown(cellId) {
    const modal = document.getElementById('heatmap-drilldown-modal');
    const title = document.getElementById('heatmap-modal-title');
    const body = document.getElementById('heatmap-modal-body');
    if (!modal || !title || !body) return;
    title.textContent = `Heatmap Drilldown: ${cellId}`;
    body.textContent = 'Loading lineage...';
    modal.classList.add('open');
    try {
      const res = await fetch(`/api/memory/heatmap/${encodeURIComponent(cellId)}`);
      if (res.ok) {
        const d = await res.json();
        const evs = (d.events || []).map(ev => `
          <div style="padding: 0.5rem; border-bottom: 1px solid var(--border-color);">
            <span class="badge badge-cyan">${ev.type}</span>
            <strong style="margin-left: 0.4rem;">${ev.summary}</strong>
            <div style="font-size: 0.72rem; color: var(--text-muted); margin-top: 0.2rem;">${ev.timestamp || ''} ${ev.location || ''}</div>
          </div>
        `).join('') || '<div style="color: var(--text-muted);">No events recorded for this file.</div>';
        body.innerHTML = `
          <div style="margin-bottom: 0.75rem; font-family: var(--font-mono);">
            Failed Attempts: ${d.failed_attempts || 0} | Open Issues: ${d.open_issues || 0} | Resolved: ${d.resolved_issues || 0} | Decisions: ${d.decisions || 0}
          </div>
          ${evs}
        `;
      }
    } catch (e) {
      body.textContent = `Error loading drilldown: ${e.message}`;
    }
  }

  closeHeatmapModal() {
    const modal = document.getElementById('heatmap-drilldown-modal');
    if (modal) modal.classList.remove('open');
  }

  // --- CodeGraph Explorer ---
  async loadCodeGraph() {
    try {
      const res = await fetch('/api/codegraph');
      if (res.ok) {
        this.state.codegraph = await res.json();
        const badge = document.getElementById('cg-langs-badge');
        if (badge && this.state.codegraph.supported_languages_count) {
          badge.textContent = `${this.state.codegraph.supported_languages_count} Languages`;
        }
        const bar = document.getElementById('cg-stats-bar');
        if (bar) {
          bar.textContent = `Symbols: ${this.state.codegraph.total_symbols || 0} | Files: ${this.state.codegraph.total_files || 0} | Edges: ${this.state.codegraph.total_edges || 0}`;
        }
        this.renderCodeGraphSymbols();
      }
    } catch (e) {
      console.error('loadCodeGraph error:', e);
    }
  }

  async purgeIgnoredCodeGraph() {
    try {
      const res = await fetch('/api/codegraph/purge-ignored', { method: 'POST' });
      if (res.ok) {
        const d = await res.json();
        this.showToast(`Purged ${d.purged_symbols} symbols & ${d.purged_context_sources} context sources`, 'success');
        this.loadCodeGraph();
      }
    } catch (e) {
      this.showToast(`Purge error: ${e.message}`, 'error');
    }
  }

  renderCodeGraphSymbols() {
    const tbody = document.getElementById('codegraph-symbols-tbody');
    if (!tbody) return;
    tbody.innerHTML = '';

    const syms = this.state.codegraph.symbols || [];
    syms.forEach(sym => {
      const tr = document.createElement('tr');
      tr.innerHTML = `
        <td style="font-family: var(--font-mono); font-weight: 600; color: var(--accent-cyan);">${sym.name}</td>
        <td><span class="badge badge-purple">${sym.kind}</span></td>
        <td style="font-size: 0.75rem; color: var(--text-muted);">${sym.file}:${sym.line}</td>
        <td>
          <button class="btn btn-primary" style="padding: 2px 8px; font-size: 0.7rem;" onclick="app.simulateBlastRadius('${sym.id}')">
            Simulate
          </button>
        </td>
      `;
      tbody.appendChild(tr);
    });
  }

  updateBlastDepth(val) {
    this.state.codegraph.blast_depth = parseInt(val, 10);
    document.getElementById('blast-depth-val').textContent = val;
    if (this.state.codegraph.selected_symbol) {
      this.simulateBlastRadius(this.state.codegraph.selected_symbol);
    }
  }

  async simulateBlastRadius(symId) {
    this.state.codegraph.selected_symbol = symId;
    const depth = this.state.codegraph.blast_depth;
    try {
      const res = await fetch(`/api/codegraph/blast?symbol=${encodeURIComponent(symId)}&depth=${depth}`);
      if (res.ok) {
        const report = await res.json();
        this.renderBlastReport(report);
      }
    } catch (e) {
      console.error('simulateBlastRadius error:', e);
    }
  }

  renderBlastReport(report) {
    const container = document.getElementById('blast-radius-details');
    if (!container) return;

    container.innerHTML = `
      <div style="display: flex; justify-content: space-between; align-items: center; margin-bottom: 0.75rem;">
        <div>
          <span style="font-size: 0.75rem; text-transform: uppercase; color: var(--text-muted);">Focal Symbol:</span>
          <strong style="color: var(--accent-cyan); font-family: var(--font-mono); font-size: 1.1rem; margin-left: 0.5rem;">${report.focal_name}</strong>
        </div>
        <span class="badge badge-amber">Impacted Files: ${report.affected_files ? report.affected_files.length : 0}</span>
      </div>

      <div style="font-size: 0.8rem; color: var(--text-secondary); margin-bottom: 0.75rem;">
        Defined in: <code>${report.focal_file}</code> (Depth ${report.depth})
      </div>

      <div style="display: grid; grid-template-columns: 1fr 1fr; gap: 1rem; margin-bottom: 1rem;">
        <div style="background: #090d16; padding: 0.75rem; border-radius: 4px; border: 1px solid var(--border-color);">
          <div style="font-size: 0.75rem; font-weight: 600; color: var(--accent-green); margin-bottom: 0.35rem;">
            Upstream Callers (${report.upstream_callers ? report.upstream_callers.length : 0})
          </div>
          <ul style="list-style: none; font-size: 0.75rem; font-family: var(--font-mono);">
            ${(report.upstream_callers || []).map(c => `<li>- ${c.name} (${c.file})</li>`).join('') || '<li style="color: var(--text-muted);">None</li>'}
          </ul>
        </div>

        <div style="background: #090d16; padding: 0.75rem; border-radius: 4px; border: 1px solid var(--border-color);">
          <div style="font-size: 0.75rem; font-weight: 600; color: var(--accent-purple); margin-bottom: 0.35rem;">
            Downstream Callees (${report.downstream_callees ? report.downstream_callees.length : 0})
          </div>
          <ul style="list-style: none; font-size: 0.75rem; font-family: var(--font-mono);">
            ${(report.downstream_callees || []).map(c => `<li>- ${c.name} (${c.file})</li>`).join('') || '<li style="color: var(--text-muted);">None</li>'}
          </ul>
        </div>
      </div>

      <div style="font-size: 0.8rem; font-weight: 600; margin-bottom: 0.25rem;">Affected Test Suites:</div>
      <div style="display: flex; flex-wrap: wrap; gap: 0.4rem;">
        ${(report.affected_tests || ['crates/toksi/src/tests.rs']).map(t => `<span class="badge badge-red">${t}</span>`).join('')}
      </div>
    `;
  }

  // --- Context-Mode Sandbox Inspector ---
  applySandboxPreset(presetName) {
    const rawInput = document.getElementById('raw-output-input');
    if (rawInput && this.presets[presetName]) {
      rawInput.value = this.presets[presetName];
      this.runSandboxFilter();
    }
  }

  async runSandboxFilter() {
    const rawText = document.getElementById('raw-output-input').value;
    try {
      const res = await fetch('/api/contextmode/filter', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          raw_output: rawText,
          cmd: 'test-filter',
          max_lines: 50,
          max_bytes: 32768,
        })
      });

      if (res.ok) {
        const result = await res.json();
        document.getElementById('filtered-output-display').textContent = result.filtered;
        document.getElementById('raw-meta').textContent = `${result.raw_lines} lines (${result.raw_bytes} B)`;
        document.getElementById('filtered-meta').textContent = `${result.filtered_lines} lines (${result.filtered_bytes} B)`;
        document.getElementById('filter-savings-val').textContent = `${result.savings_pct.toFixed(1)}%`;
      }
    } catch (e) {
      console.error('runSandboxFilter error:', e);
    }
  }

  // --- System Controls & BYOK ---
  async systemProxyRestart() {
    try {
      const res = await fetch('/api/system/proxy-restart', { method: 'POST' });
      if (res.ok) {
        this.showToast('Headroom proxy restarted successfully', 'success');
        this.loadOverview();
      }
    } catch (e) {
      this.showToast('Proxy restart failed', 'error');
    }
  }

  async systemProxyStop() {
    try {
      const res = await fetch('/api/system/proxy-stop', { method: 'POST' });
      if (res.ok) {
        this.showToast('Headroom proxy stopped', 'success');
        this.loadOverview();
      }
    } catch (e) {
      this.showToast('Proxy stop failed', 'error');
    }
  }

  async systemCacheVacuum() {
    try {
      const res = await fetch('/api/system/cache-vacuum', { method: 'POST' });
      if (res.ok) {
        const result = await res.json();
        document.getElementById('vacuum-result').textContent = `Vacuum complete: ${result.message} (freed ${result.freed_kb} KB)`;
        this.showToast('Cache vacuum complete', 'success');
      }
    } catch (e) {
      this.showToast('Vacuum failed', 'error');
    }
  }

  async loadByokRoutes() {
    try {
      const res = await fetch('/api/system/byok');
      if (res.ok) {
        this.state.byok_routes = await res.json();
        this.renderByokRoutes();
      }
    } catch (e) {
      console.error('loadByokRoutes error:', e);
    }
  }

  renderByokRoutes() {
    const tbody = document.getElementById('byok-routes-tbody');
    if (!tbody) return;
    tbody.innerHTML = '';

    (this.state.byok_routes || []).forEach(r => {
      const tr = document.createElement('tr');
      tr.innerHTML = `
        <td style="font-family: var(--font-mono); font-weight: 600; color: var(--accent-cyan);">${r.id}</td>
        <td><span class="badge badge-purple">${r.protocol}</span></td>
        <td style="font-family: var(--font-mono); font-size: 0.8rem;">${r.upstream}</td>
        <td style="font-family: var(--font-mono); color: var(--text-muted);">${r.token.slice(0, 8)}...</td>
        <td>
          <button class="btn btn-danger" style="padding: 2px 8px; font-size: 0.7rem;" onclick="app.deleteByokRoute('${r.id}')">
            Remove
          </button>
        </td>
      `;
      tbody.appendChild(tr);
    });
  }

  async addByokRoute() {
    const id = document.getElementById('byok-new-id').value.trim();
    const protocol = document.getElementById('byok-new-proto').value;
    const upstream = document.getElementById('byok-new-upstream').value.trim();

    if (!id || !upstream) {
      this.showToast('Please enter Route ID and Upstream URL', 'error');
      return;
    }

    try {
      const res = await fetch('/api/system/byok-switch', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id, protocol, upstream })
      });
      if (res.ok) {
        this.showToast(`BYOK route ${id} activated`, 'success');
        document.getElementById('byok-new-id').value = '';
        document.getElementById('byok-new-upstream').value = '';
        this.loadByokRoutes();
      } else {
        this.showToast('Failed to add BYOK route', 'error');
      }
    } catch (e) {
      this.showToast(`Error: ${e.message}`, 'error');
    }
  }

  async deleteByokRoute(routeId) {
    try {
      const res = await fetch(`/api/system/byok?id=${encodeURIComponent(routeId)}`, { method: 'DELETE' });
      if (res.ok) {
        this.showToast(`Route ${routeId} removed`, 'success');
        this.loadByokRoutes();
      }
    } catch (e) {
      this.showToast('Failed to delete route', 'error');
    }
  }

  // --- AI Gateway & Quotas ---
  async loadGatewayControls() {
    await Promise.all([
      this.loadQuotaGauges(),
      this.loadComplexityTiers(),
      this.loadProviderControls(),
      this.loadByokProfiles(),
      this.loadGatewayBypass()
    ]);
  }

  async loadQuotaGauges() {
    try {
      const res = await fetch('/api/quotas');
      if (res.ok) {
        const quotas = await res.json();
        this.renderQuotaGauges(quotas);
      }
    } catch (e) {
      console.error('loadQuotaGauges error:', e);
    }
  }

  renderQuotaGauges(quotas) {
    const container = document.getElementById('quota-gauges-container');
    if (!container) return;
    container.innerHTML = '';

    quotas.forEach(q => {
      const reqPct = Math.round((q.remaining_requests / Math.max(q.limit_requests, 1)) * 100);
      const tokPct = Math.round((q.remaining_tokens / Math.max(q.limit_tokens, 1)) * 100);

      const card = document.createElement('div');
      card.style.background = '#0f172a';
      card.style.padding = '1rem';
      card.style.borderRadius = '8px';
      card.style.border = '1px solid var(--border-color)';
      card.innerHTML = `
        <div style="display: flex; justify-content: space-between; align-items: center; margin-bottom: 0.5rem;">
          <strong style="color: var(--text-primary); font-size: 1rem;">${q.provider}</strong>
          <span class="badge badge-green">${q.tier_badge || '[OPEN]'}</span>
        </div>
        <div style="font-size: 0.8rem; color: var(--text-secondary); margin-bottom: 0.5rem;">
          Req Remaining: <strong style="color: var(--accent-cyan);">${Number(q.remaining_requests).toLocaleString()}</strong> / ${Number(q.limit_requests).toLocaleString()} (${reqPct}%)
          <div style="width: 100%; height: 6px; background: #1e293b; border-radius: 3px; overflow: hidden; margin-top: 0.25rem;">
            <div style="width: ${reqPct}%; height: 100%; background: ${reqPct > 20 ? 'var(--accent-cyan)' : 'var(--accent-amber)'};"></div>
          </div>
        </div>
        <div style="font-size: 0.8rem; color: var(--text-secondary); margin-bottom: 0.5rem;">
          Token Headroom: <strong style="color: #34d399;">${Number(q.remaining_tokens).toLocaleString()}</strong> / ${Number(q.limit_tokens).toLocaleString()} (${tokPct}%)
          <div style="width: 100%; height: 6px; background: #1e293b; border-radius: 3px; overflow: hidden; margin-top: 0.25rem;">
            <div style="width: ${tokPct}%; height: 100%; background: ${tokPct > 20 ? '#34d399' : 'var(--accent-red)'};"></div>
          </div>
        </div>
        <div style="font-size: 0.75rem; color: var(--text-muted); display: flex; justify-content: space-between;">
          <span>Window Reset: ${q.reset_tokens_secs}s</span>
          <span style="color: var(--accent-green);">Status: Operational</span>
        </div>
      `;
      container.appendChild(card);
    });
  }

  async loadComplexityTiers() {
    try {
      const res = await fetch('/api/complexity');
      if (res.ok) {
        const c = await res.json();
        const algo = document.getElementById('lb-algorithm-select');
        const s = document.getElementById('tier-simple-model');
        const m = document.getElementById('tier-medium-model');
        const comp = document.getElementById('tier-complex-model');
        if (algo) algo.value = c.active_algorithm || 'RoundRobin';
        if (s) s.value = c.simple_model || 'gemini-2.0-flash';
        if (m) m.value = c.medium_model || 'claude-3-5-haiku';
        if (comp) comp.value = c.complex_model || 'claude-3-7-sonnet';
      }
    } catch (e) {
      console.error('loadComplexityTiers error:', e);
    }
  }

  async updateComplexityTiers() {
    const active_algorithm = document.getElementById('lb-algorithm-select').value;
    const simple_model = document.getElementById('tier-simple-model').value.trim();
    const medium_model = document.getElementById('tier-medium-model').value.trim();
    const complex_model = document.getElementById('tier-complex-model').value.trim();

    try {
      const res = await fetch('/api/complexity/update', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ active_algorithm, simple_model, medium_model, complex_model })
      });
      if (res.ok) {
        this.showToast('Complexity router settings updated', 'success');
      } else {
        this.showToast('Failed updating complexity tiers', 'error');
      }
    } catch (e) {
      this.showToast(`Error: ${e.message}`, 'error');
    }
  }

  async loadProviderControls() {
    try {
      const res = await fetch('/api/providers');
      if (res.ok) {
        const provs = await res.json();
        const tbody = document.getElementById('providers-controls-tbody');
        if (!tbody) return;
        tbody.innerHTML = '';

        provs.forEach(p => {
          const tr = document.createElement('tr');
          tr.innerHTML = `
            <td><strong>${p.name}</strong> <span style="font-size: 0.75rem; color: var(--text-muted);">(${p.id})</span></td>
            <td><span class="badge badge-cyan">${p.category}</span></td>
            <td><span class="badge ${p.enabled ? 'badge-green' : 'badge-gray'}">${p.enabled ? 'ACTIVE' : 'DISABLED'}</span></td>
            <td><input type="number" min="1" max="500" value="${p.weight}" style="width: 60px;" class="input-text" onchange="app.updateProviderWeight('${p.id}', this.value)"></td>
            <td><input type="number" min="1" max="10" value="${p.priority}" style="width: 50px;" class="input-text" onchange="app.updateProviderPriority('${p.id}', this.value)"></td>
            <td style="font-family: var(--font-mono); font-size: 0.8rem;">${p.avg_latency_ms.toFixed(0)} ms</td>
            <td style="font-family: var(--font-mono); font-size: 0.8rem; color: #34d399;">$${p.cost_per_mtoken.toFixed(2)}</td>
            <td>
              <button class="btn ${p.enabled ? 'btn-danger' : 'btn-success'}" style="padding: 0.25rem 0.6rem; font-size: 0.75rem;" onclick="app.toggleProvider('${p.id}', ${!p.enabled})">
                ${p.enabled ? 'Disable' : 'Enable'}
              </button>
            </td>
          `;
          tbody.appendChild(tr);
        });
      }
    } catch (e) {
      console.error('loadProviderControls error:', e);
    }
  }

  async toggleProvider(providerId, enabled) {
    try {
      const res = await fetch('/api/providers/update', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: providerId, enabled })
      });
      if (res.ok) {
        this.showToast(`Provider ${providerId} ${enabled ? 'enabled' : 'disabled'}`, 'success');
        this.loadProviderControls();
      }
    } catch (e) {
      this.showToast(`Error: ${e.message}`, 'error');
    }
  }

  async updateProviderWeight(providerId, weight) {
    try {
      const w = parseInt(weight, 10);
      await fetch('/api/providers/update', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: providerId, weight: w })
      });
      this.showToast(`Updated weight for ${providerId}`, 'success');
    } catch (e) {
      this.showToast('Failed to update weight', 'error');
    }
  }

  async updateProviderPriority(providerId, priority) {
    try {
      const p = parseInt(priority, 10);
      await fetch('/api/providers/update', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: providerId, priority: p })
      });
      this.showToast(`Updated priority for ${providerId}`, 'success');
    } catch (e) {
      this.showToast('Failed to update priority', 'error');
    }
  }

  // --- OS Keyring & Database Management ---
  async loadKeyringAndDb() {
    await Promise.all([
      this.loadKeyringStatus(),
      this.loadDbStatus()
    ]);
  }

  async loadKeyringStatus() {
    try {
      const res = await fetch('/api/keyring/status');
      if (res.ok) {
        const data = await res.json();
        const badge = document.getElementById('keyring-backend-badge');
        if (badge) badge.textContent = data.backend || 'OS KEYRING';

        const tbody = document.getElementById('keyring-status-tbody');
        if (!tbody) return;
        tbody.innerHTML = '';

        (data.credentials || []).forEach(c => {
          const tr = document.createElement('tr');
          tr.innerHTML = `
            <td><strong>${c.agent}</strong></td>
            <td style="font-family: var(--font-mono); font-size: 0.8rem; color: var(--text-secondary);">${c.service}</td>
            <td style="font-family: var(--font-mono); font-size: 0.8rem;">${c.account}</td>
            <td><span class="badge ${c.has_credential ? 'badge-green' : 'badge-gray'}">${c.has_credential ? 'STORED' : 'EMPTY'}</span></td>
            <td style="font-family: var(--font-mono); font-size: 0.8rem; color: var(--text-muted);">${c.token_preview || 'None'}</td>
          `;
          tbody.appendChild(tr);
        });
      }
    } catch (e) {
      console.error('loadKeyringStatus error:', e);
    }
  }

  async loadDbStatus() {
    try {
      const res = await fetch('/api/db/status');
      if (res.ok) {
        const stats = await res.json();
        const container = document.getElementById('db-stats-container');
        if (!container) return;
        if (stats.error) {
          container.textContent = `Status: ${stats.error}`;
          return;
        }
        container.innerHTML = `
          <div>DB Path: <strong>${stats.db_path || 'Default'}</strong></div>
          <div>Size: <strong>${((stats.file_size_bytes || 0) / 1024).toFixed(2)} KB</strong></div>
          <div>Entities: Providers: ${stats.providers_count || 0} | Keys: ${stats.keys_count || 0} | Models: ${stats.models_count || 0} | BYOK: ${stats.routes_count || 0}</div>
        `;
      }
    } catch (e) {
      console.error('loadDbStatus error:', e);
    }
  }

  async dbBackup() {
    try {
      const res = await fetch('/api/db/backup', { method: 'POST' });
      if (res.ok) {
        const data = await res.json();
        const resDiv = document.getElementById('db-action-result');
        if (resDiv) resDiv.textContent = `[DONE] Backup created at: ${data.backup_path}`;
        this.showToast('SQLite backup completed', 'success');
      }
    } catch (e) {
      this.showToast(`Backup error: ${e.message}`, 'error');
    }
  }

  async dbExport() {
    try {
      const res = await fetch('/api/db/export');
      if (res.ok) {
        const data = await res.json();
        const blob = new Blob([JSON.stringify(data.data, null, 2)], { type: 'application/json' });
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = `toksi_config_export_${Date.now()}.json`;
        a.click();
        URL.revokeObjectURL(url);
        this.showToast('Config exported to JSON', 'success');
      }
    } catch (e) {
      this.showToast(`Export error: ${e.message}`, 'error');
    }
  }

  dbImportPrompt() {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = '.json';
    input.onchange = async (e) => {
      const file = e.target.files[0];
      if (!file) return;
      const reader = new FileReader();
      reader.onload = async (evt) => {
        try {
          const parsed = JSON.parse(evt.target.result);
          const res = await fetch('/api/db/import', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ data: parsed, overwrite: true })
          });
          if (res.ok) {
            this.showToast('Database imported successfully', 'success');
            this.loadDbStatus();
          } else {
            this.showToast('Import failed', 'error');
          }
        } catch (err) {
          this.showToast('Invalid JSON file', 'error');
        }
      };
      reader.readAsText(file);
    };
    input.click();
  }

  async loadWarRoom() {
    try {
      const res = await fetch('/api/warroom');
      if (!res.ok) return;
      const w = await res.json();
      const setText = (id, v) => { const el = document.getElementById(id); if (el) el.textContent = v; };
      setText('warroom-429-count', w.rate_limits_429_count ?? 0);
      setText('warroom-outage-count', `${w.outages?.active_outages ?? 0} Active`);
      setText('warroom-failover-count', (w.rate_limits_429_count || 0) > 0 ? 'Cascade Active' : 'Standby');
      if (w.reconnect_watchdog) {
        setText('warroom-watchdog-badge', `ArcSwap Watchdog: ${w.reconnect_watchdog.status || 'Healthy'}`);
        setText('warroom-watchdog-log', w.reconnect_watchdog.last_reason || '');
      }
      if (w.context_watchdog) {
        setText('context-used-pct', `${w.context_watchdog.utilization_pct}% (${Number(w.context_watchdog.tokens_used).toLocaleString()} / ${Number(w.context_watchdog.max_tokens).toLocaleString()} tokens)`);
        const bar = document.getElementById('context-bar');
        if (bar) bar.style.width = `${w.context_watchdog.utilization_pct}%`;
      }
      const tbody = document.getElementById('warroom-ratelimit-tbody');
      if (tbody) {
        const rows = w.rate_limits_429 || [];
        tbody.innerHTML = rows.length === 0
          ? '<tr><td colspan="4" style="color: var(--text-muted);">No configured BYOK rate-limit events at rest.</td></tr>'
          : rows.map(r => `<tr><td>${r.provider}</td><td><span class="badge badge-cyan">${r.status}</span></td><td>${r.backoff_sec}s</td><td>${r.action}</td></tr>`).join('');
      }
    } catch (e) {
      console.error('loadWarRoom error:', e);
    }
  }

  async searchSandboxFts() {
    const q = (document.getElementById('sandbox-fts-query')?.value || '').trim();
    const out = document.getElementById('sandbox-fts-results');
    if (!out) return;
    if (!q) { out.textContent = 'Enter a query to test FTS5 search.'; return; }
    try {
      const res = await fetch(`/api/contextmode/search?q=${encodeURIComponent(q)}`);
      if (res.ok) {
        const d = await res.json();
        out.innerHTML = (d.results || []).map(r => `<div><strong>${r.title}</strong> (${r.source}): ${r.snippet}</div>`).join('') || 'No FTS5 matches.';
      }
    } catch (e) {
      out.textContent = `Search error: ${e.message}`;
    }
  }

  async loadSystemConfig() {
    try {
      const res = await fetch('/api/system/config');
      if (res.ok) {
        const d = await res.json();
        const ed = document.getElementById('system-config-editor');
        if (ed) ed.value = d.content || '';
      }
    } catch (e) {
      console.error('loadSystemConfig error:', e);
    }
  }

  async saveSystemConfig() {
    const ed = document.getElementById('system-config-editor');
    if (!ed) return;
    try {
      const res = await fetch('/api/system/config', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ content: ed.value })
      });
      const d = await res.json();
      if (res.ok && d.success) this.showToast('Saved ~/.toksi/config.toml', 'success');
      else this.showToast(d.error || 'Failed saving config.toml', 'error');
    } catch (e) {
      this.showToast(`Save error: ${e.message}`, 'error');
    }
  }

  async installAgentComponents() {
    const agentId = (document.getElementById('install-agent-id')?.value || '').trim();
    const scope = document.getElementById('install-agent-scope')?.value || 'user';
    const comps = Array.from(document.querySelectorAll('.comp-chk:checked')).map(c => c.value);
    if (!agentId) { this.showToast('Enter an Agent ID', 'error'); return; }
    try {
      const res = await fetch('/api/system/agent-install', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ agent_id: agentId, scope, components: comps })
      });
      const d = await res.json();
      if (res.ok && d.success) this.showToast(`Installed ${comps.join(',')} for ${agentId} (${scope})`, 'success');
      else this.showToast(d.error || 'Install failed', 'error');
    } catch (e) {
      this.showToast(`Install error: ${e.message}`, 'error');
    }
  }

  async loadByokProfiles() {
    try {
      const res = await fetch('/api/byok/profiles');
      if (!res.ok) return;
      const list = await res.json();
      const tbody = document.getElementById('byok-profiles-tbody');
      if (!tbody) return;
      tbody.innerHTML = list.map(p => `
        <tr>
          <td style="font-family: var(--font-mono);">${p.id}</td>
          <td>${p.provider_id}</td>
          <td>${p.model_id}</td>
          <td><span class="badge badge-cyan">${p.thinking_effort}</span></td>
          <td style="font-family: var(--font-mono); font-size: 0.75rem;">${p.base_url || 'default'}</td>
          <td>${p.priority}</td>
          <td>${p.weight}</td>
          <td><button class="btn btn-danger" onclick="app.deleteByokProfile('${p.id}')">Delete</button></td>
        </tr>
      `).join('') || '<tr><td colspan="8" style="color: var(--text-muted);">No &lt;byok, model, effort&gt; profiles configured yet.</td></tr>';
    } catch (e) {
      console.error('loadByokProfiles error:', e);
    }
  }

  async saveByokProfile() {
    const provider_id = (document.getElementById('prof-provider')?.value || '').trim();
    const instance_label = (document.getElementById('prof-label')?.value || 'default').trim();
    const model_id = (document.getElementById('prof-model')?.value || '').trim();
    const thinking_effort = document.getElementById('prof-effort')?.value || 'medium';
    const base_url = (document.getElementById('prof-base-url')?.value || '').trim();
    if (!provider_id || !model_id) { this.showToast('Provider and Model are required', 'error'); return; }
    try {
      const res = await fetch('/api/byok/profiles', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ provider_id, instance_label, model_id, thinking_effort, base_url })
      });
      if (res.ok) {
        this.showToast(`Saved profile ${provider_id}:${instance_label}`, 'success');
        this.loadByokProfiles();
      }
    } catch (e) {
      this.showToast(`Profile save error: ${e.message}`, 'error');
    }
  }

  async refreshModelsFromBaseUrl() {
    const base_url = (document.getElementById('prof-base-url')?.value || '').trim();
    if (!base_url) { this.showToast('Enter a custom base_url first', 'error'); return; }
    try {
      const res = await fetch('/api/byok/models-refresh', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ base_url })
      });
      const d = await res.json();
      if (res.ok && d.success) this.showToast(`Fetched ${(d.models || []).length} models from ${d.url}`, 'success');
      else this.showToast(d.error || 'Model refresh failed', 'error');
    } catch (e) {
      this.showToast(`Refresh error: ${e.message}`, 'error');
    }
  }

  async loadGatewayBypass() {
    try {
      const res = await fetch('/api/gateway/bypass');
      if (res.ok) {
        const d = await res.json();
        const b = document.getElementById('gateway-bypass-badge');
        if (b) b.textContent = `Headroom: ${d.status} (Bypass: ${d.bypass_count || 0})`;
      }
    } catch (e) {
      console.error('loadGatewayBypass error:', e);
    }
  }

  async dbRepairLegacy() {
    try {
      const res = await fetch('/api/db/repair-legacy', { method: 'POST' });
      if (res.ok) {
        const d = await res.json();
        this.showToast(`Repaired ${d.merged_toksi_dirs} nested .toksi & ${d.merged_agent_dirs} agent dirs`, 'success');
        this.loadDbStatus();
      }
    } catch (e) {
      this.showToast(`Repair error: ${e.message}`, 'error');
    }
  }

  async loadCodeGraphPreview() {
    const mode = document.getElementById('cg-preview-mode')?.value || 'ast-grep';
    const pattern = (document.getElementById('cg-preview-pattern')?.value || '').trim();
    const out = document.getElementById('cg-preview-output');
    if (!out) return;
    try {
      const res = await fetch(`/api/codegraph/preview?mode=${encodeURIComponent(mode)}&pattern=${encodeURIComponent(pattern)}`);
      if (res.ok) {
        out.textContent = JSON.stringify(await res.json(), null, 2);
      }
    } catch (e) {
      out.textContent = `Preview error: ${e.message}`;
    }
  }

  async searchAdvisory() {
    const q = (document.getElementById('advisory-search-input')?.value || '').trim();
    const out = document.getElementById('advisory-scan-output');
    if (!out) return;
    try {
      const res = await fetch(`/api/security/advisory?q=${encodeURIComponent(q)}`);
      if (res.ok) {
        out.textContent = JSON.stringify(await res.json(), null, 2);
      }
    } catch (e) {
      out.textContent = `Advisory error: ${e.message}`;
    }
  }

  async runSecurityScan() {
    const out = document.getElementById('advisory-scan-output');
    if (!out) return;
    try {
      const res = await fetch('/api/security/scan', { method: 'POST', body: '{}' });
      if (res.ok) {
        out.textContent = JSON.stringify(await res.json(), null, 2);
      }
    } catch (e) {
      out.textContent = `Scan error: ${e.message}`;
    }
  }

  async loadSandboxSecurity() {
    try {
      const [sbRes, ctxRes, audRes] = await Promise.all([
        fetch('/api/security/sandbox'),
        fetch('/api/contextmode/telemetry'),
        fetch('/api/security/audit-evidence'),
      ]);
      const sbEl = document.getElementById('sandbox-backend-info');
      const gdEl = document.getElementById('sandbox-guard-info');
      const adrEl = document.getElementById('sandbox-adr-events');
      if (ctxRes.ok && sbRes.ok && sbEl) {
        const ctx = await ctxRes.json();
        const sb = await sbRes.json();
        sbEl.textContent = `Backend: ${sb.active_backend || ctx.os} | FTS5 Sources: ${ctx.fts5_sources_count} | URL Cache TTL: ${ctx.url_cache_ttl_secs}s`;
      }
      if (sbRes.ok && gdEl) {
        const sb = await sbRes.json();
        gdEl.textContent = `Fail-Closed: ${sb.defenseclaw?.fail_closed} | Kill-Switch Armed: ${sb.command_guard?.kill_switch_armed} | Blocked: ${sb.command_guard?.blocked_commands || 0}`;
      }
      if (audRes.ok && adrEl) {
        const aud = await audRes.json();
        adrEl.textContent = aud.count > 0 ? JSON.stringify(aud.events.slice(0, 5)) : 'No ADR quarantine events recorded.';
      }
    } catch (e) {
      console.error('loadSandboxSecurity error:', e);
    }
  }

  async systemServiceAction(service, action) {
    try {
      const res = await fetch('/api/system/service', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ service, action }),
      });
      if (res.ok) {
        this.showToast(`${service} ${action}: ${JSON.stringify(await res.json())}`, 'info');
      }
    } catch (e) {
      this.showToast(`Service error: ${e.message}`, 'error');
    }
  }

  async loadPlugins() {
    try {
      const res = await fetch('/api/plugins');
      if (!res.ok) return;
      const d = await res.json();
      const tbody = document.getElementById('plugins-manager-tbody');
      if (!tbody) return;
      const list = d.plugins || [];
      tbody.innerHTML = list.map(p => `
        <tr>
          <td style="font-family: var(--font-mono);">${p.id}</td>
          <td>${p.version}</td>
          <td>${(p.protocols || []).join(', ')}</td>
          <td><span class="badge badge-cyan">${p.security_scan_status}</span></td>
          <td>${p.enabled ? 'ENABLED' : 'DISABLED'}</td>
          <td><button class="btn btn-primary" onclick="app.togglePlugin('${p.id}', ${!p.enabled})">${p.enabled ? 'Disable' : 'Enable'}</button></td>
        </tr>
      `).join('') || '<tr><td colspan="6" style="color: var(--text-muted);">No plugins registered in plugins_registry.</td></tr>';
    } catch (e) {
      console.error('loadPlugins error:', e);
    }
  }

  async togglePlugin(id, enabled) {
    try {
      const res = await fetch(`/api/plugins/${encodeURIComponent(id)}/${enabled ? 'enable' : 'disable'}`, { method: 'POST' });
      if (res.ok) {
        this.showToast(`Plugin ${id} ${enabled ? 'enabled' : 'disabled'}`, 'success');
        this.loadPlugins();
      }
    } catch (e) {
      this.showToast(`Plugin error: ${e.message}`, 'error');
    }
  }

  async loadSkillsStatus() {
    const el = document.getElementById('skills-sync-status');
    if (!el) return;
    try {
      const res = await fetch('/api/skills/status');
      if (res.ok) {
        const d = await res.json();
        el.textContent = `External <skills>: ${d.skills_count} skills, ${d.rules_count} rules | Dir: ${d.local_skills_dir} (zero_binary_bloat=${d.zero_binary_bloat})`;
      }
    } catch (e) {
      el.textContent = `Skills status error: ${e.message}`;
    }
  }

  async syncExternalSkills() {
    try {
      const res = await fetch('/api/skills/sync', { method: 'POST' });
      const d = await res.json();
      if (d.success) {
        this.showToast(`Synced ${d.skills_synced} skills, healed ${d.healed_count}`, 'success');
        this.loadSkillsStatus();
      } else {
        this.showToast(d.error || 'Skills sync failed', 'error');
      }
    } catch (e) {
      this.showToast(`Sync error: ${e.message}`, 'error');
    }
  }

  async loadSystemLogs() {
    const el = document.getElementById('system-logs-output');
    if (!el) return;
    try {
      const res = await fetch('/api/system/logs');
      if (res.ok) {
        const d = await res.json();
        el.textContent = (d.lines || []).join('\n') || 'No log lines yet.';
      }
    } catch (e) {
      el.textContent = `Logs error: ${e.message}`;
    }
  }

  async deleteByokProfile(id) {
    try {
      const res = await fetch(`/api/byok/profiles?id=${encodeURIComponent(id)}`, { method: 'DELETE' });
      if (res.ok) {
        this.showToast(`Deleted profile ${id}`, 'success');
        this.loadByokProfiles();
      }
    } catch (e) {
      this.showToast(`Delete error: ${e.message}`, 'error');
    }
  }

  async saveKeyringSecret() {
    const service = (document.getElementById('kr-service')?.value || '').trim();
    const account = (document.getElementById('kr-account')?.value || '').trim();
    const secret = document.getElementById('kr-secret')?.value || '';
    if (!service || !account || !secret) {
      this.showToast('Service, account, and secret are required', 'error');
      return;
    }
    try {
      const res = await fetch('/api/keyring/set', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ service, account, secret }),
      });
      if (res.ok) {
        this.showToast(`Saved keyring secret for ${service}`, 'success');
        this.loadKeyringAndDb();
      }
    } catch (e) {
      this.showToast(`Keyring save error: ${e.message}`, 'error');
    }
  }

  async browseDbTable() {
    const table = document.getElementById('db-table-select')?.value || 'byok_profiles';
    const out = document.getElementById('db-table-preview');
    if (!out) return;
    try {
      const res = await fetch(`/api/db/table?name=${encodeURIComponent(table)}`);
      if (res.ok) {
        out.textContent = JSON.stringify(await res.json(), null, 2);
      }
    } catch (e) {
      out.textContent = `Table browse error: ${e.message}`;
    }
  }

  async dbRestorePrompt() {
    const path = prompt('Enter path to JSON backup file to restore (overwrites existing records):');
    if (!path) return;
    try {
      const res = await fetch('/api/db/restore', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ backup_path: path }),
      });
      const d = await res.json();
      if (res.ok && d.success) {
        this.showToast(`Restored ${d.restored_records} records`, 'success');
        this.loadDbStatus();
      } else {
        this.showToast(d.error || 'Restore failed', 'error');
      }
    } catch (e) {
      this.showToast(`Restore error: ${e.message}`, 'error');
    }
  }

  async loadActivityRoom() {
    try {
      const res = await fetch('/api/activity');
      if (!res.ok) return;
      const data = await res.json();
      const summary = document.getElementById('activity-service-summary');
      const list = document.getElementById('activity-services-list');
      const workers = data.workers || [];
      if (summary) summary.textContent = `${workers.length} Workers | SI Agent: ${data.siagent || 'ready'}`;
      if (list) {
        list.innerHTML = workers.map(w =>
          `<button class="btn btn-neutral" onclick="app.triggerServiceAction('${w.role || w.name}', 'heal')">${w.role || w.name} (${w.status || 'standby'})</button>`
        ).join('');
      }
    } catch (e) {
      console.error('loadActivityRoom error:', e);
    }
  }

  async loadOrchestratorModes() {
    try {
      const res = await fetch('/api/orchestrator/modes');
      if (!res.ok) return;
      const modes = await res.json();
      const tbody = document.getElementById('orchestrator-modes-tbody');
      if (!tbody || !Array.isArray(modes)) return;
      tbody.innerHTML = modes.slice(0, 22).map(m =>
        `<tr><td>${m.mode}</td><td>${m.domain}</td><td>${m.role}</td><td><span class="badge badge-cyan">${m.effort}</span></td></tr>`
      ).join('');
    } catch (e) {
      console.error('loadOrchestratorModes error:', e);
    }
  }

  async triggerServiceAction(name, action) {
    try {
      const res = await fetch(`/api/daemon/service/${encodeURIComponent(name)}/${encodeURIComponent(action)}`, { method: 'POST' });
      if (res.ok) {
        this.showToast(`Service ${name}: ${action}`, 'success');
        this.loadActivityRoom();
      }
    } catch (e) {
      this.showToast(`Service action failed: ${e.message}`, 'error');
    }
  }

  // --- Toast Notifications ---
  showToast(message, type = 'info') {
    const container = document.getElementById('toast-container');
    if (!container) return;

    const toast = document.createElement('div');
    toast.className = `toast ${type}`;
    toast.textContent = message;
    container.appendChild(toast);

    setTimeout(() => {
      toast.style.opacity = '0';
      toast.style.transition = 'opacity 0.3s ease';
      setTimeout(() => toast.remove(), 300);
    }, 3000);
  }
}

// Instantiate and initialize
const app = new ToksiApp();
document.addEventListener('DOMContentLoaded', () => app.init());

