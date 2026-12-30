import { api, armTwoClickConfirm, escHtml, filterBotSeriesHistory } from "./api.js";

const TIERS = ["all", "platinum", "gold", "silver", "bronze"];
const DIVISIONS = [
  { id: "gauntlet", label: "Gauntlet" },
  { id: "league_1v1", label: "1v1 League" },
];
const KINDS = [
  { id: "all", label: "All Kinds" },
  { id: "wasm_v1", label: "WASM" },
  { id: "remote_api", label: "Remote API" },
  { id: "house_native", label: "House" },
];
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

export const MAX_WASM_UPLOAD_BYTES = 4 * 1024 * 1024;
const WASM_MAGIC_V1 = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];

/** Client-side pre-upload check for raw WASM v1 modules (server re-validates authoritatively). */
export function validateWasmFileClient(size, headerBytes) {
  const n = Number(size || 0);
  if (!Number.isFinite(n) || n < WASM_MAGIC_V1.length) {
    return { ok: false, error: "File is too small to be a valid WASM v1 module." };
  }
  if (n > MAX_WASM_UPLOAD_BYTES) {
    return { ok: false, error: "WASM file exceeds the 4 MiB upload limit." };
  }
  const isByteSeq =
    headerBytes instanceof Uint8Array || Array.isArray(headerBytes);
  if (!isByteSeq || headerBytes.length < WASM_MAGIC_V1.length) {
    return { ok: false, error: "Could not read WASM header bytes." };
  }
  for (let i = 0; i < WASM_MAGIC_V1.length; i++) {
    if (headerBytes[i] !== WASM_MAGIC_V1[i]) {
      return { ok: false, error: "File does not start with valid WASM v1 magic bytes." };
    }
  }
  return { ok: true, error: null };
}

/** Formats owner-only numeric validation headroom metrics (zero bot text). */
export function formatHeadroomSummary(validation) {
  if (!validation || typeof validation !== "object") return "";
  const parts = [];
  const fuelLimit = Number(validation.fuel_limit);
  const fuelUsed = Number(validation.max_fuel_used ?? 0);
  if (Number.isFinite(fuelLimit) && fuelLimit > 0 && Number.isFinite(fuelUsed)) {
    parts.push(`Fuel ${((fuelUsed / fuelLimit) * 100).toFixed(1)}%`);
  }
  const memLimit = Number(validation.memory_limit_bytes);
  const memPeak = Number(validation.peak_memory_bytes ?? 0);
  if (Number.isFinite(memLimit) && memLimit > 0 && Number.isFinite(memPeak)) {
    const used = (memPeak / (1024 * 1024)).toFixed(1);
    const limMb = memLimit / (1024 * 1024);
    const lim = limMb >= 1 ? String(Math.round(limMb)) : limMb.toFixed(1);
    parts.push(`Mem ${used}/${lim} MiB`);
  }
  const outLimit = Number(validation.stdout_limit_bytes);
  const outMax = Number(validation.max_stdout_bytes ?? 0);
  if (Number.isFinite(outLimit) && outLimit > 0 && Number.isFinite(outMax)) {
    parts.push(`Out ${(outMax / 1024).toFixed(1)} KiB`);
  }
  const cwSize = Number(validation.compiled_size_bytes);
  if (Number.isFinite(cwSize) && cwSize > 0) {
    parts.push(`.cwasm ${(cwSize / (1024 * 1024)).toFixed(2)} MiB`);
  }
  return parts.join(" • ");
}

/** Formats Glicko-2 rating transitions for completed series rows and headers. */
export function formatRatingDelta(before, after) {
  if (
    before == null ||
    after == null ||
    (typeof before === "string" && !before.trim()) ||
    (typeof after === "string" && !after.trim())
  ) {
    return "";
  }
  const b = Number(before);
  const a = Number(after);
  if (!Number.isFinite(b) || !Number.isFinite(a)) return "";
  const rb = Math.round(b);
  const ra = Math.round(a);
  const d = ra - rb;
  return `${rb} → ${ra} (${d >= 0 ? "+" : ""}${d})`;
}

/** Flips canonical Bot-A-stored league series into Bot B's perspective when viewing Bot B. */
export function normalizeSeriesForBot(series, viewedBotId) {
  if (!series) return null;
  const noGamesYet =
    series.games_completed != null && Number(series.games_completed) === 0;
  const isFlipped =
    series.mode === "league_1v1" &&
    series.opponent != null &&
    viewedBotId != null &&
    Number(series.opponent.bot_id) === Number(viewedBotId) &&
    Number(series.bot_id) !== Number(viewedBotId);
  if (isFlipped) {
    const rawMargin = Number(series.mean_margin || 0);
    return {
      isFlipped: true,
      displayBotName: series.opponent.bot_name,
      oppName: series.bot_name,
      oppPrt: series.bot_prt,
      wins: Number(series.bot_losses || 0),
      losses: Number(series.bot_wins || 0),
      draws: Number(series.draws || 0),
      score: noGamesYet ? null : 1.0 - Number(series.score_a || 0),
      meanMargin: rawMargin === 0 ? 0 : -rawMargin,
      ratingBefore: series.opponent.rating_before ?? null,
      ratingAfter: series.opponent.rating_after ?? null,
    };
  }
  const rawMargin = Number(series.mean_margin || 0);
  return {
    isFlipped: false,
    displayBotName: series.bot_name,
    oppName: series.opponent?.bot_name || null,
    oppPrt: series.opponent?.prt || null,
    wins: Number(series.bot_wins || 0),
    losses: Number(series.bot_losses || 0),
    draws: Number(series.draws || 0),
    score: noGamesYet ? null : Number(series.score_a || 0),
    meanMargin: rawMargin === 0 ? 0 : rawMargin,
    ratingBefore: series.rating_before ?? null,
    ratingAfter: series.rating_after ?? null,
  };
}

function fmtTier(t) {
  const s = String(t || "silver").toLowerCase();
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function fmtCategory(c) {
  const s = String(c || "algorithmic").toLowerCase();
  if (s === "llm") return "LLM";
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function fmtKind(k) {
  const s = String(k || "");
  if (s === "wasm_v1") return "WASM";
  if (s === "remote_api") return "Remote";
  if (s === "house_native") return "House";
  return s || "—";
}

function fmtMode(m) {
  const s = String(m || "");
  if (s === "calibration") return "Calibration";
  if (s === "league_1v1") return "1v1 League";
  if (s.startsWith("gauntlet_")) return `${fmtTier(s.slice(9))} Gauntlet`;
  return s || "Gauntlet";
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
  if (s === "queued") return "Queued";
  if (s === "in_progress") return "Live";
  if (s === "completed") return "Completed";
  if (s === "abandoned") return "Abandoned";
  if (s === "cancelled") return "Cancelled";
  if (s === "failed") return "Failed";
  return s || "—";
}

function fmtBotStatusBadge(bot) {
  const st = String(bot.status || "active");
  if (st === "pending_validation") {
    return `<span class="badge arena-pending-pill">Pending Validation</span>`;
  }
  if (st === "rejected") {
    const code = bot.reject_code ? `: ${escHtml(bot.reject_code)}` : "";
    return `<span class="badge badge-danger">Rejected${code}</span>`;
  }
  if (st === "retired") {
    return `<span class="badge arena-retired-pill">Retired</span>`;
  }
  return `<span class="badge badge-ok">Active</span>`;
}

export function resolveRecentSeriesViewBotId(series, userId) {
  if (Number(series?.user_id) === Number(userId)) return series.bot_id;
  return series?.opponent?.bot_id ?? series?.bot_id;
}

export function fmtWinnerBadge(game) {
  if (game.status !== "completed") {
    return `<span class="badge">${escHtml(fmtStatusLabel(game.status))}</span>`;
  }
  if (game.winner_empire == null) {
    const ff = game.forfeited ? ` <span class="badge badge-danger">Double Forfeit</span>` : "";
    return `<span class="badge badge-draw">Draw</span>${ff}`;
  }
  if (game.winner_empire === game.bot_empire_id) {
    const ff = game.forfeited ? ` <span class="badge badge-warn">Opp Forfeit</span>` : "";
    return `<span class="badge badge-ok">Win</span>${ff}`;
  }
  const ff = game.forfeited ? ` <span class="badge badge-danger">Forfeit</span>` : "";
  return `<span class="badge badge-danger">Loss</span>${ff}`;
}

export class ArenaModalController {
  constructor(
    root,
    { getAuthUser, onWatchGame, onOpenScoreGraph, onRequireAuth, onToast, onCopyText, onPlayVsBot }
  ) {
    this.root = root;
    this.getAuthUser = getAuthUser;
    this.onWatchGame = onWatchGame;
    this.onOpenScoreGraph = onOpenScoreGraph;
    this.onRequireAuth = onRequireAuth;
    this.onToast = onToast;
    this.onCopyText = onCopyText;
    this.onPlayVsBot = onPlayVsBot;
    this.workerEnabled = false;
    this.playableBotIds = new Set();

    this.tab = "leaderboard";
    this.seriesId = null;
    this.botProfileId = null;
    this.botProfileDetail = null;
    this.botProfileHideEmptyFailed = true;
    this.botProfileModeFilter = "all";
    this.seriesReturnBotId = null;
    this.division = "gauntlet";
    this.filterTier = "all";
    this.filterPrt = "all";
    this.filterCategory = "all";
    this.filterKind = "all";
    this.includeRetired = false;
    this.mobileFiltersOpen = false;

    this.leaderboardBots = [];
    this.replayStorageBytes = 0;
    this.myBots = [];
    this.myRecentSeries = [];
    this.myActiveSeriesId = null;
    this.seriesDetail = null;
    this.editingBotId = null;
    this.uploadingVersionBotId = null;
    this.loading = false;
    this.uploading = false;
    this.error = "";
    this.reqSeq = 0;
  }

  async open({ tab = null, seriesId = null, botId = null } = {}) {
    this.editingBotId = null;
    this.uploadingVersionBotId = null;
    this.error = "";
    if (botId != null) {
      this.botProfileId = Number(botId);
      this.seriesId = null;
      this.seriesReturnBotId = null;
      this.render();
      await this.loadBotProfile(this.botProfileId);
      return;
    }
    if (seriesId != null) {
      const nextSid = Number(seriesId);
      const keepReturn = nextSid === this.seriesId;
      this.seriesId = nextSid;
      if (!keepReturn) {
        this.botProfileId = null;
        this.seriesReturnBotId = null;
        this.tab = "leaderboard";
      }
      this.render();
      await this.loadSeries(this.seriesId);
      return;
    }
    this.seriesId = null;
    this.botProfileId = null;
    this.seriesReturnBotId = null;
    if (tab === "my_bots" || tab === "leaderboard") {
      this.tab = tab;
    }
    await this.refreshCurrentTab();
  }

  setErrorInline(msg) {
    this.error = msg || "";
    if (!this.root) return;
    let banner = this.root.querySelector("#arena-error-banner");
    if (!this.error) {
      banner?.remove();
      return;
    }
    if (!banner) {
      banner = document.createElement("div");
      banner.id = "arena-error-banner";
      banner.className = "auth-error-banner";
      banner.setAttribute("role", "alert");
      const topBar = this.root.querySelector(".arena-top-bar");
      if (topBar?.parentNode) topBar.after(banner);
      else this.root.prepend(banner);
    }
    banner.textContent = this.error;
  }

  async refreshCurrentTab() {
    if (this.seriesId != null) {
      await this.loadSeries(this.seriesId);
    } else if (this.botProfileId != null) {
      await this.loadBotProfile(this.botProfileId);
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
      const [res, playableRes] = await Promise.all([
        api.arenaLeaderboard({
          division: this.division,
          tier: this.division === "gauntlet" ? this.filterTier : "all",
          prt: this.filterPrt,
          category: this.filterCategory,
          kind: this.filterKind,
        }),
        api.arenaPlayableBots().catch(() => null),
      ]);
      if (seq !== this.reqSeq) return;
      this.leaderboardBots = res?.bots || [];
      this.replayStorageBytes = Number(res?.replay_storage_bytes || 0);
      if (playableRes) {
        this.workerEnabled = Boolean(playableRes.worker_enabled);
        this.playableBotIds = new Set((playableRes.bots || []).map((b) => Number(b.id)));
      }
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
      const res = await api.arenaListMyBots({ includeRetired: this.includeRetired });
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

  async loadBotProfile(botId) {
    const seq = ++this.reqSeq;
    this.loading = true;
    this.error = "";
    this.botProfileDetail = null;
    this.render();
    try {
      const [res, playableRes] = await Promise.all([
        api.arenaGetBot(botId),
        api.arenaPlayableBots().catch(() => null),
      ]);
      if (seq !== this.reqSeq) return;
      this.botProfileDetail = res;
      if (playableRes) {
        this.workerEnabled = Boolean(playableRes.worker_enabled);
        this.playableBotIds = new Set((playableRes.bots || []).map((b) => Number(b.id)));
      }
    } catch (err) {
      if (seq !== this.reqSeq) return;
      this.error = err.message || "Failed to load bot profile";
      this.botProfileDetail = null;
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
    this.seriesDetail = null;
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
    if (this.botProfileId != null) {
      this.root.innerHTML = this.renderBotProfileHtml();
      this.bindBotProfileEvents();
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
      ? `<div id="arena-error-banner" class="auth-error-banner" role="alert">${escHtml(this.error)}</div>`
      : "";

    const bodyHtml = this.tab === "my_bots" ? this.renderMyBotsHtml() : this.renderLeaderboardHtml();
    this.root.innerHTML = `${tabsHtml}${errHtml}${bodyHtml}`;
    this.bindMainEvents();
  }

  renderLeaderboardHtml() {
    const isLeague = this.division === "league_1v1";
    const divChips = DIVISIONS.map(
      (d) => `<button type="button" class="quick-chip ${this.division === d.id ? "active" : ""}" data-arena-division="${d.id}">${d.label}</button>`
    ).join("");
    const tierChips = TIERS.map(
      (t) => `<button type="button" class="quick-chip ${this.filterTier === t ? "active" : ""}" data-arena-tier="${t}">${t === "all" ? "All Tiers" : fmtTier(t)}</button>`
    ).join("");
    const kindChips = KINDS.filter((k) => !isLeague || k.id !== "remote_api")
      .map(
        (k) => `<button type="button" class="quick-chip ${this.filterKind === k.id ? "active" : ""}" data-arena-kind="${k.id}">${k.label}</button>`
      )
      .join("");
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
          const kindPill =
            b.kind === "house_native"
              ? `<span class="badge arena-house-pill">House</span>`
              : b.kind === "wasm_v1"
                ? `<span class="badge arena-wasm-pill">WASM</span>`
                : `<span class="badge arena-remote-pill">Remote</span>`;
          const provPill = b.provisional
            ? `<span class="badge arena-provisional-pill" title="Rating deviation ≥ 90">Prov</span>`
            : "";
          const targetSeries = b.active_series || b.latest_series;
          const livePill = b.active_series
            ? `<span class="badge arena-live-pill">Live ${b.active_series.games_completed}/${b.active_series.games_total}</span>`
            : "";
          const inspectBtn = targetSeries
            ? `<button type="button" class="btn btn-secondary btn-sm" data-arena-series="${targetSeries.id}">Inspect</button>`
            : `<button type="button" class="btn btn-secondary btn-sm" data-arena-bot="${b.id}">History</button>`;
          const playBtn =
            this.onPlayVsBot &&
            this.workerEnabled &&
            b.kind === "wasm_v1" &&
            this.playableBotIds.has(Number(b.id))
              ? `<button type="button" class="btn btn-primary btn-sm" data-arena-play-bot="${b.id}" data-arena-play-name="${escHtml(b.name)}">Play</button>`
              : "";
          return `
            <tr>
              <td class="mono">${idx + 1}</td>
              <td>
                <div class="arena-bot-name-cell">
                  <button type="button" class="arena-bot-link" data-arena-bot="${b.id}">${escHtml(b.name)}</button>
                  <span class="muted small-note mono">v${b.version}</span>
                  ${kindPill}
                  ${provPill}
                  ${livePill}
                </div>
              </td>
              <td>${escHtml(b.owner_username)}</td>
              <td class="mono">${escHtml(b.prt)}</td>
              <td>${escHtml(fmtCategory(b.category))}</td>
              ${isLeague ? "" : `<td><span class="arena-tier-badge arena-tier-${escHtml(String(b.current_tier || "silver").toLowerCase())}">${escHtml(fmtTier(b.current_tier))}</span></td>`}
              <td class="mono">${Math.round(b.rating_1v1)} <span class="muted small-note">±${Math.round(b.rd_1v1)}</span></td>
              <td class="mono">${b.series_played}</td>
              ${isLeague ? "" : `<td class="mono">${b.series_played > 0 ? fmtPct(b.best_series_score) : "—"}</td>`}
              ${isLeague ? "" : `<td class="mono">${b.series_played > 0 ? fmtMargin(b.best_margin) : "—"}</td>`}
              <td class="arena-action-cell"><div class="row-actions arena-row-actions">${playBtn}${inspectBtn}</div></td>
            </tr>
          `;
        })
        .join("");

      content = `
        <div class="arena-table-wrap">
          <table class="report-table arena-table arena-table-ranked">
            <thead>
              <tr>
                <th>#</th>
                <th>Bot</th>
                <th>Author</th>
                <th>PRT</th>
                <th>Type</th>
                ${isLeague ? "" : "<th>Tier</th>"}
                <th>Rating</th>
                <th>Series</th>
                ${isLeague ? "" : "<th>Best</th>"}
                ${isLeague ? "" : "<th>Margin</th>"}
                <th>Run</th>
              </tr>
            </thead>
            <tbody>${rows}</tbody>
          </table>
        </div>
      `;
    }

    const activeFilterCount =
      (this.filterTier !== "all" ? 1 : 0) +
      (this.filterKind !== "all" ? 1 : 0) +
      (this.filterCategory !== "all" ? 1 : 0) +
      (this.filterPrt !== "all" ? 1 : 0);
    const filterToggleLabel = activeFilterCount > 0 ? `Filters (${activeFilterCount})` : "Filters";
    return `
      <div class="panel-box arena-filters-box">
        <div class="arena-filter-row">
          <div class="quick-list" role="group" aria-label="Leaderboard Division">${divChips}</div>
          <button type="button" id="btn-arena-filters-toggle" class="btn btn-secondary btn-sm arena-filters-toggle" aria-expanded="${this.mobileFiltersOpen ? "true" : "false"}">${filterToggleLabel} ${this.mobileFiltersOpen ? "▴" : "▾"}</button>
        </div>
        <div class="arena-filters-secondary ${this.mobileFiltersOpen ? "open" : ""}">
          <div class="arena-filter-row">
            <label class="arena-prt-filter">
              <span class="muted small-note">PRT</span>
              <select id="arena-filter-prt" class="input-sm">${prtOpts}</select>
            </label>
          </div>
          ${
            isLeague
              ? ""
              : `<div class="arena-filter-row">
                   <div class="quick-list" role="group" aria-label="Filter by Tier">${tierChips}</div>
                 </div>`
          }
          <div class="arena-filter-row">
            <div class="quick-list" role="group" aria-label="Filter by Kind">${kindChips}</div>
            <div class="quick-list" role="group" aria-label="Filter by Category">${catChips}</div>
          </div>
          <div class="muted small-note">
            ${
              isLeague
                ? "1v1 League ranks active WASM bots and pinned house anchors by Glicko-2 rating (provisional when RD ≥ 90)."
                : "Gauntlet starts in Silver tier (vs Hard AI). Promote at ≥65%, demote at ≤30%."
            }
          </div>
        </div>
      </div>
      <div class="panel-box">
        ${this.leaderboardBots.length ? `<div class="muted small-note arena-swipe-hint">Swipe table horizontally to view rating &amp; actions →</div>` : ""}
        ${content}
      </div>
    `;
  }

  renderMyBotsHtml() {
    const user = this.getAuthUser();
    if (!user) {
      return `
        <div class="panel-box" style="text-align:center;padding:24px 16px;">
          <h3>Register or Upload Your Own AI</h3>
          <p class="muted small-note" style="max-width:480px;margin:8px auto 14px;">
            Sign in to upload sandboxed <code>wasm32-wasip1</code> bots for the automated 1v1 League, or register remote API bots via <code>sim_cli arena-bridge</code>.
          </p>
          <button type="button" id="btn-arena-signin" class="btn btn-primary">Sign In / Create Account</button>
        </div>
      `;
    }

    const editing =
      this.editingBotId != null
        ? this.myBots.find((b) => b.id === this.editingBotId) || null
        : null;
    const isEditingWasm = editing?.kind === "wasm_v1";
    const versionTarget =
      this.uploadingVersionBotId != null
        ? this.myBots.find((b) => b.id === this.uploadingVersionBotId) || null
        : null;

    const prtOptionsFor = (selected) =>
      STOCK_PRTS.map(
        (p) => `<option value="${p.code}" ${selected === p.code ? "selected" : ""}>${escHtml(p.label)}</option>`
      ).join("");
    const catOptionsFor = (selected) =>
      CATEGORIES.filter((c) => c.id !== "all")
        .map(
          (c) => `<option value="${c.id}" ${selected === c.id ? "selected" : ""}>${c.label}</option>`
        )
        .join("");

    const origin = globalThis.location?.origin || "http://localhost:8080";
    const remoteBot = this.myBots.find((b) => b.kind === "remote_api");
    const sampleBotId = remoteBot?.id ?? "<BOT_ID>";
    const bridgeCmd = `./target/debug/sim_cli arena-bridge --url ${origin} --token <YOUR_TOKEN> --bot-id ${sampleBotId} --cmd "python3 examples/arena_bots/python_starter/bot.py"`;

    const activeSeriesBanner =
      this.myActiveSeriesId != null
        ? `
        <div class="panel-box arena-active-banner row-between" style="gap:8px;flex-wrap:wrap;">
          <div>
            <strong>Active Interactive Series #${this.myActiveSeriesId}</strong>
            <span class="muted small-note"> — Only one active remote run per account at a time.</span>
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
          .map((b) => {
            const isWasm = b.kind === "wasm_v1";
            const canEdit = b.status === "active" || b.status === "pending_validation";
            const canRetire = b.status === "active" || b.status === "pending_validation";
            const canRunGauntlet = isWasm && b.status === "active";
            const canNewVersion = isWasm && Boolean(b.can_upload_version);
            const headroom = isWasm && b.validation ? formatHeadroomSummary(b.validation) : "";
            const headroomHtml = headroom
              ? `<div class="muted small-note mono arena-headroom-line">${escHtml(headroom)}</div>`
              : "";
            const kindPill = isWasm
              ? `<span class="badge arena-wasm-pill">WASM</span>`
              : `<span class="badge arena-remote-pill">Remote</span>`;
            const provPill = b.provisional
              ? `<span class="badge arena-provisional-pill">Prov</span>`
              : "";
            const actions = [];
            if (canRunGauntlet) {
              actions.push(`<button type="button" class="btn btn-primary btn-sm" data-arena-run-gauntlet="${b.id}">Run Gauntlet</button>`);
            }
            if (canNewVersion) {
              actions.push(`<button type="button" class="btn btn-secondary btn-sm" data-arena-new-version="${b.id}">New Version</button>`);
            }
            if (canEdit) {
              actions.push(`<button type="button" class="btn btn-secondary btn-sm" data-arena-edit-bot="${b.id}">Edit</button>`);
            }
            if (b.active_series) {
              actions.push(`<button type="button" class="btn btn-secondary btn-sm" data-arena-series="${b.active_series.id}">Live</button>`);
            }
            if (canRetire) {
              actions.push(`<button type="button" class="btn btn-danger btn-sm" data-arena-retire-bot="${b.id}">Retire</button>`);
            }
            return `
              <tr>
                <td>
                  <div class="arena-bot-name-cell">
                    <button type="button" class="arena-bot-link" data-arena-bot="${b.id}">${escHtml(b.name)}</button>
                    <span class="muted small-note mono">#${b.id} v${b.version}</span>
                    ${kindPill}
                    ${provPill}
                  </div>
                  ${headroomHtml}
                </td>
                <td>${fmtBotStatusBadge(b)}</td>
                <td class="mono">${escHtml(b.prt)}</td>
                <td><span class="arena-tier-badge arena-tier-${escHtml(String(b.current_tier || "silver").toLowerCase())}">${escHtml(fmtTier(b.current_tier))}</span></td>
                <td class="mono">${Math.round(b.rating_1v1)} ±${Math.round(b.rd_1v1)}</td>
                <td class="mono">${b.series_played}</td>
                <td class="arena-action-cell"><div class="row-actions arena-row-actions">${actions.join("")}</div></td>
              </tr>
            `;
          })
          .join("")
      : "";

    const recentRows = this.myRecentSeries.length
      ? this.myRecentSeries
          .map((s) => {
            const viewBotId = resolveRecentSeriesViewBotId(s, user.id);
            const norm = normalizeSeriesForBot(s, viewBotId);
            const deltaText = formatRatingDelta(norm.ratingBefore, norm.ratingAfter);
            const oppText = norm.oppName ? ` vs ${escHtml(norm.oppName)}` : "";
            const canCancel =
              s.runner === "worker" &&
              s.status === "queued" &&
              String(s.mode || "").startsWith("gauntlet_");
            return `
              <tr>
                <td class="mono">#${s.id}</td>
                <td>
                  <strong>${escHtml(norm.displayBotName)}</strong><span class="muted small-note">${oppText}</span>
                </td>
                <td><span class="badge">${escHtml(fmtMode(s.mode))}</span></td>
                <td>${escHtml(fmtStatusLabel(s.status))} ${s.ranked ? "" : `<span class="badge">Practice</span>`}</td>
                <td class="mono">${s.games_completed}/${s.games_total}</td>
                <td class="mono">${norm.wins}-${norm.losses}-${norm.draws}</td>
                <td class="mono">${norm.score != null && s.games_completed > 0 ? fmtPct(norm.score) : "—"}</td>
                <td class="mono small-note">${deltaText ? escHtml(deltaText) : "—"}</td>
                <td class="arena-action-cell">
                  <div class="row-actions arena-row-actions">
                    ${canCancel ? `<button type="button" class="btn btn-danger btn-sm" data-arena-cancel-series="${s.id}">Cancel</button>` : ""}
                    <button type="button" class="btn btn-secondary btn-sm" data-arena-series="${s.id}">Inspect</button>
                  </div>
                </td>
              </tr>
            `;
          })
          .join("")
      : "";

    return `
      ${activeSeriesBanner}
      <div class="panel-box">
        <div class="row-between" style="gap:8px;flex-wrap:wrap;margin-bottom:8px;">
          <h3 style="margin:0;">${versionTarget ? `Upload New Version for ${escHtml(versionTarget.name)} (Lineage #${versionTarget.lineage_id ?? versionTarget.id})` : "Upload WASM Bot (1v1 League + Gauntlet)"}</h3>
          ${versionTarget ? `<button type="button" id="btn-arena-cancel-version" class="btn btn-secondary btn-sm">Cancel Version</button>` : ""}
        </div>
        <form id="arena-wasm-form" class="arena-wasm-form">
          ${
            versionTarget
              ? `<div class="muted small-note">Inherits name &amp; category from <strong>${escHtml(versionTarget.name)}</strong>. Starts fresh at 1500 ±350 and retires the previous active version after validation passes.</div>`
              : `<label>
                   <span>Bot Name</span>
                   <input id="arena-wasm-name" type="text" minlength="2" maxlength="32" required placeholder="e.g. OrbitWasm" />
                 </label>
                 <label>
                   <span>Category</span>
                   <select id="arena-wasm-category">${catOptionsFor("algorithmic")}</select>
                 </label>`
          }
          <label>
            <span>Stock PRT</span>
            <select id="arena-wasm-prt">${prtOptionsFor(versionTarget?.prt || "Joat")}</select>
          </label>
          <label>
            <span>Module (.wasm ≤ 4 MiB)</span>
            <input id="arena-wasm-file" type="file" accept=".wasm,application/wasm" required />
          </label>
          <div class="arena-bot-form-submit">
            <button type="submit" class="btn btn-primary btn-sm" ${this.uploading ? "disabled" : ""}>${this.uploading ? "Uploading…" : versionTarget ? "Upload Version" : "Upload WASM Bot"}</button>
          </div>
        </form>
        <div class="muted small-note" style="margin-top:6px;">
          Max 2 active/pending WASM lineages per account, 10 uploads/24 h. Modules execute on an isolated worker VM (<code>wasm32-wasip1</code>, zero FS/network/env).
        </div>
      </div>

      <div class="panel-box">
        <div class="row-between" style="gap:8px;flex-wrap:wrap;margin-bottom:8px;">
          <h3 style="margin:0;">${editing ? `Update ${isEditingWasm ? "WASM " : ""}Bot #${editing.id}` : "Register Remote API Bot"}</h3>
          ${editing ? `<button type="button" id="btn-arena-cancel-edit" class="btn btn-secondary btn-sm">Cancel Edit</button>` : ""}
        </div>
        <form id="arena-bot-form" class="arena-bot-form">
          <label>
            <span>Bot Name</span>
            <input id="arena-bot-name" type="text" minlength="2" maxlength="32" required placeholder="e.g. OrbitMind" value="${escHtml(editing?.name || "")}" />
          </label>
          <label>
            <span>Stock PRT${isEditingWasm ? " (locked for WASM)" : ""}</span>
            <select id="arena-bot-prt" ${isEditingWasm ? "disabled" : ""}>${prtOptionsFor(editing?.prt || "Joat")}</select>
          </label>
          <label>
            <span>Category</span>
            <select id="arena-bot-category">${catOptionsFor(editing?.category || "algorithmic")}</select>
          </label>
          <div class="arena-bot-form-submit">
            <button type="submit" class="btn btn-primary btn-sm">${editing ? "Save Changes" : "Register Remote Bot"}</button>
          </div>
        </form>
      </div>

      <div class="panel-box">
        <div class="row-between" style="gap:8px;flex-wrap:wrap;margin-bottom:8px;">
          <h3 style="margin:0;">Your Bots</h3>
          <label class="arena-check-label small-note muted">
            <input id="arena-show-retired" type="checkbox" ${this.includeRetired ? "checked" : ""} />
            <span>Show Retired</span>
          </label>
        </div>
        ${
          this.loading && !this.myBots.length
            ? `<div class="muted">Loading your bots…</div>`
            : this.myBots.length
              ? `
                <div class="arena-table-wrap">
                  <table class="report-table arena-table">
                    <thead>
                      <tr><th>Bot</th><th>Status</th><th>PRT</th><th>Tier</th><th>Rating</th><th>Series</th><th>Actions</th></tr>
                    </thead>
                    <tbody>${botRows}</tbody>
                  </table>
                </div>
              `
              : `<div class="muted small-note">No bots yet. Upload a <code>.wasm</code> bot or register a remote bot above.</div>`
        }
      </div>

      <div class="panel-box">
        <div class="row-between" style="gap:8px;flex-wrap:wrap;margin-bottom:6px;">
          <h3 style="margin:0;">Run Remote Bot via CLI Bridge</h3>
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
                    <tr><th>ID</th><th>Matchup</th><th>Mode</th><th>Status</th><th>Games</th><th>W-L-D</th><th>Score</th><th>Rating Δ</th><th></th></tr>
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

  renderBotProfileHtml() {
    const backLabel = this.tab === "my_bots" ? "My Bots" : "Leaderboard";
    const backBar = `
      <div class="row-between arena-top-bar">
        <button type="button" id="btn-arena-profile-back" class="btn btn-secondary btn-sm">← Back to ${backLabel}</button>
        <button type="button" id="btn-arena-refresh" class="btn btn-secondary btn-sm">Refresh</button>
      </div>
    `;
    const errHtml = this.error
      ? `<div id="arena-error-banner" class="auth-error-banner" role="alert">${escHtml(this.error)}</div>`
      : "";
    if (this.loading && !this.botProfileDetail) {
      return `${backBar}${errHtml}<div class="panel-box muted">Loading bot #${this.botProfileId}…</div>`;
    }
    const bot = this.botProfileDetail?.bot;
    if (!bot) {
      return `${backBar}${errHtml}<div class="panel-box muted">Bot not found.</div>`;
    }
    const lineage = Array.isArray(this.botProfileDetail?.lineage)
      ? this.botProfileDetail.lineage
      : [];
    const recentSeries = Array.isArray(this.botProfileDetail?.recent_series)
      ? this.botProfileDetail.recent_series
      : [];
    const { visible, hiddenEmptyCount } = filterBotSeriesHistory(recentSeries, {
      hideEmptyFailed: this.botProfileHideEmptyFailed,
      modeFilter: this.botProfileModeFilter,
    });
    const headroom = bot.kind === "wasm_v1" && bot.validation ? formatHeadroomSummary(bot.validation) : "";
    const kindPill =
      bot.kind === "house_native"
        ? `<span class="badge arena-house-pill">House</span>`
        : bot.kind === "wasm_v1"
          ? `<span class="badge arena-wasm-pill">WASM</span>`
          : `<span class="badge arena-remote-pill">Remote</span>`;
    const provPill = bot.provisional
      ? `<span class="badge arena-provisional-pill">Prov</span>`
      : "";
    const lineageHtml =
      lineage.length > 1
        ? `<div class="arena-filter-row" style="margin-top:8px;">
             <span class="muted small-note">Versions:</span>
             <div class="quick-list" role="group" aria-label="Bot Lineage Versions">
               ${lineage
                 .map(
                   (e) =>
                     `<button type="button" class="quick-chip ${Number(e.id) === Number(bot.id) ? "active" : ""}" data-arena-bot="${e.id}">v${e.version} (${escHtml(e.prt)})</button>`
                 )
                 .join("")}
             </div>
           </div>`
        : "";
    const modeChips = [
      { id: "all", label: "All" },
      { id: "league_1v1", label: "1v1 League" },
      { id: "gauntlet", label: "Gauntlet" },
    ]
      .map(
        (m) =>
          `<button type="button" class="quick-chip ${this.botProfileModeFilter === m.id ? "active" : ""}" data-arena-profile-mode="${m.id}">${m.label}</button>`
      )
      .join("");

    let historyHtml = "";
    if (!visible.length && hiddenEmptyCount > 0) {
      historyHtml = `<div class="muted small-note" style="padding:10px 4px;">
        ${hiddenEmptyCount} empty failed/cancelled run${hiddenEmptyCount === 1 ? "" : "s"} hidden —
        <button type="button" id="btn-arena-profile-show-all" class="btn btn-secondary btn-sm" style="margin-left:6px;">Show all</button>
      </div>`;
    } else if (!visible.length) {
      historyHtml = `<div class="muted small-note" style="padding:10px 4px;">No matching series recorded yet.</div>`;
    } else {
      const rows = visible
        .map((s) => {
          const norm = normalizeSeriesForBot(s, bot.id);
          const deltaText = formatRatingDelta(norm.ratingBefore, norm.ratingAfter);
          const oppText = norm.oppName
            ? `vs ${escHtml(norm.oppName)}${norm.oppPrt ? ` (${escHtml(norm.oppPrt)})` : ""}`
            : fmtMode(s.mode);
          return `
            <tr>
              <td class="mono">#${s.id}</td>
              <td><span class="badge">${escHtml(fmtMode(s.mode))}</span></td>
              <td>${oppText}</td>
              <td>${escHtml(fmtStatusLabel(s.status))}</td>
              <td class="mono">${s.games_completed}/${s.games_total}</td>
              <td class="mono">${norm.wins}-${norm.losses}-${norm.draws}</td>
              <td class="mono">${norm.score != null && s.games_completed > 0 ? fmtPct(norm.score) : "—"}</td>
              <td class="mono">${s.games_completed > 0 ? fmtMargin(norm.meanMargin) : "—"}</td>
              <td class="mono small-note">${deltaText ? escHtml(deltaText) : "—"}</td>
              <td class="arena-action-cell">
                <button type="button" class="btn btn-secondary btn-sm" data-arena-profile-series="${s.id}">Inspect</button>
              </td>
            </tr>
          `;
        })
        .join("");
      historyHtml = `
        <div class="arena-table-wrap">
          <table class="report-table arena-table">
            <thead>
              <tr><th>ID</th><th>Mode</th><th>Opponent</th><th>Status</th><th>Games</th><th>W-L-D</th><th>Score</th><th>Margin</th><th>Rating Δ</th><th></th></tr>
            </thead>
            <tbody>${rows}</tbody>
          </table>
        </div>
      `;
    }

    return `
      ${backBar}
      ${errHtml}
      <div class="panel-box arena-series-header">
        <div class="row-between" style="gap:10px;flex-wrap:wrap;">
          <div class="row-actions" style="gap:8px;flex-wrap:wrap;">
            <h3 style="margin:0;">${escHtml(bot.name)}</h3>
            <span class="muted small-note mono">v${bot.version}</span>
            ${kindPill}
            ${fmtBotStatusBadge(bot)}
            ${provPill}
          </div>
          <span class="muted small-note">Author: ${escHtml(bot.owner_username)} • ${escHtml(bot.prt)} • ${escHtml(fmtCategory(bot.category))}</span>
          ${
            this.onPlayVsBot &&
            this.workerEnabled &&
            bot.kind === "wasm_v1" &&
            this.playableBotIds.has(Number(bot.id))
              ? `<button type="button" class="btn btn-primary btn-sm" data-arena-play-bot="${bot.id}" data-arena-play-name="${escHtml(bot.name)}">Play vs Bot</button>`
              : ""
          }
        </div>
        <div class="arena-series-stats mono">
          <span>Rating: <strong>${Math.round(bot.rating_1v1)} ±${Math.round(bot.rd_1v1)}</strong></span>
          <span>Tier: <span class="arena-tier-badge arena-tier-${escHtml(String(bot.current_tier || "silver").toLowerCase())}">${escHtml(fmtTier(bot.current_tier))}</span></span>
          <span>Series: <strong>${bot.series_played}</strong></span>
          ${bot.series_played > 0 ? `<span>Best: <strong>${fmtPct(bot.best_series_score)}</strong></span>` : ""}
        </div>
        ${headroom ? `<div class="muted small-note mono arena-headroom-line">${escHtml(headroom)}</div>` : ""}
        ${lineageHtml}
      </div>
      <div class="panel-box">
        <div class="row-between" style="gap:8px;flex-wrap:wrap;margin-bottom:8px;">
          <div class="quick-list" role="group" aria-label="Filter Match History Mode">${modeChips}</div>
          <label class="arena-check-label small-note muted">
            <input id="arena-profile-hide-empty" type="checkbox" ${this.botProfileHideEmptyFailed ? "checked" : ""} />
            <span>Hide 0-game failed/cancelled (${hiddenEmptyCount})</span>
          </label>
        </div>
        ${historyHtml}
      </div>
    `;
  }

  renderSeriesDetailHtml() {
    const backLabel =
      this.seriesReturnBotId != null
        ? "Bot Profile"
        : this.tab === "my_bots"
          ? "My Bots"
          : "Leaderboard";
    const backBar = `
      <div class="row-between arena-top-bar">
        <button type="button" id="btn-arena-back" class="btn btn-secondary btn-sm">← Back to ${backLabel}</button>
        <button type="button" id="btn-arena-refresh" class="btn btn-secondary btn-sm">Refresh</button>
      </div>
    `;
    const errHtml = this.error
      ? `<div id="arena-error-banner" class="auth-error-banner" role="alert">${escHtml(this.error)}</div>`
      : "";
    if (this.loading && !this.seriesDetail) {
      return `${backBar}${errHtml}<div class="panel-box muted">Loading series #${this.seriesId}…</div>`;
    }
    if (!this.seriesDetail?.series) {
      return `${backBar}${errHtml}<div class="panel-box muted">Series not found.</div>`;
    }

    const s = this.seriesDetail.series;
    const games = this.seriesDetail.games || [];
    const isLeague = s.mode === "league_1v1" && s.opponent != null;
    const botALink = `<button type="button" class="arena-bot-link" data-arena-bot="${s.bot_id}">${escHtml(s.bot_name)}</button>`;
    const botBLink =
      isLeague && s.opponent?.bot_id != null
        ? `<button type="button" class="arena-bot-link" data-arena-bot="${s.opponent.bot_id}">${escHtml(s.opponent.bot_name)}</button>`
        : isLeague
          ? `<strong>${escHtml(s.opponent.bot_name)}</strong>`
          : "";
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

    const ratingADelta = formatRatingDelta(s.rating_before, s.rating_after);
    const ratingBDelta = isLeague
      ? formatRatingDelta(s.opponent.rating_before, s.opponent.rating_after)
      : "";

    const oppHeader = isLeague
      ? `<div class="arena-vs-banner">
           <div>
             ${botALink} <span class="muted small-note mono">(${escHtml(s.bot_prt)})</span>
             ${ratingADelta ? `<span class="badge mono">${escHtml(ratingADelta)}</span>` : ""}
           </div>
           <span class="muted small-note">vs</span>
           <div>
             ${botBLink} <span class="muted small-note mono">(${escHtml(s.opponent.prt)})</span>
             <span class="badge">${escHtml(fmtKind(s.opponent.kind))}</span>
             ${ratingBDelta ? `<span class="badge mono">${escHtml(ratingBDelta)}</span>` : ""}
           </div>
         </div>`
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
            const faultCountText =
              Number(g.fault_count || 0) > 0 || Number(g.opp_fault_count || 0) > 0
                ? `${Number(g.fault_count || 0)} / ${Number(g.opp_fault_count || 0)}`
                : "0";
            const faultEventsHtml = Array.isArray(g.fault_events) && g.fault_events.length
              ? `<div class="arena-fault-events">${g.fault_events
                  .slice(0, 6)
                  .map(
                    (ev) =>
                      `<span class="badge badge-danger mono">E${ev.empire_id} Yr ${ev.year} ${escHtml(ev.code)}</span>`
                  )
                  .join("")}${g.fault_events.length > 6 ? `<span class="muted small-note">+${g.fault_events.length - 6} more</span>` : ""}</div>`
              : "";
            return `
              <tr>
                <td class="mono">G${g.game_index + 1}</td>
                <td class="mono">E${g.bot_empire_id}</td>
                <td>${fmtWinnerBadge(g)}${faultEventsHtml}</td>
                <td class="mono">${g.status === "completed" ? `Yr ${g.final_year}` : "—"}</td>
                <td class="mono">${g.status === "completed" ? `${g.bot_score.toLocaleString()} vs ${g.opp_score.toLocaleString()}` : "—"}</td>
                <td class="mono">${g.status === "completed" ? `${g.bot_planets} / ${g.opp_planets}` : "—"}</td>
                <td class="mono">${faultCountText}</td>
                <td class="arena-action-cell"><div class="row-actions arena-row-actions">${actions.join("")}</div></td>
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
                  <tr><th>Game</th><th>Seat</th><th>Result</th><th>End</th><th>Score (Bot A vs B)</th><th>Planets</th><th>Faults</th><th>Replay</th></tr>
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
            <h3 style="margin:0;">Series #${s.id}: ${botALink}${isLeague ? ` vs ${botBLink}` : ""}</h3>
            <span class="badge">${escHtml(fmtMode(s.mode))}</span>
            <span class="badge">${escHtml(s.runner === "worker" ? "Worker" : "Remote")}</span>
            <span class="badge ${s.status === "in_progress" ? "arena-live-pill" : s.status === "queued" ? "arena-pending-pill" : ""}">${escHtml(fmtStatusLabel(s.status))}</span>
            ${s.ranked ? `<span class="badge">Ranked</span>` : `<span class="badge">Practice</span>`}
            ${promoBadge}
          </div>
          <span class="muted small-note">Author: ${escHtml(s.owner_username)} • ${escHtml(s.bot_prt)} • ${escHtml(fmtCategory(s.bot_category))}</span>
        </div>
        ${oppHeader}
        <div class="arena-series-stats mono">
          <span>Games: <strong>${s.games_completed}/${s.games_total}</strong></span>
          <span>W-L-D: <strong>${s.bot_wins}-${s.bot_losses}-${s.draws}</strong></span>
          <span>Score: <strong>${s.games_completed > 0 ? fmtPct(s.score_a) : "—"}</strong></span>
          <span>Mean Margin: <strong>${s.games_completed > 0 ? fmtMargin(s.mean_margin) : "—"}</strong></span>
          ${!isLeague && ratingADelta ? `<span>Rating: <strong>${escHtml(ratingADelta)}</strong></span>` : ""}
          <span>Turn Cap: <strong>${s.max_turns}</strong></span>
        </div>
        <div class="muted small-note">
          ${isLeague ? `All games, scores, and Win/Loss badges below are shown from <strong>${escHtml(s.bot_name)}</strong>'s (Bot A) seat. ` : ""}Mirrored-pair anti-lookahead lock: map replays unlock as soon as both games in a pair complete.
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
        this.botProfileId = null;
        this.seriesReturnBotId = null;
        this.editingBotId = null;
        this.uploadingVersionBotId = null;
        this.refreshCurrentTab();
      })
    );
    this.root.querySelector("#btn-arena-refresh")?.addEventListener("click", () => {
      this.refreshCurrentTab();
    });
    this.root.querySelector("#btn-arena-filters-toggle")?.addEventListener("click", () => {
      this.mobileFiltersOpen = !this.mobileFiltersOpen;
      this.render();
    });
    this.root.querySelectorAll("[data-arena-division]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const next = btn.dataset.arenaDivision || "gauntlet";
        if (next === this.division) return;
        this.division = next;
        if (next === "league_1v1" && this.filterKind === "remote_api") {
          this.filterKind = "all";
        }
        this.loadLeaderboard();
      })
    );
    this.root.querySelectorAll("[data-arena-tier]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.filterTier = btn.dataset.arenaTier || "all";
        this.loadLeaderboard();
      })
    );
    this.root.querySelectorAll("[data-arena-kind]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.filterKind = btn.dataset.arenaKind || "all";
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
    this.root.querySelector("#arena-show-retired")?.addEventListener("change", (e) => {
      this.includeRetired = Boolean(e.target.checked);
      this.loadMyBots();
    });
    this.root.querySelectorAll("[data-arena-refresh]").forEach((btn) =>
      btn.addEventListener("click", () => this.refreshCurrentTab())
    );
    this.root.querySelectorAll("[data-arena-play-bot]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const bid = Number(btn.dataset.arenaPlayBot);
        if (!Number.isInteger(bid) || bid <= 0) return;
        this.onPlayVsBot?.({
          id: bid,
          name: btn.dataset.arenaPlayName || `Bot #${bid}`,
        });
      })
    );
    this.root.querySelectorAll("[data-arena-series]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const sid = Number(btn.dataset.arenaSeries);
        if (!Number.isInteger(sid) || sid <= 0) return;
        this.seriesReturnBotId = null;
        this.seriesId = sid;
        this.loadSeries(sid);
      })
    );
    this.root.querySelectorAll("[data-arena-bot]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const bid = Number(btn.dataset.arenaBot);
        if (!Number.isInteger(bid) || bid <= 0) return;
        this.seriesId = null;
        this.seriesDetail = null;
        this.seriesReturnBotId = null;
        this.botProfileId = bid;
        this.loadBotProfile(bid);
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
    this.root.querySelectorAll("[data-arena-new-version]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.uploadingVersionBotId = Number(btn.dataset.arenaNewVersion) || null;
        this.render();
      })
    );
    this.root.querySelector("#btn-arena-cancel-version")?.addEventListener("click", () => {
      this.uploadingVersionBotId = null;
      this.render();
    });
    this.root.querySelectorAll("[data-arena-retire-bot]").forEach((btn) =>
      btn.addEventListener("click", async () => {
        if (!armTwoClickConfirm(btn, "Confirm Retire")) return;
        const bid = Number(btn.dataset.arenaRetireBot);
        try {
          await api.arenaRetireBot(bid);
          if (this.editingBotId === bid) this.editingBotId = null;
          if (this.uploadingVersionBotId === bid) this.uploadingVersionBotId = null;
          this.onToast?.(`Retired bot #${bid}.`);
          if (this.tab === "my_bots" && this.seriesId == null) {
            await this.loadMyBots();
          }
        } catch (err) {
          this.onToast?.(`Retire failed: ${err.message}`, true);
        }
      })
    );
    this.root.querySelectorAll("[data-arena-run-gauntlet]").forEach((btn) =>
      btn.addEventListener("click", async () => {
        if (btn.disabled) return;
        btn.disabled = true;
        const bid = Number(btn.dataset.arenaRunGauntlet);
        try {
          const res = await api.arenaStartRun({ bot_id: bid });
          this.onToast?.(`Queued worker Gauntlet #${res.series_id} (${res.tier}).`);
          if (this.tab === "my_bots" && this.seriesId == null) {
            await this.loadMyBots();
          }
        } catch (err) {
          this.onToast?.(`Start Gauntlet failed: ${err.message}`, true);
        } finally {
          if (btn.isConnected) btn.disabled = false;
        }
      })
    );
    this.root.querySelectorAll("[data-arena-cancel-series]").forEach((btn) =>
      btn.addEventListener("click", async () => {
        if (!armTwoClickConfirm(btn, "Confirm Cancel")) return;
        const sid = Number(btn.dataset.arenaCancelSeries);
        try {
          await api.arenaAbandonRun(sid);
          this.onToast?.(`Cancelled queued Gauntlet #${sid}.`);
          if (this.tab === "my_bots" && this.seriesId == null) {
            await this.loadMyBots();
          }
        } catch (err) {
          this.onToast?.(`Cancel failed: ${err.message}`, true);
        }
      })
    );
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
          if (this.tab === "my_bots" && this.seriesId == null) {
            await this.loadMyBots();
          }
        } catch (err) {
          this.onToast?.(`Abandon failed: ${err.message}`, true);
        }
      });
    }
    this.root.querySelector("#arena-wasm-form")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      if (this.uploading) return;
      const form = e.currentTarget;
      const submitBtn = form.querySelector('button[type="submit"]');
      const prevBtnText = submitBtn?.textContent || "";
      const fileInput = this.root.querySelector("#arena-wasm-file");
      const file = fileInput?.files?.[0];
      if (!file) {
        this.setErrorInline("Select a .wasm file to upload.");
        return;
      }
      const versionBotId = this.uploadingVersionBotId;
      const prt = this.root.querySelector("#arena-wasm-prt")?.value || "Joat";
      const name = this.root.querySelector("#arena-wasm-name")?.value?.trim() || "";
      const category = this.root.querySelector("#arena-wasm-category")?.value || "algorithmic";
      const idempotencyKey = globalThis.crypto?.randomUUID?.() || null;

      this.uploading = true;
      this.setErrorInline("");
      if (submitBtn) {
        submitBtn.disabled = true;
        submitBtn.textContent = "Uploading…";
      }
      try {
        let headerBuf;
        try {
          headerBuf = new Uint8Array(await file.slice(0, 8).arrayBuffer());
        } catch {
          this.setErrorInline("Could not read the selected .wasm file. Please re-select it.");
          return;
        }
        const check = validateWasmFileClient(file.size, headerBuf);
        if (!check.ok) {
          this.setErrorInline(check.error);
          return;
        }
        if (versionBotId != null) {
          const bot = await api.arenaUploadWasmVersion(versionBotId, { prt, file, idempotencyKey });
          this.onToast?.(`Uploaded "${bot.name}" v${bot.version} — pending validation.`);
          if (this.uploadingVersionBotId === versionBotId) {
            this.uploadingVersionBotId = null;
          }
        } else {
          const bot = await api.arenaUploadWasmBot({ name, prt, category, file, idempotencyKey });
          this.onToast?.(`Uploaded "${bot.name}" — pending validation.`);
        }
        this.error = "";
        this.uploading = false;
        if (this.tab === "my_bots" && this.seriesId == null) {
          await this.loadMyBots();
        }
      } catch (err) {
        this.setErrorInline(err.message || "Failed to upload WASM bot");
      } finally {
        this.uploading = false;
        if (submitBtn?.isConnected) {
          submitBtn.disabled = false;
          submitBtn.textContent = prevBtnText;
        }
      }
    });
    this.root.querySelector("#arena-bot-form")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      const name = this.root.querySelector("#arena-bot-name")?.value?.trim() || "";
      const category = this.root.querySelector("#arena-bot-category")?.value || "algorithmic";
      const editing =
        this.editingBotId != null
          ? this.myBots.find((b) => b.id === this.editingBotId) || null
          : null;
      const payload = { name, category };
      if (editing) {
        payload.bot_id = editing.id;
        if (editing.kind !== "wasm_v1") {
          payload.prt = this.root.querySelector("#arena-bot-prt")?.value || editing.prt;
        }
      } else {
        payload.prt = this.root.querySelector("#arena-bot-prt")?.value || "Joat";
      }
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
        this.setErrorInline(err.message || "Failed to save bot");
      }
    });
  }

  bindBotProfileEvents() {
    this.root.querySelector("#btn-arena-profile-back")?.addEventListener("click", () => {
      this.botProfileId = null;
      this.botProfileDetail = null;
      this.seriesReturnBotId = null;
      this.refreshCurrentTab();
    });
    this.root.querySelector("#btn-arena-refresh")?.addEventListener("click", () => {
      if (this.botProfileId != null) this.loadBotProfile(this.botProfileId);
    });
    this.root.querySelectorAll("[data-arena-bot]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const bid = Number(btn.dataset.arenaBot);
        if (!Number.isInteger(bid) || bid <= 0 || bid === this.botProfileId) return;
        this.botProfileId = bid;
        this.loadBotProfile(bid);
      })
    );
    this.root.querySelectorAll("[data-arena-profile-mode]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.botProfileModeFilter = btn.dataset.arenaProfileMode || "all";
        this.render();
      })
    );
    this.root.querySelector("#arena-profile-hide-empty")?.addEventListener("change", (e) => {
      this.botProfileHideEmptyFailed = Boolean(e.target.checked);
      this.render();
    });
    this.root.querySelector("#btn-arena-profile-show-all")?.addEventListener("click", () => {
      this.botProfileHideEmptyFailed = false;
      this.render();
    });
    this.root.querySelectorAll("[data-arena-play-bot]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const bid = Number(btn.dataset.arenaPlayBot);
        if (!Number.isInteger(bid) || bid <= 0) return;
        this.onPlayVsBot?.({
          id: bid,
          name: btn.dataset.arenaPlayName || `Bot #${bid}`,
        });
      })
    );
    this.root.querySelectorAll("[data-arena-profile-series]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const sid = Number(btn.dataset.arenaProfileSeries);
        if (!Number.isInteger(sid) || sid <= 0) return;
        this.seriesReturnBotId = this.botProfileId;
        this.seriesId = sid;
        this.loadSeries(sid);
      })
    );
  }

  bindSeriesEvents() {
    this.root.querySelector("#btn-arena-back")?.addEventListener("click", () => {
      const retBotId = this.seriesReturnBotId;
      this.seriesId = null;
      this.seriesDetail = null;
      this.seriesReturnBotId = null;
      if (retBotId != null) {
        this.botProfileId = retBotId;
        this.loadBotProfile(retBotId);
        return;
      }
      this.refreshCurrentTab();
    });
    this.root.querySelector("#btn-arena-refresh")?.addEventListener("click", () => {
      if (this.seriesId != null) this.loadSeries(this.seriesId);
    });
    this.root.querySelectorAll("[data-arena-bot]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const bid = Number(btn.dataset.arenaBot);
        if (!Number.isInteger(bid) || bid <= 0) return;
        this.seriesId = null;
        this.seriesDetail = null;
        this.seriesReturnBotId = null;
        this.botProfileId = bid;
        this.loadBotProfile(bid);
      })
    );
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
