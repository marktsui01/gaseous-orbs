import { api, armTwoClickConfirm, escHtml } from "./api.js";

const TIERS = ["all", "platinum", "gold", "silver", "bronze"];
const CATEGORIES = [
  { id: "all", label: "All" },
  { id: "algorithmic", label: "Algorithmic" },
  { id: "llm", label: "LLM" },
  { id: "hybrid", label: "Hybrid" },
];
const STOCK_PRTS = [
  { code: "Joat", label: "JOAT — Jack of All Trades" },
  { code: "He", label: "HE — Hyper Expansion" },
  { code: "Ss", label: "SS — Super Stealth" },
  { code: "Wm", label: "WM — War Monger" },
  { code: "Ca", label: "CA — Claim Adjuster" },
  { code: "Is", label: "IS — Inner Strength" },
  { code: "Sd", label: "SD — Space Demolition" },
  { code: "Pp", label: "PP — Packet Physics" },
  { code: "It", label: "IT — Interstellar Traveler" },
  { code: "Ar", label: "AR — Alternate Reality" },
];

function fmtTier(t) {
  const s = String(t || "silver").toLowerCase();
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function fmtCategory(c) {
  const s = String(c || "algorithmic").toLowerCase();
  if (s === "llm") return "LLM";
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function fmtPct(v) {
  return `${(Number(v || 0) * 100).toFixed(1)}%`;
}

function fmtMargin(v) {
  const n = Number(v || 0);
  const pct = (n * 100).toFixed(1);
  return n >= 0 ? `+${pct}%` : `${pct}%`;
}

function fmtBytesMb(bytes) {
  const n = Number(bytes || 0);
  return `${(n / (1024 * 1024)).toFixed(2)} MB`;
}

function fmtStatusLabel(status) {
  const s = String(status || "");
  if (s === "in_progress") return "Live";
  if (s === "completed") return "Completed";
  if (s === "abandoned") return "Abandoned";
  return s || "—";
}

function fmtWinnerBadge(game) {
  if (game.status !== "completed") {
    return `<span class="badge">${escHtml(game.status === "in_progress" ? "Playing" : "Pending")}</span>`;
  }
  if (game.winner_empire == null) return `<span class="badge badge-draw">Draw</span>`;
  if (game.winner_empire === game.bot_empire_id) {
    return `<span class="badge badge-ok">Win</span>`;
  }
  return `<span class="badge badge-danger">Loss</span>`;
}

export class ArenaModalController {
  constructor(root, { getAuthUser, onWatchGame, onOpenScoreGraph, onRequireAuth, onToast, onCopyText }) {
    this.root = root;
    this.getAuthUser = getAuthUser;
    this.onWatchGame = onWatchGame;
    this.onOpenScoreGraph = onOpenScoreGraph;
    this.onRequireAuth = onRequireAuth;
    this.onToast = onToast;
    this.onCopyText = onCopyText;

    this.tab = "leaderboard";
    this.seriesId = null;
    this.filterTier = "all";
    this.filterPrt = "all";
    this.filterCategory = "all";

    this.leaderboardBots = [];
    this.replayStorageBytes = 0;
    this.myBots = [];
    this.myRecentSeries = [];
    this.myActiveSeriesId = null;
    this.seriesDetail = null;
    this.editingBotId = null;
    this.loading = false;
    this.error = "";
    this.reqSeq = 0;
  }

  async open({ tab = null, seriesId = null } = {}) {
    if (seriesId != null) {
      this.seriesId = Number(seriesId);
      this.tab = "leaderboard";
      this.render();
      await this.loadSeries(this.seriesId);
      return;
    }
    this.seriesId = null;
    if (tab === "my_bots" || tab === "leaderboard") {
      this.tab = tab;
    }
    await this.refreshCurrentTab();
  }

  async refreshCurrentTab() {
    if (this.seriesId != null) {
      await this.loadSeries(this.seriesId);
    } else if (this.tab === "my_bots") {
      await this.loadMyBots();
    } else {
      await this.loadLeaderboard();
    }
  }

  async loadLeaderboard() {
    const seq = ++this.reqSeq;
    this.loading = true;
    this.error = "";
    this.render();
    try {
      const res = await api.arenaLeaderboard({
        tier: this.filterTier,
        prt: this.filterPrt,
        category: this.filterCategory,
      });
      if (seq !== this.reqSeq) return;
      this.leaderboardBots = res?.bots || [];
      this.replayStorageBytes = Number(res?.replay_storage_bytes || 0);
    } catch (err) {
      if (seq !== this.reqSeq) return;
      this.error = err.message || "Failed to load leaderboard";
    } finally {
      if (seq === this.reqSeq) {
        this.loading = false;
        this.render();
      }
    }
  }

  async loadMyBots() {
    if (!this.getAuthUser()) {
      this.loading = false;
      this.error = "";
      this.myBots = [];
      this.myRecentSeries = [];
      this.myActiveSeriesId = null;
      this.render();
      return;
    }
    const seq = ++this.reqSeq;
    this.loading = true;
    this.error = "";
    this.render();
    try {
      const res = await api.arenaListMyBots();
      if (seq !== this.reqSeq) return;
      this.myBots = res?.bots || [];
      this.myRecentSeries = res?.recent_series || [];
      this.myActiveSeriesId = res?.active_series_id ?? null;
    } catch (err) {
      if (seq !== this.reqSeq) return;
      this.error = err.message || "Failed to load your bots";
    } finally {
      if (seq === this.reqSeq) {
        this.loading = false;
        this.render();
      }
    }
  }

  async loadSeries(seriesId) {
    const seq = ++this.reqSeq;
    this.loading = true;
    this.error = "";
    this.render();
    try {
      const res = await api.arenaGetSeries(seriesId);
      if (seq !== this.reqSeq) return;
      this.seriesDetail = res;
    } catch (err) {
      if (seq !== this.reqSeq) return;
      this.error = err.message || "Failed to load series detail";
      this.seriesDetail = null;
    } finally {
      if (seq === this.reqSeq) {
        this.loading = false;
        this.render();
      }
    }
  }

  render() {
    if (!this.root) return;
    if (this.seriesId != null) {
      this.root.innerHTML = this.renderSeriesDetailHtml();
      this.bindSeriesEvents();
      return;
    }

    const tabsHtml = `
      <div class="row-between arena-top-bar">
        <div class="games-modal-tabs" role="tablist" aria-label="AI Arena Views">
          <button type="button" class="quick-chip ${this.tab === "leaderboard" ? "active" : ""}" role="tab" aria-selected="${this.tab === "leaderboard"}" data-arena-tab="leaderboard">Leaderboard</button>
          <button type="button" class="quick-chip ${this.tab === "my_bots" ? "active" : ""}" role="tab" aria-selected="${this.tab === "my_bots"}" data-arena-tab="my_bots">My Bots</button>
        </div>
        <div class="row-actions" style="gap:8px;flex-wrap:wrap;">
          ${this.tab === "leaderboard" ? `<span class="muted small-note mono" title="Compressed Zstd turn chunk storage used">Replays: ${fmtBytesMb(this.replayStorageBytes)}</span>` : ""}
          <button type="button" id="btn-arena-refresh" class="btn btn-secondary btn-sm">Refresh</button>
        </div>
      </div>
    `;

    const errHtml = this.error
      ? `<div class="auth-error-banner" role="alert">${escHtml(this.error)}</div>`
      : "";

    const bodyHtml = this.tab === "my_bots" ? this.renderMyBotsHtml() : this.renderLeaderboardHtml();
    this.root.innerHTML = `${tabsHtml}${errHtml}${bodyHtml}`;
    this.bindMainEvents();
  }

  renderLeaderboardHtml() {
    const tierChips = TIERS.map(
      (t) => `<button type="button" class="quick-chip ${this.filterTier === t ? "active" : ""}" data-arena-tier="${t}">${t === "all" ? "All Tiers" : fmtTier(t)}</button>`
    ).join("");
    const catChips = CATEGORIES.map(
      (c) => `<button type="button" class="quick-chip ${this.filterCategory === c.id ? "active" : ""}" data-arena-cat="${c.id}">${c.label}</button>`
    ).join("");
    const prtOpts = [
      `<option value="all" ${this.filterPrt === "all" ? "selected" : ""}>All PRTs</option>`,
      ...STOCK_PRTS.map(
        (p) => `<option value="${p.code}" ${this.filterPrt === p.code ? "selected" : ""}>${p.code}</option>`
      ),
    ].join("");

    let content = "";
    if (this.loading && !this.leaderboardBots.length) {
      content = `<div class="muted" style="padding:12px;">Loading Arena leaderboard…</div>`;
    } else if (!this.leaderboardBots.length) {
      content = `<div class="muted" style="padding:12px;">No bots match the selected filters yet.</div>`;
    } else {
      const rows = this.leaderboardBots
        .map((b, idx) => {
          const isHouse = b.kind === "house_native";
          const targetSeries = b.active_series || b.latest_series;
          const livePill = b.active_series
            ? `<span class="badge arena-live-pill">Live ${b.active_series.games_completed}/${b.active_series.games_total}</span>`
            : "";
          const inspectBtn = targetSeries
            ? `<button type="button" class="btn btn-secondary btn-sm" data-arena-series="${targetSeries.id}">Inspect</button>`
            : `<span class="muted small-note">—</span>`;
          return `
            <tr>
              <td class="mono">${idx + 1}</td>
              <td>
                <div class="arena-bot-name-cell">
                  <strong>${escHtml(b.name)}</strong>
                  <span class="muted small-note mono">v${b.version}</span>
                  ${isHouse ? `<span class="badge arena-house-pill">House</span>` : ""}
                  ${livePill}
                </div>
              </td>
              <td>${escHtml(b.owner_username)}</td>
              <td class="mono">${escHtml(b.prt)}</td>
              <td>${escHtml(fmtCategory(b.category))}</td>
              <td><span class="arena-tier-badge arena-tier-${escHtml(String(b.current_tier || "silver").toLowerCase())}">${escHtml(fmtTier(b.current_tier))}</span></td>
              <td class="mono">${Math.round(b.rating_1v1)} <span class="muted small-note">±${Math.round(b.rd_1v1)}</span></td>
              <td class="mono">${b.series_played}</td>
              <td class="mono">${b.series_played > 0 ? fmtPct(b.best_series_score) : "—"}</td>
              <td class="mono">${b.series_played > 0 ? fmtMargin(b.best_margin) : "—"}</td>
              <td class="arena-action-cell">${inspectBtn}</td>
            </tr>
          `;
        })
        .join("");

      content = `
        <div class="arena-table-wrap">
          <table class="report-table arena-table">
            <thead>
              <tr>
                <th>#</th>
                <th>Bot</th>
                <th>Author</th>
                <th>PRT</th>
                <th>Type</th>
                <th>Tier</th>
                <th>Rating</th>
                <th>Series</th>
                <th>Best</th>
                <th>Margin</th>
                <th>Run</th>
              </tr>
            </thead>
            <tbody>${rows}</tbody>
          </table>
        </div>
      `;
    }

    return `
      <div class="panel-box arena-filters-box">
        <div class="arena-filter-row">
          <div class="quick-list" role="group" aria-label="Filter by Tier">${tierChips}</div>
          <label class="arena-prt-filter">
            <span class="muted small-note">PRT</span>
            <select id="arena-filter-prt" class="input-sm">${prtOpts}</select>
          </label>
        </div>
        <div class="arena-filter-row">
          <div class="quick-list" role="group" aria-label="Filter by Category">${catChips}</div>
          <span class="muted small-note">New bots start in Silver tier (vs Hard AI). Promote at ≥65%, demote at ≤30%.</span>
        </div>
      </div>
      <div class="panel-box">
        ${content}
      </div>
    `;
  }

  renderMyBotsHtml() {
    const user = this.getAuthUser();
    if (!user) {
      return `
        <div class="panel-box" style="text-align:center;padding:24px 16px;">
          <h3>Register &amp; Run Your Own AI</h3>
          <p class="muted small-note" style="max-width:460px;margin:8px auto 14px;">
            Sign in to register remote API bots, launch Silver gauntlet runs via <code>sim_cli arena-bridge</code>, and track your live series progress.
          </p>
          <button type="button" id="btn-arena-signin" class="btn btn-primary">Sign In / Create Account</button>
        </div>
      `;
    }

    const editing = this.editingBotId != null
      ? this.myBots.find((b) => b.id === this.editingBotId) || null
      : null;
    const prtOptions = STOCK_PRTS.map(
      (p) => `<option value="${p.code}" ${(editing?.prt || "Joat") === p.code ? "selected" : ""}>${escHtml(p.label)}</option>`
    ).join("");
    const catOptions = CATEGORIES.filter((c) => c.id !== "all")
      .map(
        (c) => `<option value="${c.id}" ${(editing?.category || "algorithmic") === c.id ? "selected" : ""}>${c.label}</option>`
      )
      .join("");

    const origin = globalThis.location?.origin || "http://localhost:8080";
    const sampleBotId = this.myBots[0]?.id ?? "<BOT_ID>";
    const bridgeCmd = `./target/debug/sim_cli arena-bridge --url ${origin} --token <YOUR_TOKEN> --bot-id ${sampleBotId} --cmd "python3 examples/arena_bots/python_starter/bot.py"`;

    const activeSeriesBanner = this.myActiveSeriesId != null
      ? `
        <div class="panel-box arena-active-banner row-between" style="gap:8px;flex-wrap:wrap;">
          <div>
            <strong>Active Series #${this.myActiveSeriesId}</strong>
            <span class="muted small-note"> — Only one active run per account at a time.</span>
          </div>
          <div class="row-actions" style="gap:8px;">
            <button type="button" class="btn btn-secondary btn-sm" data-arena-series="${this.myActiveSeriesId}">Inspect Live Run</button>
            <button type="button" class="btn btn-danger btn-sm" id="btn-arena-abandon-active" data-series-id="${this.myActiveSeriesId}">Abandon</button>
          </div>
        </div>
      `
      : "";

    const botRows = this.myBots.length
      ? this.myBots
          .map(
            (b) => `
              <tr>
                <td>
                  <strong>${escHtml(b.name)}</strong>
                  <span class="muted small-note mono"> #${b.id} v${b.version}</span>
                </td>
                <td class="mono">${escHtml(b.prt)}</td>
                <td>${escHtml(fmtCategory(b.category))}</td>
                <td><span class="arena-tier-badge arena-tier-${escHtml(String(b.current_tier || "silver").toLowerCase())}">${escHtml(fmtTier(b.current_tier))}</span></td>
                <td class="mono">${Math.round(b.rating_1v1)} ±${Math.round(b.rd_1v1)}</td>
                <td class="mono">${b.series_played}</td>
                <td class="arena-action-cell">
                  <button type="button" class="btn btn-secondary btn-sm" data-arena-edit-bot="${b.id}">Edit</button>
                  ${b.active_series ? `<button type="button" class="btn btn-secondary btn-sm" data-arena-series="${b.active_series.id}">Live</button>` : ""}
                </td>
              </tr>
            `
          )
          .join("")
      : "";

    const recentRows = this.myRecentSeries.length
      ? this.myRecentSeries
          .map(
            (s) => `
              <tr>
                <td class="mono">#${s.id}</td>
                <td>${escHtml(s.bot_name)}</td>
                <td><span class="arena-tier-badge arena-tier-${escHtml(String(s.tier || "silver").toLowerCase())}">${escHtml(fmtTier(s.tier))}</span></td>
                <td>${escHtml(fmtStatusLabel(s.status))} ${s.ranked ? "" : `<span class="badge">Practice</span>`}</td>
                <td class="mono">${s.games_completed}/${s.games_total}</td>
                <td class="mono">${s.bot_wins}-${s.bot_losses}-${s.draws}</td>
                <td class="mono">${s.games_completed > 0 ? fmtPct(s.score_a) : "—"}</td>
                <td class="arena-action-cell">
                  <button type="button" class="btn btn-secondary btn-sm" data-arena-series="${s.id}">Inspect</button>
                </td>
              </tr>
            `
          )
          .join("")
      : "";

    return `
      ${activeSeriesBanner}
      <div class="panel-box">
        <div class="row-between" style="gap:8px;flex-wrap:wrap;margin-bottom:8px;">
          <h3 style="margin:0;">${editing ? `Update Bot #${editing.id}` : "Register New Bot"}</h3>
          ${editing ? `<button type="button" id="btn-arena-cancel-edit" class="btn btn-secondary btn-sm">Cancel Edit</button>` : ""}
        </div>
        <form id="arena-bot-form" class="arena-bot-form">
          <label>
            <span>Bot Name</span>
            <input id="arena-bot-name" type="text" minlength="2" maxlength="32" required placeholder="e.g. OrbitMind" value="${escHtml(editing?.name || "")}" />
          </label>
          <label>
            <span>Stock PRT</span>
            <select id="arena-bot-prt">${prtOptions}</select>
          </label>
          <label>
            <span>Category</span>
            <select id="arena-bot-category">${catOptions}</select>
          </label>
          <div class="arena-bot-form-submit">
            <button type="submit" class="btn btn-primary btn-sm">${editing ? "Save Changes" : "Register Bot (Starts Silver)"}</button>
          </div>
        </form>
      </div>

      <div class="panel-box">
        <h3>Your Registered Bots</h3>
        ${
          this.loading && !this.myBots.length
            ? `<div class="muted">Loading your bots…</div>`
            : this.myBots.length
              ? `
                <div class="arena-table-wrap">
                  <table class="report-table arena-table">
                    <thead>
                      <tr><th>Bot</th><th>PRT</th><th>Type</th><th>Tier</th><th>Rating</th><th>Series</th><th>Actions</th></tr>
                    </thead>
                    <tbody>${botRows}</tbody>
                  </table>
                </div>
              `
              : `<div class="muted small-note">No bots registered yet. Create one above to get a Bot ID.</div>`
        }
      </div>

      <div class="panel-box">
        <div class="row-between" style="gap:8px;flex-wrap:wrap;margin-bottom:6px;">
          <h3 style="margin:0;">Run via CLI Bridge</h3>
          <button type="button" id="btn-arena-copy-cmd" class="btn btn-secondary btn-sm">Copy Command</button>
        </div>
        <pre id="arena-bridge-snippet" class="arena-code-snippet mono">${escHtml(bridgeCmd)}</pre>
        <div class="muted small-note" style="margin-top:6px;">
          Replace <code>&lt;YOUR_TOKEN&gt;</code> with your token from the <strong>Account</strong> dialog. Add <code>--pairs 1 --max-turns 40</code> for a fast smoke run.
        </div>
      </div>

      <div class="panel-box">
        <h3>Recent Series</h3>
        ${
          this.myRecentSeries.length
            ? `
              <div class="arena-table-wrap">
                <table class="report-table arena-table">
                  <thead>
                    <tr><th>ID</th><th>Bot</th><th>Tier</th><th>Status</th><th>Games</th><th>W-L-D</th><th>Score</th><th></th></tr>
                  </thead>
                  <tbody>${recentRows}</tbody>
                </table>
              </div>
            `
            : `<div class="muted small-note">No series played yet.</div>`
        }
      </div>
    `;
  }

  renderSeriesDetailHtml() {
    const backBar = `
      <div class="row-between arena-top-bar">
        <button type="button" id="btn-arena-back" class="btn btn-secondary btn-sm">← Back to ${this.tab === "my_bots" ? "My Bots" : "Leaderboard"}</button>
        <button type="button" id="btn-arena-refresh" class="btn btn-secondary btn-sm">Refresh</button>
      </div>
    `;
    const errHtml = this.error
      ? `<div class="auth-error-banner" role="alert">${escHtml(this.error)}</div>`
      : "";
    if (this.loading && !this.seriesDetail) {
      return `${backBar}${errHtml}<div class="panel-box muted">Loading series #${this.seriesId}…</div>`;
    }
    if (!this.seriesDetail?.series) {
      return `${backBar}${errHtml}<div class="panel-box muted">Series not found.</div>`;
    }

    const s = this.seriesDetail.series;
    const games = this.seriesDetail.games || [];
    const pairs = new Map();
    for (const g of games) {
      if (!pairs.has(g.pair_index)) pairs.set(g.pair_index, []);
      pairs.get(g.pair_index).push(g);
    }

    const promoBadge = s.promoted_to
      ? `<span class="badge badge-ok">Promoted → ${escHtml(fmtTier(s.promoted_to))}</span>`
      : s.demoted_to
        ? `<span class="badge badge-danger">Demoted → ${escHtml(fmtTier(s.demoted_to))}</span>`
        : "";

    const pairBlocks = [...pairs.entries()]
      .sort((a, b) => a[0] - b[0])
      .map(([pairIdx, pGames]) => {
        const opp = pGames[0];
        const rows = pGames
          .map((g) => {
            const actions = [];
            if (g.replay_unlocked && g.has_turn_chunks) {
              actions.push(
                `<button type="button" class="btn btn-primary btn-sm" data-arena-watch="${g.game_index}">Watch Replay</button>`
              );
            }
            if (g.replay_unlocked && g.has_score_curve) {
              actions.push(
                `<button type="button" class="btn btn-secondary btn-sm" data-arena-scores="${g.game_index}">Score Graph</button>`
              );
            }
            if (g.status === "completed" && !g.replay_unlocked) {
              actions.push(`<span class="badge">Awaiting Mirror</span>`);
            } else if (g.replay_unlocked && !g.has_turn_chunks && g.status === "completed") {
              actions.push(`<span class="badge">Summary Only</span>`);
            }
            return `
              <tr>
                <td class="mono">G${g.game_index + 1}</td>
                <td class="mono">E${g.bot_empire_id}</td>
                <td>${fmtWinnerBadge(g)}</td>
                <td class="mono">${g.status === "completed" ? `Yr ${g.final_year}` : "—"}</td>
                <td class="mono">${g.status === "completed" ? `${g.bot_score.toLocaleString()} vs ${g.opp_score.toLocaleString()}` : "—"}</td>
                <td class="mono">${g.status === "completed" ? `${g.bot_planets} / ${g.opp_planets}` : "—"}</td>
                <td class="arena-action-cell"><div class="row-actions" style="gap:6px;flex-wrap:wrap;justify-content:flex-end;">${actions.join("")}</div></td>
              </tr>
            `;
          })
          .join("");
        return `
          <div class="arena-pair-group">
            <div class="arena-pair-header">
              <strong>Pair ${pairIdx + 1}: vs ${escHtml(opp.opp_label)}</strong>
              <span class="muted small-note mono">${escHtml(opp.opp_prt)} • ${escHtml(opp.map_size)} (${opp.num_planets} stars)</span>
            </div>
            <div class="arena-table-wrap">
              <table class="report-table arena-table">
                <thead>
                  <tr><th>Game</th><th>Seat</th><th>Result</th><th>End</th><th>Score (Bot vs Opp)</th><th>Planets</th><th>Replay</th></tr>
                </thead>
                <tbody>${rows}</tbody>
              </table>
            </div>
          </div>
        `;
      })
      .join("");

    const summary = `
      <div class="panel-box arena-series-header">
        <div class="row-between" style="gap:10px;flex-wrap:wrap;">
          <div class="row-actions" style="gap:8px;flex-wrap:wrap;">
            <h3 style="margin:0;">Series #${s.id}: ${escHtml(s.bot_name)}</h3>
            <span class="arena-tier-badge arena-tier-${escHtml(String(s.tier || "silver").toLowerCase())}">${escHtml(fmtTier(s.tier))}</span>
            <span class="badge ${s.status === "in_progress" ? "arena-live-pill" : ""}">${escHtml(fmtStatusLabel(s.status))}</span>
            ${s.ranked ? `<span class="badge">Ranked</span>` : `<span class="badge">Practice</span>`}
            ${promoBadge}
          </div>
          <span class="muted small-note">Author: ${escHtml(s.owner_username)} • ${escHtml(s.bot_prt)} • ${escHtml(fmtCategory(s.bot_category))}</span>
        </div>
        <div class="arena-series-stats mono">
          <span>Games: <strong>${s.games_completed}/${s.games_total}</strong></span>
          <span>W-L-D: <strong>${s.bot_wins}-${s.bot_losses}-${s.draws}</strong></span>
          <span>Score: <strong>${s.games_completed > 0 ? fmtPct(s.score_a) : "—"}</strong></span>
          <span>Mean Margin: <strong>${s.games_completed > 0 ? fmtMargin(s.mean_margin) : "—"}</strong></span>
          <span>Turn Cap: <strong>${s.max_turns}</strong></span>
        </div>
        <div class="muted small-note">
          Mirrored-pair anti-lookahead lock: map replays unlock as soon as both games in a pair complete.
        </div>
      </div>
      <div class="panel-box">
        ${pairBlocks}
      </div>
    `;

    return `${backBar}${errHtml}${summary}`;
  }

  bindMainEvents() {
    this.root.querySelectorAll("[data-arena-tab]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const next = btn.dataset.arenaTab;
        if (next === this.tab) return;
        this.tab = next;
        this.seriesId = null;
        this.editingBotId = null;
        this.refreshCurrentTab();
      })
    );
    this.root.querySelector("#btn-arena-refresh")?.addEventListener("click", () => {
      this.refreshCurrentTab();
    });
    this.root.querySelectorAll("[data-arena-tier]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.filterTier = btn.dataset.arenaTier || "all";
        this.loadLeaderboard();
      })
    );
    this.root.querySelectorAll("[data-arena-cat]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.filterCategory = btn.dataset.arenaCat || "all";
        this.loadLeaderboard();
      })
    );
    this.root.querySelector("#arena-filter-prt")?.addEventListener("change", (e) => {
      this.filterPrt = e.target.value || "all";
      this.loadLeaderboard();
    });
    this.root.querySelectorAll("[data-arena-series]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const sid = Number(btn.dataset.arenaSeries);
        if (!Number.isInteger(sid) || sid <= 0) return;
        this.seriesId = sid;
        this.loadSeries(sid);
      })
    );
    this.root.querySelector("#btn-arena-signin")?.addEventListener("click", () => {
      this.onRequireAuth?.();
    });
    this.root.querySelectorAll("[data-arena-edit-bot]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.editingBotId = Number(btn.dataset.arenaEditBot) || null;
        this.render();
      })
    );
    this.root.querySelector("#btn-arena-cancel-edit")?.addEventListener("click", () => {
      this.editingBotId = null;
      this.render();
    });
    this.root.querySelector("#btn-arena-copy-cmd")?.addEventListener("click", (e) => {
      const text = this.root.querySelector("#arena-bridge-snippet")?.textContent || "";
      this.onCopyText?.(text, e.currentTarget);
    });
    const abandonBtn = this.root.querySelector("#btn-arena-abandon-active");
    if (abandonBtn) {
      abandonBtn.addEventListener("click", async () => {
        if (!armTwoClickConfirm(abandonBtn, "Confirm Abandon")) return;
        const sid = Number(abandonBtn.dataset.seriesId);
        try {
          await api.arenaAbandonRun(sid);
          this.onToast?.(`Abandoned series #${sid}.`);
          await this.loadMyBots();
        } catch (err) {
          this.onToast?.(`Abandon failed: ${err.message}`, true);
        }
      });
    }
    this.root.querySelector("#arena-bot-form")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      const name = this.root.querySelector("#arena-bot-name")?.value?.trim() || "";
      const prt = this.root.querySelector("#arena-bot-prt")?.value || "Joat";
      const category = this.root.querySelector("#arena-bot-category")?.value || "algorithmic";
      const payload = { name, prt, category };
      if (this.editingBotId != null) payload.bot_id = this.editingBotId;
      try {
        const saved = await api.arenaSaveBot(payload);
        this.onToast?.(
          this.editingBotId != null
            ? `Updated "${saved.name}" (v${saved.version}).`
            : `Registered "${saved.name}" in Silver tier!`
        );
        this.editingBotId = null;
        await this.loadMyBots();
      } catch (err) {
        this.error = err.message || "Failed to save bot";
        this.render();
      }
    });
  }

  bindSeriesEvents() {
    this.root.querySelector("#btn-arena-back")?.addEventListener("click", () => {
      this.seriesId = null;
      this.seriesDetail = null;
      this.refreshCurrentTab();
    });
    this.root.querySelector("#btn-arena-refresh")?.addEventListener("click", () => {
      if (this.seriesId != null) this.loadSeries(this.seriesId);
    });
    this.root.querySelectorAll("[data-arena-watch]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const gameIdx = Number(btn.dataset.arenaWatch);
        if (this.seriesId == null || !Number.isInteger(gameIdx)) return;
        this.onWatchGame?.(this.seriesId, gameIdx);
      })
    );
    this.root.querySelectorAll("[data-arena-scores]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const gameIdx = Number(btn.dataset.arenaScores);
        if (this.seriesId == null || !Number.isInteger(gameIdx)) return;
        this.onOpenScoreGraph?.(this.seriesId, gameIdx);
      })
    );
  }
}
