import {
  chartIconSvg,
  computeScoreChartSeries,
  escHtml,
  extractEmpireScoreMetric,
  isPhoneLayout,
  SCORE_CHART_METRICS,
} from "./api.js";
import { empireColor, formatCompactMass, formatCompactPop } from "./starmap.js";

function formatMetricVal(val, metricKey, compact = false) {
  const n = Number(val || 0);
  if (metricKey === "fleet_kt" || metricKey === "annual_mining_kt") {
    return compact ? formatCompactMass(n) : `${n.toLocaleString()} kT`;
  }
  if (compact) {
    if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
    if (n >= 10_000) return `${Math.round(n / 1000)}k`;
    if (n >= 1000) return `${(n / 1000).toFixed(1)}k`;
  }
  return n.toLocaleString();
}

export class VictoryModalController {
  constructor(bodyEl, callbacks = {}) {
    this.bodyEl = bodyEl;
    this.callbacks = callbacks;
    this.data = null;
    this.activeTab = "graphs";
    this.metricKey = "fleet_kt";
    this.hiddenEmpires = new Set();
    this.hoverIndex = null;
    this.isMultiplayer = false;
    this.arenaContext = null;
  }

  setLoading(gameName = "") {
    if (!this.bodyEl) return;
    this.bodyEl.innerHTML = `<div class="panel-box muted">Loading Galactic Score &amp; Power Graphs${gameName ? ` for ${escHtml(gameName)}` : ""}...</div>`;
  }

  open(scoreData, { focusVictoryTab = false, isMultiplayer = false, arenaContext = null } = {}) {
    this.data = scoreData;
    this.isMultiplayer = Boolean(isMultiplayer);
    this.arenaContext = arenaContext || null;
    this.hiddenEmpires.clear();
    this.hoverIndex = null;
    if (focusVictoryTab) {
      this.activeTab = "graphs";
      this.metricKey = "fleet_kt";
    }
    this.render();
  }

  render() {
    const d = this.data;
    if (!this.bodyEl || !d) return;

    const pts = d.points || [];
    const lastPt = pts[pts.length - 1] || null;
    const firstYear = pts[0]?.year ?? 2400;
    const lastYear = lastPt?.year ?? firstYear;
    const turnSpan = Math.max(0, pts.length - 1);
    const latestByEmp = new Map((lastPt?.empires || []).map((s) => [s.empire_id, s]));

    const ranked = [...(d.empires || [])]
      .map((emp) => ({
        emp,
        stat: latestByEmp.get(emp.id) || {
          empire_id: emp.id,
          planets: 0,
          starbases: 0,
          population: 0,
          annual_resources: 0,
          annual_mining_kt: 0,
          tech_levels: 0,
          unarmed_ships: 0,
          escort_ships: 0,
          capital_ships: 0,
          fleet_kt: 0,
          score: 0,
        },
      }))
      .sort((a, b) => (b.stat.score || 0) - (a.stat.score || 0) || a.emp.id - b.emp.id);

    let humanRankIdx = ranked.findIndex((r) => r.emp.id === d.human_empire_id);
    if (humanRankIdx < 0) humanRankIdx = ranked.findIndex((r) => r.emp.is_human);
    const humanRank = humanRankIdx >= 0 ? humanRankIdx + 1 : 1;
    const humanEntry = ranked[humanRankIdx] || ranked[0] || null;
    const humanScore = humanEntry?.stat?.score || 0;
    const wt = d.war_totals || {};
    const kdTxt =
      wt.friendly_kt_lost > 0
        ? `${(wt.enemy_kt_lost / wt.friendly_kt_lost).toFixed(1)}× kT`
        : wt.enemy_kt_lost > 0
          ? "Flawless"
          : "—";

    const bannerHtml = this.renderHeroBanner(d, {
      firstYear,
      lastYear,
      turnSpan,
      humanRank,
      totalEmpires: ranked.length,
      humanEntry,
      humanScore,
      kdTxt,
      ranked,
    });

    const pastToggleHtml = d.is_past_turn
      ? `<button type="button" class="quick-chip ${d.full_branch ? "active" : ""}" data-vic-toggle-full="${d.full_branch ? "0" : "1"}" title="Toggle between active checked-out turn snapshot and full branch history">
          ${d.full_branch ? `Full Branch (to Yr ${d.branch_tip_year}) • Scope to Yr ${lastYear}` : `Viewing Yr ${lastYear} • Show Future to Yr ${d.branch_tip_year}`}
        </button>`
      : "";

    const tabsHtml = `
      <div class="row-between" style="flex-wrap:wrap;gap:8px;margin-bottom:10px;">
        <div class="quick-list">
          <button type="button" class="quick-chip ${this.activeTab === "graphs" ? "active" : ""}" data-vic-tab="graphs">
            ${chartIconSvg()}Power &amp; Economy Graphs
          </button>
          <button type="button" class="quick-chip ${this.activeTab === "scoreboard" ? "active" : ""}" data-vic-tab="scoreboard">
            Empire Scoreboard &amp; War Ledger (${ranked.length})
          </button>
          ${pastToggleHtml}
        </div>
        <span class="muted small-note mono">
          Branch: ${escHtml(d.branch_name)} • Yr ${firstYear}–${lastYear} (${pts.length} snapshots)${!d.reveal_all_empires ? " • Fog-of-War: Self Only" : ""}
        </span>
      </div>
    `;

    const contentHtml =
      this.activeTab === "scoreboard"
        ? this.renderScoreboardAndLedger(d, ranked)
        : `${this.renderSc2ChartCard(d)}${this.renderTurningPointCard(d)}`;

    this.bodyEl.innerHTML = `${bannerHtml}${tabsHtml}${contentHtml}`;
    this.wireEvents();
  }

  renderHeroBanner(d, meta) {
    const vs = d.victory_state;
    const tp = d.turning_point_battle;
    if (d.spectator) {
      const leader = meta.ranked?.[0] || meta.humanEntry;
      const leaderName = leader?.emp?.name || "—";
      const isFinished = vs !== "Playing";
      return `
        <div class="victory-hero ${isFinished ? "victory-hero-win" : "victory-hero-live"}">
          <div>
            <div class="victory-kicker">${isFinished ? "SPECTATOR OVERVIEW • MATCH CONCLUDED" : 'SPECTATOR OVERVIEW • GALACTIC CURVES<span class="key-hint"> (F10)</span>'}</div>
            <h3 class="victory-title">${escHtml(d.game_name)} — Year ${meta.lastYear}</h3>
            <div class="victory-sub mono">
              ${isFinished ? `Winner: <strong>${escHtml(leaderName)}</strong>` : `Leader: <strong>${escHtml(leaderName)}</strong>`} •
              Score <strong class="accent">${(leader?.stat?.score || 0).toLocaleString()}</strong> •
              Empires <strong>${meta.totalEmpires}</strong> •
              Battles <strong>${d.war_totals?.total_battles || 0}</strong>
            </div>
          </div>
          <div class="row-actions" style="gap:6px;">
            ${tp ? `<button type="button" class="btn btn-sm btn-primary" data-vic-watch-vcr="${tp.turn_id}:${tp.replay_index}">▶ Watch Major Clash VCR</button>` : ""}
            <button type="button" class="btn btn-sm" data-vic-open-timeline="1">Turn Timeline</button>
          </div>
        </div>
      `;
    }
    const empName = meta.humanEntry?.emp?.name || "Your Empire";
    if (vs === "Victory") {
      return `
        <div class="victory-hero victory-hero-win">
          <div>
            <div class="victory-kicker">100% GALACTIC CONQUEST</div>
            <h3 class="victory-title">★ Victory in ${escHtml(d.game_name)}!</h3>
            <div class="victory-sub">
              <strong>${escHtml(empName)}</strong> united the sector in <strong>Year ${meta.lastYear}</strong> (${meta.turnSpan} turns) •
              Final Score <strong class="mono accent">${meta.humanScore.toLocaleString()}</strong> •
              War Exchange <strong class="mono">${escHtml(meta.kdTxt)}</strong>
            </div>
          </div>
          <div class="row-actions" style="gap:6px;">
            ${tp ? `<button type="button" class="btn btn-sm btn-primary" data-vic-watch-vcr="${tp.turn_id}:${tp.replay_index}">▶ Watch Turning-Point VCR</button>` : ""}
            <button type="button" class="btn btn-sm" data-vic-open-timeline="1">Timeline &amp; Replay</button>
            <button type="button" class="btn btn-sm" data-vic-continue="1">Keep Playing</button>
          </div>
        </div>
      `;
    }
    if (vs === "Defeat") {
      return `
        <div class="victory-hero victory-hero-loss">
          <div>
            <div class="victory-kicker">ALL COLONIES LOST</div>
            <h3 class="victory-title">✖ Empire Fallen — Year ${meta.lastYear}</h3>
            <div class="victory-sub">
              <strong>${escHtml(empName)}</strong> lost its last colony after ${meta.turnSpan} turns. ${
                this.isMultiplayer
                  ? "Inspect the power curves or turn timeline below."
                  : "Inspect the power curves below or fork an earlier turn from the Timeline!"
              }
            </div>
          </div>
          <div class="row-actions" style="gap:6px;">
            ${tp ? `<button type="button" class="btn btn-sm" data-vic-watch-vcr="${tp.turn_id}:${tp.replay_index}">▶ Turning-Point VCR</button>` : ""}
            <button type="button" class="btn btn-sm btn-primary" data-vic-open-timeline="1">${
              this.isMultiplayer ? "Turn Timeline" : "+ Fork Earlier Turn"
            }</button>
          </div>
        </div>
      `;
    }
    const st = meta.humanEntry?.stat;
    return `
      <div class="victory-hero victory-hero-live">
        <div>
          <div class="victory-kicker">GALACTIC INTELLIGENCE &amp; SCORE CURVES<span class="key-hint"> (F10)</span></div>
          <h3 class="victory-title">${escHtml(d.game_name)} — Year ${meta.lastYear}</h3>
          <div class="victory-sub mono">
            Rank <strong>#${meta.humanRank}/${meta.totalEmpires}</strong> •
            Score <strong class="accent">${meta.humanScore.toLocaleString()}</strong> •
            Fleet <strong>${escHtml(formatCompactMass(st?.fleet_kt || 0))}</strong> •
            Economy <strong class="res-color">${(st?.annual_resources || 0).toLocaleString()} res/yr</strong> •
            War K/D <strong>${escHtml(meta.kdTxt)}</strong>
          </div>
        </div>
        <div class="row-actions" style="gap:6px;">
          <button type="button" class="btn btn-sm" data-vic-open-timeline="1">${this.isMultiplayer ? "Turn Timeline" : "Timeline &amp; Forks"}</button>
        </div>
      </div>
    `;
  }

  renderSc2ChartCard(d) {
    const pts = d.points || [];
    const series = computeScoreChartSeries(pts, d.empires || [], this.metricKey, this.hiddenEmpires);
    const activeMetric =
      SCORE_CHART_METRICS.find((m) => m.key === this.metricKey) || SCORE_CHART_METRICS[0];
    const inspectIdx =
      this.hoverIndex != null && this.hoverIndex >= 0 && this.hoverIndex < pts.length
        ? this.hoverIndex
        : Math.max(0, pts.length - 1);
    const inspectPt = pts[inspectIdx] || null;
    const inspectMap = new Map((inspectPt?.empires || []).map((s) => [s.empire_id, s]));

    const metricChips = SCORE_CHART_METRICS.map(
      (m) =>
        `<button type="button" class="quick-chip ${m.key === this.metricKey ? "active" : ""}" data-vic-metric="${m.key}">${escHtml(m.label)}</button>`
    ).join("");

    const viewerEmp = (d.empires || []).find((e) => e.id === d.human_empire_id);
    const viewerTeamId = viewerEmp?.team_id ?? null;
    const legendChips = (d.empires || [])
      .map((emp) => {
        const col = empireColor(emp.id);
        const isHidden = this.hiddenEmpires.has(emp.id);
        const val = extractEmpireScoreMetric(inspectMap.get(emp.id), this.metricKey);
        const elimTag = emp.eliminated_year ? ` (Elim ${emp.eliminated_year})` : "";
        const isSelf = !d.spectator && emp.id === d.human_empire_id;
        const isAlly =
          !d.spectator &&
          !isSelf &&
          viewerTeamId != null &&
          emp.team_id != null &&
          emp.team_id === viewerTeamId;
        const roleTag = isSelf ? " (You)" : isAlly ? " (Ally)" : "";
        return `<button type="button" class="victory-emp-chip ${isHidden ? "dimmed" : ""}" data-vic-toggle-emp="${emp.id}" title="Click to show/hide ${escHtml(emp.name)} on chart">
          <span class="victory-emp-dot" style="background:${col};"></span>
          <span>${escHtml(emp.name)}${roleTag}${escHtml(elimTag)}</span>
          <strong class="mono" data-vic-emp-val="${emp.id}">${escHtml(formatMetricVal(val, this.metricKey, true))}</strong>
        </button>`;
      })
      .join("");

    // SVG Chart Coordinates
    // Phones draw one unit per pixel; shrinking the desktop chart to fit would shrink its text to 4px
    const phone = isPhoneLayout();
    const textScale = phone
      ? parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--fs-scale")) || 1
      : 1;
    const fs = phone ? Math.round(12 * textScale) : 11;
    const pinScale = phone ? 1.5 : 1;
    const W = phone ? Math.max(280, (this.bodyEl.clientWidth || 360) - 52) : 880;
    const H = phone ? 270 : 286;
    const padL = phone ? Math.round(fs * 5.4) : 62;
    const padR = 20;
    const padT = phone ? 58 : 40;
    const padB = phone ? fs * 2 + 8 : 30;
    const plotW = W - padL - padR;
    const plotH = H - padT - padB;
    const xOf = (xFrac) => padL + xFrac * plotW;
    const yOf = (yFrac) => padT + plotH - yFrac * plotH;

    const gridSvg = series.yTicks
      .map((tv) => {
        const yf = series.yMax > 0 ? tv / series.yMax : 0;
        const y = yOf(yf).toFixed(1);
        return `<g>
          <line x1="${padL}" y1="${y}" x2="${W - padR}" y2="${y}" stroke="var(--border-subtle)" stroke-width="1" />
          <text x="${padL - 7}" y="${(Number(y) + 4).toFixed(1)}" text-anchor="end" fill="var(--muted)" font-size="${fs}" font-family="monospace">${escHtml(formatMetricVal(Math.round(tv), this.metricKey, true))}</text>
        </g>`;
      })
      .join("");

    // Year axis ticks (up to 6 evenly spaced labels)
    const xTickIndices = [];
    if (pts.length === 1) {
      xTickIndices.push(0);
    } else if (pts.length > 1) {
      const steps = Math.min(phone ? Math.max(1, Math.floor(plotW / (fs * 6)) - 1) : 5, pts.length - 1);
      for (let s = 0; s <= steps; s++) {
        xTickIndices.push(Math.round((s * (pts.length - 1)) / steps));
      }
    }
    const xAxisSvg = [...new Set(xTickIndices)]
      .map((idx) => {
        const xf = pts.length <= 1 ? 0.5 : idx / (pts.length - 1);
        const x = xOf(xf).toFixed(1);
        const anchor = phone && idx === pts.length - 1 && idx > 0 ? "end" : "middle";
        return `<text x="${anchor === "end" ? W - 4 : x}" y="${H - 8}" text-anchor="${anchor}" fill="var(--muted)" font-size="${fs}" font-family="monospace">Yr ${pts[idx].year}</text>`;
      })
      .join("");

    // Battle Cliff Markers (Turning-Point prioritized, two-lane collision staggering so pins never overlap)
    const idxByTurnId = new Map(pts.map((p, idx) => [p.turn_id, idx]));
    const tpId = d.turning_point_battle?.turn_id ?? null;
    const tpReplayIdx = d.turning_point_battle?.replay_index ?? 0;
    const seenBattleTurns = new Set();
    const filteredBattles = (d.top_battles || []).filter((b) => {
      if (!idxByTurnId.has(b.turn_id) || seenBattleTurns.has(b.turn_id)) return false;
      seenBattleTurns.add(b.turn_id);
      return true;
    });
    const sortedForLanes = [...filteredBattles].sort((a, b) => {
      const aTp = a.turn_id === tpId && a.replay_index === tpReplayIdx ? 1 : 0;
      const bTp = b.turn_id === tpId && b.replay_index === tpReplayIdx ? 1 : 0;
      return bTp - aTp || (b.total_kt_lost || 0) - (a.total_kt_lost || 0);
    });
    const lane0Xs = [];
    const lane1Xs = [];
    const lanePlacement = new Map();
    for (const b of sortedForLanes) {
      const idx = idxByTurnId.get(b.turn_id);
      const xf = pts.length <= 1 ? 0.5 : idx / (pts.length - 1);
      const x = xOf(xf);
      const collides = (xs) => xs.some((ox) => Math.abs(ox - x) < 19 * pinScale);
      let cy = padT - 10 * pinScale;
      let drawPin = true;
      if (!collides(lane0Xs)) {
        lane0Xs.push(x);
      } else if (!collides(lane1Xs)) {
        lane1Xs.push(x);
        cy = padT - 28 * pinScale;
      } else {
        drawPin = false;
      }
      lanePlacement.set(b.turn_id, { x, cy, drawPin });
    }
    const battleMarkersSvg = filteredBattles
      .map((b) => {
        const place = lanePlacement.get(b.turn_id);
        const x = place.x;
        const cy = place.cy;
        const isTp = b.turn_id === tpId && b.replay_index === tpReplayIdx;
        const strokeCol = isTp ? "#f0c36d" : "rgba(224, 108, 117, 0.55)";
        const tip = `${isTp ? "TURNING-POINT BATTLE" : "Major Battle"} — Yr ${b.year} @ ${b.location_label}: ${formatCompactMass(b.total_kt_lost)} total lost (Click to watch 10×10 VCR)`;
        const pinR = (isTp ? 8.5 : 6.5) * pinScale;
        const pinSvg = place.drawPin
          ? `<circle cx="${x.toFixed(1)}" cy="${cy.toFixed(1)}" r="${pinR}" fill="${isTp ? "#3a2e16" : "var(--panel)"}" stroke="${strokeCol}" stroke-width="1.4" />
             <text x="${x.toFixed(1)}" y="${(cy + 3.5 * pinScale).toFixed(1)}" text-anchor="middle" fill="${isTp ? "#ffd479" : "var(--danger-text)"}" font-size="${(isTp ? 10 : 8.5) * pinScale}">⚔</text>`
          : "";
        return `<g class="victory-battle-marker" data-vic-watch-vcr="${b.turn_id}:${b.replay_index}" style="cursor:pointer;">
          <line x1="${x.toFixed(1)}" y1="${place.drawPin ? (cy + pinR).toFixed(1) : padT}" x2="${x.toFixed(1)}" y2="${padT + plotH}" stroke="${strokeCol}" stroke-width="${isTp ? "1.6" : "1"}" stroke-dasharray="${isTp ? "4 3" : "2 3"}" />
          ${pinSvg}
          <title>${escHtml(tip)}</title>
        </g>`;
      })
      .join("");

    // Empire Polylines (draw non-human first, then human on top so player curve is always crisp)
    const orderedLines = [...series.lines].sort(
      (a, b) => Number(a.empire.is_human) - Number(b.empire.is_human)
    );
    const linesSvg = orderedLines
      .map((ln) => {
        const col = empireColor(ln.empire.id);
        const isHu = ln.empire.is_human;
        if (!ln.coords.length) return "";
        if (ln.coords.length === 1) {
          const cx = xOf(ln.coords[0].xFrac).toFixed(1);
          const cy = yOf(ln.coords[0].yFrac).toFixed(1);
          return `<circle cx="${cx}" cy="${cy}" r="${isHu ? 4.5 : 3.5}" fill="${col}" />`;
        }
        const polyPts = ln.coords
          .map((c) => `${xOf(c.xFrac).toFixed(1)},${yOf(c.yFrac).toFixed(1)}`)
          .join(" ");
        const areaFill = isHu
          ? `<polygon points="${xOf(ln.coords[0].xFrac).toFixed(1)},${(padT + plotH).toFixed(1)} ${polyPts} ${xOf(ln.coords[ln.coords.length - 1].xFrac).toFixed(1)},${(padT + plotH).toFixed(1)}" fill="${col}" fill-opacity="0.10" />`
          : "";
        const inspectCoord = ln.coords[inspectIdx];
        const dot = inspectCoord
          ? `<circle data-vic-dot="${ln.empire.id}" cx="${xOf(inspectCoord.xFrac).toFixed(1)}" cy="${yOf(inspectCoord.yFrac).toFixed(1)}" r="${isHu ? 4.2 : 3.2}" fill="${col}" stroke="var(--panel)" stroke-width="1.2" />`
          : "";
        return `<g>${areaFill}<polyline fill="none" stroke="${col}" stroke-width="${isHu ? "2.8" : "2.0"}" stroke-linejoin="round" stroke-linecap="round" points="${polyPts}" />${dot}</g>`;
      })
      .join("");

    const inspectXf = pts.length <= 1 ? 0.5 : inspectIdx / (pts.length - 1);
    const crosshairX = xOf(inspectXf).toFixed(1);
    const crosshairSvg = pts.length
      ? `<line id="victory-crosshair-line" x1="${crosshairX}" y1="${padT}" x2="${crosshairX}" y2="${padT + plotH}" stroke="var(--accent)" stroke-opacity="0.45" stroke-width="1" />`
      : "";

    const colW = pts.length > 0 ? plotW / pts.length : plotW;
    const hitColsSvg = pts
      .map((pt, idx) => {
        const hx = padL + idx * colW;
        return `<rect data-vic-chart-idx="${idx}" x="${hx.toFixed(1)}" y="${padT}" width="${Math.max(2, colW).toFixed(1)}" height="${plotH}" fill="transparent" />`;
      })
      .join("");

    const inspectBattleNote =
      inspectPt && inspectPt.battle_count > 0
        ? d.spectator
          ? ` • ⚔ ${inspectPt.battle_count} battle${inspectPt.battle_count > 1 ? "s" : ""} (${formatCompactMass((inspectPt.friendly_kt_lost || 0) + (inspectPt.enemy_kt_lost || 0))} lost)`
          : ` • ⚔ ${inspectPt.battle_count} battle${inspectPt.battle_count > 1 ? "s" : ""} (-${formatCompactMass(inspectPt.friendly_kt_lost)} / +${formatCompactMass(inspectPt.enemy_kt_lost)} killed)`
        : "";

    this._chartGeom = { pts, series, activeMetric, padL, padT, plotW, plotH };
    return `
      <div class="panel-box" style="margin-bottom:10px;">
        <div class="row-between" style="flex-wrap:wrap;gap:8px;margin-bottom:8px;">
          <div class="quick-list">${metricChips}</div>
          <span id="victory-chart-readout" class="mono small-note muted">
            Yr ${inspectPt?.year ?? 2400} — ${escHtml(activeMetric.label)}${escHtml(inspectBattleNote)}
          </span>
        </div>
        <div class="victory-legend-row" style="margin-bottom:8px;">${legendChips}</div>
        <svg id="victory-chart-svg" class="victory-chart-svg" viewBox="0 0 ${W} ${H}" role="img" aria-label="Galactic Power and Economy History Graph">
          ${gridSvg}
          ${xAxisSvg}
          ${crosshairSvg}
          ${linesSvg}
          ${hitColsSvg}
          ${battleMarkersSvg}
        </svg>
      </div>
    `;
  }

  isWonByViewerTeam(d, winnerEmpire) {
    if (winnerEmpire == null) return false;
    if (winnerEmpire === d.human_empire_id) return true;
    const viewerEmp = (d.empires || []).find((e) => e.id === d.human_empire_id);
    const winnerEmp = (d.empires || []).find((e) => e.id === winnerEmpire);
    if (viewerEmp?.team_id != null && winnerEmp?.team_id != null) {
      return viewerEmp.team_id === winnerEmp.team_id;
    }
    return false;
  }

  renderTurningPointCard(d) {
    const tp = d.turning_point_battle;
    if (!tp) {
      return `
        <div class="panel-box">
          <h3 style="margin-bottom:4px;">⚔ Turning-Point Battle</h3>
          <div class="muted small-note">No space battles fought on this branch yet. Once fleets clash, the decisive engagement and its 10×10 VCR replay will be spotlighted here.</div>
        </div>
      `;
    }

    const empNameMap = new Map((d.empires || []).map((e) => [e.id, e.name]));
    const isSpec = Boolean(d.spectator);
    const winnerName =
      tp.winner_empire != null
        ? empNameMap.get(tp.winner_empire) || `Empire #${tp.winner_empire}`
        : null;
    const won = this.isWonByViewerTeam(d, tp.winner_empire);
    const draw = tp.winner_empire == null;
    const outcomeBadge = isSpec
      ? draw
        ? '<span class="badge">Standoff / Draw</span>'
        : `<span class="badge badge-ok">Winner: ${escHtml(winnerName)}</span>`
      : won
        ? '<span class="badge badge-ok">Decisive Victory</span>'
        : draw
          ? '<span class="badge">Standoff / Draw</span>'
          : '<span class="badge badge-danger">Costly Setback</span>';
    const sbBadges = isSpec
      ? tp.enemy_starbase_lost || tp.friendly_starbase_lost
        ? '<span class="badge badge-warn">Starbase Destroyed</span>'
        : ""
      : [
          tp.enemy_starbase_lost ? '<span class="badge badge-ok">+Enemy Starbase Destroyed</span>' : "",
          tp.friendly_starbase_lost ? '<span class="badge badge-danger">-Friendly Starbase Lost</span>' : "",
        ]
          .filter(Boolean)
          .join(" ");

    const totKt = Math.max(1, tp.enemy_kt_lost + tp.friendly_kt_lost);
    const enemySharePct =
      tp.enemy_kt_lost + tp.friendly_kt_lost > 0
        ? Math.round((tp.enemy_kt_lost / totKt) * 100)
        : 50;
    const friendlySharePct = 100 - enemySharePct;

    const runnersUp = (d.top_battles || []).slice(1, 4);
    const runnersHtml = runnersUp.length
      ? `<div class="row-actions" style="margin-top:8px;gap:6px;flex-wrap:wrap;">
          <span class="muted small-note">Other Major Clashes:</span>
          ${runnersUp
            .map(
              (b, idx) =>
                `<button type="button" class="quick-chip" data-vic-watch-vcr="${b.turn_id}:${b.replay_index}" title="Watch 10×10 VCR without switching turns">#${idx + 2} Yr ${b.year} @ ${escHtml(b.location_label)} (${escHtml(formatCompactMass(b.total_kt_lost))}) ▶</button>`
            )
            .join("")}
        </div>`
      : "";

    return `
      <div class="panel-box victory-tp-card">
        <div class="row-between" style="flex-wrap:wrap;gap:8px;">
          <div>
            <div class="row-actions" style="gap:6px;">
              <span class="victory-tp-tag">⚔ TURNING-POINT BATTLE</span>
              ${outcomeBadge}
              ${sbBadges}
            </div>
            <h3 style="margin:4px 0 2px;">Year ${tp.year} — Battle of ${escHtml(tp.location_label)}</h3>
            <div class="mono small-note muted">
              ${
                isSpec
                  ? `Ships Engaged: <strong>${tp.initial_friendly_ships + tp.initial_enemy_ships}</strong> • Ships Lost: <strong>${tp.enemy_ships_lost + tp.friendly_ships_lost}</strong> • Total Wreckage: <strong>${escHtml(formatCompactMass(tp.total_kt_lost))}</strong>`
                  : `Forces Engaged: <strong>${tp.initial_friendly_ships}</strong> friendly vs <strong>${tp.initial_enemy_ships}</strong> hostile ships • Total Wreckage: <strong>${escHtml(formatCompactMass(tp.total_kt_lost))}</strong>`
              }
            </div>
          </div>
          <button type="button" id="btn-watch-turning-point-vcr" class="btn btn-primary" data-vic-watch-vcr="${tp.turn_id}:${tp.replay_index}">
            ▶ Watch 10×10 VCR
          </button>
        </div>

        ${
          isSpec
            ? ""
            : `<div class="victory-tug-wrap">
                <div class="row-between mono small-note" style="margin-bottom:4px;">
                  <span class="accent">Enemy Destroyed: <strong>${tp.enemy_ships_lost} ships (${escHtml(formatCompactMass(tp.enemy_kt_lost))})</strong></span>
                  <span class="${tp.friendly_ships_lost > 0 ? "danger-txt" : "muted"}">Yours Lost: <strong>${tp.friendly_ships_lost} ships (${escHtml(formatCompactMass(tp.friendly_kt_lost))})</strong></span>
                </div>
                <div class="victory-tug-bar">
                  <div class="victory-tug-enemy" style="width:${enemySharePct}%;" title="Enemy tonnage destroyed (${enemySharePct}%)"></div>
                  <div class="victory-tug-friendly" style="width:${friendlySharePct}%;" title="Friendly tonnage lost (${friendlySharePct}%)"></div>
                </div>
              </div>`
        }
        ${runnersHtml}
      </div>
    `;
  }

  renderScoreboardAndLedger(d, ranked) {
    const viewerTeamId = (d.empires || []).find((e) => e.id === d.human_empire_id)?.team_id;
    const hasSharedTeam = new Set((d.empires || []).map((e) => e.team_id)).size < (d.empires || []).length;
    const rowsHtml = ranked
      .map(({ emp, stat }, idx) => {
        const col = empireColor(emp.id);
        const traitParts = [emp.prt_label, emp.ai_difficulty].filter(Boolean);
        const statusTxt = emp.eliminated_year
          ? `Elim Yr ${emp.eliminated_year}${traitParts.length ? ` (${traitParts.join(" • ")})` : ""}`
          : traitParts.length
            ? traitParts.join(" • ")
            : emp.is_human
              ? "Commander"
              : "Active Rival";
        const totShips =
          (stat.unarmed_ships || 0) + (stat.escort_ships || 0) + (stat.capital_ships || 0);
        const isSelf = !d.spectator && emp.id === d.human_empire_id;
        const isAlly =
          !d.spectator &&
          !isSelf &&
          viewerTeamId != null &&
          emp.team_id === viewerTeamId;
        const teamTag =
          hasSharedTeam && emp.team_id != null ? ` <span class="badge">T${emp.team_id}</span>` : "";
        return `<tr>
          <td class="mono"><strong>#${idx + 1}</strong></td>
          <td><span class="victory-emp-dot" style="background:${col};display:inline-block;margin-right:6px;"></span><strong>${escHtml(emp.name)}</strong>${isSelf ? ' <span class="badge badge-info">You</span>' : isAlly ? ' <span class="badge badge-ok">Ally</span>' : ""}${teamTag}</td>
          <td class="muted">${escHtml(statusTxt)}</td>
          <td class="mono accent"><strong>${(stat.score || 0).toLocaleString()}</strong></td>
          <td class="mono">${stat.planets || 0}</td>
          <td class="mono">${stat.starbases || 0}</td>
          <td class="mono">${escHtml(formatCompactPop(stat.population || 0))}</td>
          <td class="mono res-color">${(stat.annual_resources || 0).toLocaleString()}</td>
          <td class="mono">+${(stat.annual_mining_kt || 0).toLocaleString()}</td>
          <td class="mono">${stat.tech_levels || 0}</td>
          <td class="mono" title="Capital / Escort / Unarmed">${totShips} <span class="muted">(${stat.capital_ships || 0}/${stat.escort_ships || 0}/${stat.unarmed_ships || 0})</span></td>
          <td class="mono">${escHtml(formatCompactMass(stat.fleet_kt || 0))}</td>
        </tr>`;
      })
      .join("");

    const empNameMap = new Map((d.empires || []).map((e) => [e.id, e.name]));
    const wt = d.war_totals || {};
    const topRows = (d.top_battles || [])
      .map((b, idx) => {
        if (d.spectator) {
          const wName =
            b.winner_empire != null
              ? empNameMap.get(b.winner_empire) || `Empire #${b.winner_empire}`
              : null;
          const outBadge = wName
            ? `<span class="badge badge-ok">${escHtml(wName)}</span>`
            : '<span class="badge">Draw</span>';
          return `<tr>
            <td class="mono">#${idx + 1}</td>
            <td class="mono">Yr ${b.year}</td>
            <td><strong>${escHtml(b.location_label)}</strong></td>
            <td>${outBadge}</td>
            <td class="mono">${b.initial_friendly_ships + b.initial_enemy_ships}</td>
            <td class="mono">${b.enemy_ships_lost + b.friendly_ships_lost} (${escHtml(formatCompactMass(b.total_kt_lost))})</td>
            <td><button type="button" class="btn btn-sm btn-primary" data-vic-watch-vcr="${b.turn_id}:${b.replay_index}">Watch VCR</button></td>
          </tr>`;
        }
        const won = this.isWonByViewerTeam(d, b.winner_empire);
        const outBadge = won
          ? '<span class="badge badge-ok">Won</span>'
          : b.winner_empire == null
            ? '<span class="badge">Draw</span>'
            : '<span class="badge badge-danger">Lost</span>';
        return `<tr>
          <td class="mono">#${idx + 1}</td>
          <td class="mono">Yr ${b.year}</td>
          <td><strong>${escHtml(b.location_label)}</strong></td>
          <td>${outBadge}</td>
          <td class="mono">${b.initial_friendly_ships} vs ${b.initial_enemy_ships}</td>
          <td class="mono accent">${b.enemy_ships_lost} (${escHtml(formatCompactMass(b.enemy_kt_lost))})</td>
          <td class="mono ${b.friendly_ships_lost > 0 ? "danger-txt" : "muted"}">${b.friendly_ships_lost} (${escHtml(formatCompactMass(b.friendly_kt_lost))})</td>
          <td><button type="button" class="btn btn-sm btn-primary" data-vic-watch-vcr="${b.turn_id}:${b.replay_index}">Watch VCR</button></td>
        </tr>`;
      })
      .join("");

    this._chartGeom = null;
    return `
      <div class="panel-box" style="margin-bottom:10px;">
        <h3>Galactic Standings</h3>
        <div class="report-table-wrap">
          <table class="report-table">
            <thead><tr>
              <th>Rank</th>
              <th>Empire</th>
              <th>Trait / Status</th>
              <th>Score</th>
              <th>Planets</th>
              <th>SB</th>
              <th>Pop</th>
              <th>Res/yr</th>
              <th>Mine/yr</th>
              <th>Tech</th>
              <th title="Total (Capital / Escort / Unarmed)">Ships (C/E/U)</th>
              <th>Fleet kT</th>
            </tr></thead>
            <tbody>${rowsHtml}</tbody>
          </table>
        </div>
      </div>

      <div class="panel-box">
        <div class="row-between" style="flex-wrap:wrap;gap:8px;margin-bottom:8px;">
          <h3 style="margin:0;">Campaign War Ledger</h3>
          <span class="mono small-note muted">
            ${
              d.spectator
                ? `Battles: <strong>${wt.total_battles || 0}</strong> • Total Lost: <strong>${(wt.enemy_ships_lost || 0) + (wt.friendly_ships_lost || 0)} ships (${escHtml(formatCompactMass((wt.enemy_kt_lost || 0) + (wt.friendly_kt_lost || 0)))})</strong> • SB Lost: <strong>${(wt.enemy_starbases_destroyed || 0) + (wt.friendly_starbases_lost || 0)}</strong>`
                : `Battles: <strong>${wt.total_battles || 0}</strong> (${wt.battles_won || 0}W / ${wt.battles_lost || 0}L) • Killed: <strong class="accent">${wt.enemy_ships_lost || 0} ships (${escHtml(formatCompactMass(wt.enemy_kt_lost || 0))})</strong> • Lost: <strong class="${(wt.friendly_ships_lost || 0) > 0 ? "danger-txt" : ""}">${wt.friendly_ships_lost || 0} ships (${escHtml(formatCompactMass(wt.friendly_kt_lost || 0))})</strong> • SB Kills: <strong>${wt.enemy_starbases_destroyed || 0}</strong>`
            }
          </span>
        </div>
        ${
          topRows
            ? `<div class="report-table-wrap">
                <table class="report-table">
                  <thead><tr>
                    ${
                      d.spectator
                        ? "<th>#</th><th>Year</th><th>Location</th><th>Winner</th><th>Ships</th><th>Total Lost</th><th>VCR</th>"
                        : "<th>#</th><th>Year</th><th>Location</th><th>Result</th><th>Engaged</th><th>Enemy Killed</th><th>Yours Lost</th><th>VCR</th>"
                    }
                  </tr></thead>
                  <tbody>${topRows}</tbody>
                </table>
              </div>`
            : `<div class="muted small-note">No space battles recorded on this branch yet.</div>`
        }
      </div>
    `;
  }

  wireEvents() {
    const b = this.bodyEl;
    if (!b) return;
    b.querySelectorAll("[data-vic-tab]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.activeTab = btn.dataset.vicTab || "graphs";
        this.render();
      })
    );
    b.querySelectorAll("[data-vic-metric]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.metricKey = btn.dataset.vicMetric || "fleet_kt";
        this.render();
      })
    );
    b.querySelectorAll("[data-vic-toggle-emp]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const eid = Number(btn.dataset.vicToggleEmp);
        if (!Number.isFinite(eid)) return;
        if (this.hiddenEmpires.has(eid)) {
          this.hiddenEmpires.delete(eid);
        } else if (this.hiddenEmpires.size + 1 < (this.data?.empires?.length || 1)) {
          this.hiddenEmpires.add(eid);
        }
        this.render();
      })
    );
    const updateHoverInPlace = (idxOrNull) => {
      this.hoverIndex = idxOrNull;
      const g = this._chartGeom;
      if (!g || !g.pts.length) return;
      const idx =
        idxOrNull != null && idxOrNull >= 0 && idxOrNull < g.pts.length
          ? idxOrNull
          : g.pts.length - 1;
      const pt = g.pts[idx];
      const xf = g.pts.length <= 1 ? 0.5 : idx / (g.pts.length - 1);
      const cx = (g.padL + xf * g.plotW).toFixed(1);
      const cross = b.querySelector("#victory-crosshair-line");
      if (cross) {
        cross.setAttribute("x1", cx);
        cross.setAttribute("x2", cx);
      }
      const empMap = new Map((pt.empires || []).map((s) => [s.empire_id, s]));
      for (const emp of this.data?.empires || []) {
        const val = extractEmpireScoreMetric(empMap.get(emp.id), this.metricKey);
        const valEl = b.querySelector(`[data-vic-emp-val="${emp.id}"]`);
        if (valEl) valEl.textContent = formatMetricVal(val, this.metricKey, true);
      }
      for (const ln of g.series.lines) {
        const c = ln.coords[idx];
        const dotEl = b.querySelector(`[data-vic-dot="${ln.empire.id}"]`);
        if (c && dotEl) {
          dotEl.setAttribute("cx", (g.padL + c.xFrac * g.plotW).toFixed(1));
          dotEl.setAttribute("cy", (g.padT + g.plotH - c.yFrac * g.plotH).toFixed(1));
        }
      }
      const readout = b.querySelector("#victory-chart-readout");
      if (readout) {
        const bNote =
          pt.battle_count > 0
            ? this.data?.spectator
              ? ` • ⚔ ${pt.battle_count} battle${pt.battle_count > 1 ? "s" : ""} (${formatCompactMass((pt.friendly_kt_lost || 0) + (pt.enemy_kt_lost || 0))} lost)`
              : ` • ⚔ ${pt.battle_count} battle${pt.battle_count > 1 ? "s" : ""} (-${formatCompactMass(pt.friendly_kt_lost)} / +${formatCompactMass(pt.enemy_kt_lost)} killed)`
            : "";
        readout.textContent = `Yr ${pt.year} — ${g.activeMetric.label}${bNote}`;
      }
    };

    b.querySelectorAll("[data-vic-chart-idx]").forEach((rect) => {
      rect.addEventListener("mouseenter", () => {
        const idx = Number(rect.dataset.vicChartIdx);
        if (Number.isFinite(idx) && idx !== this.hoverIndex) {
          updateHoverInPlace(idx);
        }
      });
    });
    b.querySelector("#victory-chart-svg")?.addEventListener("mouseleave", () => {
      if (this.hoverIndex !== null) {
        updateHoverInPlace(null);
      }
    });
    b.querySelectorAll("[data-vic-watch-vcr]").forEach((el) =>
      el.addEventListener("click", (ev) => {
        ev.stopPropagation();
        const [tidStr, rIdxStr] = (el.dataset.vicWatchVcr || "").split(":");
        const tid = Number(tidStr);
        const rIdx = Number(rIdxStr) || 0;
        if (Number.isFinite(tid)) {
          this.callbacks.onWatchHistoricalVcr?.(tid, rIdx, this.arenaContext);
        }
      })
    );
    b.querySelectorAll("[data-vic-open-timeline]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.callbacks.onOpenTimeline?.();
      })
    );
    b.querySelectorAll("[data-vic-toggle-full]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const wantFull = btn.dataset.vicToggleFull === "1";
        this.callbacks.onToggleFullBranch?.(wantFull);
      })
    );
    b.querySelectorAll("[data-vic-continue]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.callbacks.onClose?.();
      })
    );
  }
}
