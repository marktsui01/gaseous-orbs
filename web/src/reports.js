import {
  buildOmniscientFocusedGameState,
  chartIconSvg,
  colonyGrossRes,
  componentStatsSummary,
  describeFleetMapStatus,
  effectiveFleetBattlePlan,
  effectiveFleetWaypoints,
  effectivePlanetPacketOrder,
  effectivePlanetQueue,
  effectivePlanetRoute,
  escHtml,
  fleetCloakPct,
  fleetFuelCapacity,
  fleetUsedCargo,
  isFleetGuarding,
  isFleetIdle,
  isPhoneLayout,
  isPlanetIdle,
  isTeammate,
  parseQueueKind,
  planetMiningRate,
  resolveFleetLocationLabel,
  simulateFleetRouteFuel,
  toggleFleetHoldWaypoints,
} from "./api.js";
import { empireColor, formatCompactPop } from "./starmap.js";

function fmtCompactKt(n) {
  const v = Math.round(Number(n || 0));
  if (v >= 1_000_000) return `${(v / 1_000_000).toFixed(1)}M`;
  if (v >= 10_000) return `${Math.round(v / 1000)}k`;
  if (v >= 1_000) return `${(v / 1000).toFixed(1)}k`;
  return String(v);
}

function sortArrow(sortState, key) {
  if (sortState.key !== key) return "";
  return sortState.dir > 0 ? " ▲" : " ▼";
}

export class ReportsController {
  constructor(bodyEl, callbacks) {
    this.bodyEl = bodyEl;
    this.callbacks = callbacks;
    this.activeTab = "planets";
    this.planetSort = { key: "capPct", dir: -1 };
    this.fleetSort = { key: "ships", dir: -1 };
    this.surveyedSort = { key: "hab", dir: -1 };
    this.surveyedFilter = "all";
    this.surveyedMinHab = -100;
    this.idlePlanetsOnly = false;
    this.fleetStatusFilter = "all";
    this.selectedFleetIds = new Set();
    this.lastGameId = null;
    this._visibleFleetIds = [];
    this.gameState = null;
    this.catalog = null;
  }

  open(gameState, catalog) {
    const gid = gameState?.game_id ?? null;
    if (gid !== this.lastGameId) {
      this.selectedFleetIds.clear();
      this.lastGameId = gid;
    }
    this.gameState = gameState;
    this.catalog = catalog;
    this.render();
  }

  render() {
    const rawGs = this.gameState;
    if (!rawGs?.view) return;
    const isOmni = Boolean(rawGs.spectator_omniscient);
    const empFilter = isOmni
      ? this.callbacks.getSpectatorListFilter?.() ?? "all"
      : rawGs.human_empire_id;
    const gs =
      isOmni && empFilter !== "all"
        ? buildOmniscientFocusedGameState(rawGs, empFilter)
        : rawGs;
    const showAllOmni = isOmni && empFilter === "all";

    const specBarHtml = isOmni
      ? `<div class="spectator-emp-bar">
          <span class="badge badge-spectate">OMNISCIENT</span>
          <div class="quick-list">
            <button type="button" class="quick-chip ${empFilter === "all" ? "active" : ""}" data-spec-rep-emp="all">All Empires</button>
            ${(rawGs.spectator_empires || [])
              .map(
                (e) =>
                  `<button type="button" class="quick-chip ${empFilter === e.id ? "active" : ""}" data-spec-rep-emp="${e.id}"><span class="victory-emp-dot" style="background:${empireColor(e.id)};display:inline-block;margin-right:4px;"></span>${escHtml(e.name)}</button>`
              )
              .join("")}
          </div>
        </div>`
      : rawGs.spectator
        ? `<div class="spectator-emp-bar"><span class="badge badge-spectate">SPECTATING</span><span class="muted small-note">Read-only Empire Reports</span></div>`
        : "";

    const seenCount = Object.keys(gs.view.empire.seen_designs || {}).length;
    const minesCount = (gs.view.visible_minefields || []).length;
    const packetsCount = (gs.view.visible_packets || []).length;
    const allOmniPlanets = showAllOmni
      ? (rawGs.omniscient?.planets || []).filter((p) => p.owner != null)
      : gs.view.owned_planets;
    const allOmniFleets = showAllOmni
      ? rawGs.omniscient?.fleets || []
      : gs.view.owned_fleets;
    const ownSet = new Set(allOmniPlanets.map((p) => p.id));
    const surveyedCount = (gs.view.planet_reports || []).filter((pr) => !ownSet.has(pr.id) && pr.intel).length;
    const tabs = [
      ["planets", "Planets", allOmniPlanets.length],
      ...(showAllOmni ? [] : [["surveyed", "Surveyed Worlds", surveyedCount]]),
      ["fleets", "Fleets", allOmniFleets.length],
      ["mines", "Minefields", minesCount],
      ["packets", "Packets", packetsCount],
      ...(showAllOmni ? [] : [["intel", "Captured Enemy Designs", seenCount]]),
    ];
    const tabsHtml = `${specBarHtml}
      <div class="row-between reports-tabs-bar" style="flex-wrap:wrap;gap:8px;">
        <div class="quick-list reports-tabs-strip">
          ${tabs
            .map(
              ([id, label, n]) =>
                `<button class="quick-chip ${this.activeTab === id ? "active" : ""}" data-rep-tab="${id}">${label} (${n})</button>`
            )
            .join("")}
        </div>
        <select class="reports-tab-select" aria-label="Report">
          ${tabs.map(([id, label, n]) => `<option value="${id}" ${this.activeTab === id ? "selected" : ""}>${label} (${n})</option>`).join("")}
          <option value="scores">Scores &amp; Graphs…</option>
        </select>
        <button type="button" class="reports-scores-btn btn btn-sm btn-primary" data-open-scores="1" aria-label="Scores &amp; Graphs" title="Open Galactic Score &amp; Power Graphs (F10)">
          ${chartIconSvg()}<span>Scores &amp; Graphs<span class="key-hint"> (F10)</span></span>
        </button>
        ${
          !showAllOmni && this.activeTab === "planets"
            ? `<div class="row-actions reports-filter" style="gap:10px;flex-wrap:wrap;">
                ${this.renderEmpireMiningSummary(gs)}
                <label class="row-actions muted"><input id="rep-idle-planets-only" type="checkbox" ${this.idlePlanetsOnly ? "checked" : ""} /> Idle Planets Only (${gs.view.owned_planets.filter((p) => isPlanetIdle(gs, p)).length})</label>
              </div>`
            : !showAllOmni && this.activeTab === "fleets"
              ? (() => {
                  const owned = gs.view.owned_fleets;
                  let idleCount = 0;
                  let guardCount = 0;
                  for (const f of owned) {
                    if (isFleetIdle(gs, f)) idleCount += 1;
                    else if (isFleetGuarding(gs, f)) guardCount += 1;
                  }
                  const activeCount = Math.max(0, owned.length - idleCount - guardCount);
                  return `<div class="quick-list reports-filter" role="group" aria-label="Filter fleets by status">
                    <button type="button" class="quick-chip ${this.fleetStatusFilter === "all" ? "active" : ""}" data-rep-fleet-filter="all">All (${owned.length})</button>
                    <button type="button" class="quick-chip ${this.fleetStatusFilter === "idle" ? "active" : ""}" data-rep-fleet-filter="idle">Idle (${idleCount})</button>
                    <button type="button" class="quick-chip ${this.fleetStatusFilter === "guard" ? "active" : ""}" data-rep-fleet-filter="guard">Guard (${guardCount})</button>
                    <button type="button" class="quick-chip ${this.fleetStatusFilter === "active" ? "active" : ""}" data-rep-fleet-filter="active">Active (${activeCount})</button>
                  </div>`;
                })()
              : ""
        }
      </div>
    `;

    let bodyHtml = "";
    if (this.activeTab === "planets") {
      bodyHtml = showAllOmni
        ? this.renderAllEmpiresPlanetsTable(rawGs)
        : this.renderPlanetsTable(gs);
    } else if (this.activeTab === "surveyed" && !showAllOmni) {
      bodyHtml = this.renderSurveyedTable(gs, ownSet);
    } else if (this.activeTab === "fleets") {
      bodyHtml = showAllOmni
        ? this.renderAllEmpiresFleetsTable(rawGs)
        : this.renderFleetsTable(gs);
    } else if (this.activeTab === "mines") {
      bodyHtml = this.renderMinefieldsTable(gs);
    } else if (this.activeTab === "packets") {
      bodyHtml = this.renderPacketsTable(gs);
    } else if (!showAllOmni) {
      bodyHtml = this.renderEnemyDesigns(gs);
    } else {
      bodyHtml = this.renderAllEmpiresPlanetsTable(rawGs);
    }

    // Ticking a row redraws the table: stay where the reader was
    const old = this.shownTab === this.activeTab ? this.bodyEl.querySelector(".report-table-wrap") : null;
    const [top, left] = [old?.scrollTop || 0, old?.scrollLeft || 0];
    this.shownTab = this.activeTab;
    this.bodyEl.innerHTML = tabsHtml + bodyHtml;
    this.bodyEl.querySelector(".report-table-wrap")?.scrollTo(left, top);
    const strip = this.bodyEl.querySelector(".reports-tabs-strip");
    const tab = strip?.querySelector(".active");
    if (tab) strip.scrollLeft = tab.offsetLeft - strip.offsetLeft - (strip.clientWidth - tab.offsetWidth) / 2;

    this.bodyEl.querySelectorAll("[data-spec-rep-emp]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const val = btn.dataset.specRepEmp;
        this.callbacks.onSpectatorListFilter?.(val === "all" ? "all" : Number(val));
        this.render();
      })
    );

    this.bodyEl.querySelector("[data-open-scores]")?.addEventListener("click", () => {
      this.callbacks.onOpenScores?.();
    });
    const openTab = (tab) => {
      if (this.activeTab !== tab) this.selectedFleetIds.clear();
      this.activeTab = tab;
      this.render();
    };
    this.bodyEl.querySelectorAll("[data-rep-tab]").forEach((b) => b.addEventListener("click", () => openTab(b.dataset.repTab)));
    this.bodyEl.querySelector(".reports-tab-select")?.addEventListener("change", (e) => {
      if (e.target.value !== "scores") return openTab(e.target.value);
      e.target.value = this.activeTab;
      this.callbacks.onOpenScores?.();
    });
    this.bodyEl.querySelectorAll("[data-survey-filter]").forEach((b) =>
      b.addEventListener("click", () => {
        this.surveyedFilter = b.dataset.surveyFilter;
        this.render();
      })
    );
    this.bodyEl.querySelector("#rep-surveyed-min-hab")?.addEventListener("change", (e) => {
      const val = Number(e.target.value);
      this.surveyedMinHab = Number.isFinite(val) ? val : -100;
      this.render();
    });
    this.bodyEl.querySelectorAll("[data-ssort]").forEach((th) =>
      th.addEventListener("click", () => {
        const k = th.dataset.ssort;
        this.surveyedSort = {
          key: k,
          dir: this.surveyedSort.key === k ? -this.surveyedSort.dir : -1,
        };
        this.render();
      })
    );
    this.bodyEl.querySelector("#rep-idle-planets-only")?.addEventListener("change", (e) => {
      this.idlePlanetsOnly = e.target.checked;
      this.render();
    });
    this.bodyEl.querySelectorAll("[data-rep-fleet-filter]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.fleetStatusFilter = btn.dataset.repFleetFilter || "all";
        this.selectedFleetIds.clear();
        this.render();
      })
    );
    const selectAllEl = this.bodyEl.querySelector("#rep-fleet-select-all");
    if (selectAllEl) {
      const visIds = this._visibleFleetIds || [];
      const checkedCount = visIds.filter((id) => this.selectedFleetIds.has(id)).length;
      selectAllEl.indeterminate = checkedCount > 0 && checkedCount < visIds.length;
      selectAllEl.addEventListener("click", (ev) => ev.stopPropagation());
      selectAllEl.addEventListener("change", () => {
        if (selectAllEl.checked) {
          for (const id of visIds) this.selectedFleetIds.add(id);
        } else {
          for (const id of visIds) this.selectedFleetIds.delete(id);
        }
        this.render();
      });
    }
    this.bodyEl.querySelectorAll("[data-rep-fleet-select]").forEach((cb) => {
      cb.addEventListener("click", (ev) => ev.stopPropagation());
      cb.addEventListener("change", () => {
        const fid = Number(cb.dataset.repFleetSelect);
        if (cb.checked) this.selectedFleetIds.add(fid);
        else this.selectedFleetIds.delete(fid);
        this.render();
      });
    });
    this.bodyEl.querySelector("#rep-fleets-clear-sel")?.addEventListener("click", () => {
      this.selectedFleetIds.clear();
      this.render();
    });
    const applyBulkHold = (wantGuard) => {
      const visSet = new Set(this._visibleFleetIds || []);
      const targetIds = [...this.selectedFleetIds].filter((id) => visSet.has(id));
      if (!targetIds.length) return;
      const ownedById = new Map((gs.view.owned_fleets || []).map((f) => [f.id, f]));
      this.selectedFleetIds.clear();
      this.callbacks.updateOrders?.((orders) => {
        const nextMap = { ...(orders.fleet_waypoints || {}) };
        for (const fid of targetIds) {
          const fl = ownedById.get(fid);
          if (!fl) continue;
          nextMap[String(fid)] = toggleFleetHoldWaypoints(gs, fl, wantGuard);
        }
        orders.fleet_waypoints = nextMap;
      });
    };
    this.bodyEl.querySelector("#rep-fleets-bulk-guard")?.addEventListener("click", () => {
      applyBulkHold(true);
    });
    this.bodyEl.querySelector("#rep-fleets-bulk-release")?.addEventListener("click", () => {
      applyBulkHold(false);
    });
    this.bodyEl.querySelectorAll("[data-rep-fleet-hold]").forEach((btn) =>
      btn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        const fid = Number(btn.dataset.repFleetHold);
        const fl = (gs.view.owned_fleets || []).find((f) => f.id === fid);
        if (!fl) return;
        this.callbacks.updateOrders?.((orders) => {
          orders.fleet_waypoints = {
            ...(orders.fleet_waypoints || {}),
            [String(fid)]: toggleFleetHoldWaypoints(gs, fl),
          };
        });
      })
    );
    this.bodyEl.querySelectorAll("[data-psort]").forEach((th) =>
      th.addEventListener("click", () => {
        const k = th.dataset.psort;
        this.planetSort = {
          key: k,
          dir: this.planetSort.key === k ? -this.planetSort.dir : -1,
        };
        this.render();
      })
    );
    this.bodyEl.querySelectorAll("[data-fsort]").forEach((th) =>
      th.addEventListener("click", () => {
        const k = th.dataset.fsort;
        this.fleetSort = {
          key: k,
          dir: this.fleetSort.key === k ? -this.fleetSort.dir : -1,
        };
        this.render();
      })
    );
    this.bodyEl.querySelectorAll("[data-jump-planet]").forEach((tr) =>
      tr.addEventListener("click", () => {
        this.callbacks.onJumpPlanet(Number(tr.dataset.jumpPlanet));
      })
    );
    this.bodyEl.querySelectorAll("[data-jump-fleet]").forEach((tr) =>
      tr.addEventListener("click", (ev) => {
        // A finger that just misses the checkbox still means the checkbox, not "open this fleet"
        const box = tr.querySelector("[data-rep-fleet-select]");
        if (box && isPhoneLayout() && ev.clientX < box.getBoundingClientRect().right + 10) {
          box.click();
          return;
        }
        this.callbacks.onJumpFleet(Number(tr.dataset.jumpFleet));
      })
    );
    this.bodyEl.querySelectorAll("[data-jump-coords]").forEach((tr) =>
      tr.addEventListener("click", () => {
        const [x, y] = (tr.dataset.jumpCoords || "").split(",").map(Number);
        if (Number.isFinite(x) && Number.isFinite(y)) {
          this.callbacks.onJumpCoords?.(x, y);
        }
      })
    );
    this.bodyEl.querySelectorAll("[data-detonate-mf]").forEach((btn) =>
      btn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        const mfId = Number(btn.dataset.detonateMf);
        if (!mfId) return;
        this.callbacks.updateOrders?.((orders) => {
          const cur = new Set(orders.detonate_minefields || []);
          if (cur.has(mfId)) cur.delete(mfId);
          else cur.add(mfId);
          orders.detonate_minefields = [...cur];
        });
      })
    );
  }

  renderEmpireMiningSummary(gs) {
    let ti = 0;
    let tb = 0;
    let tg = 0;
    for (const p of gs.view.owned_planets || []) {
      const m = planetMiningRate(gs, p);
      ti += m.ironium;
      tb += m.boranium;
      tg += m.germanium;
    }
    const tot = ti + tb + tg;
    return `<span class="mono muted" style="font-size:calc(12.5px * var(--fs-scale));" title="Total annual mineral extraction across all owned colonies (including AR orbital remote mining)">Mining: <span class="iron-color">+${ti}</span>/<span class="bor-color">+${tb}</span>/<span class="germ-color">+${tg}</span> kT/yr (+${tot})</span>`;
  }

  renderAllEmpiresPlanetsTable(gs) {
    const omni = gs.omniscient || {};
    const empById = new Map((gs.spectator_empires || []).map((e) => [e.id, e]));
    const repsById = new Map((gs.view?.planet_reports || []).map((r) => [r.id, r]));
    const rows = (omni.planets || [])
      .filter((p) => p.owner != null)
      .sort((a, b) => (b.population || 0) - (a.population || 0) || a.id - b.id);
    const body = rows
      .map((p) => {
        const empSum = empById.get(p.owner);
        const ownerEmp = omni.empires?.[String(p.owner)] || omni.empires?.[p.owner];
        const rep = repsById.get(p.id);
        const res = ownerEmp ? colonyGrossRes(p, ownerEmp, rep) : 0;
        const sb = p.starbase
          ? (ownerEmp?.designs || []).find((d) => d.id === p.starbase)?.name || "Yes"
          : "—";
        return `<tr class="clickable" data-jump-planet="${p.id}">
          <td><strong>${escHtml(p.name)}</strong></td>
          <td><span class="victory-emp-dot" style="background:${empireColor(p.owner)};display:inline-block;margin-right:4px;"></span>${escHtml(empSum?.name || `Empire #${p.owner}`)}</td>
          <td class="mono">${rep?.hab_now != null ? `${rep.hab_now}%` : "—"}</td>
          <td class="mono">${escHtml(formatCompactPop(p.population || 0))}</td>
          <td class="mono">${p.mines || 0} / ${p.factories || 0}</td>
          <td class="mono">${p.defenses || 0}</td>
          <td class="mono">${fmtCompactKt(res)}</td>
          <td>${escHtml(sb)}</td>
        </tr>`;
      })
      .join("");
    return `<div class="report-table-wrap"><table class="report-table">
      <thead><tr><th>Planet</th><th>Owner</th><th>Hab</th><th>Pop</th><th>Mines / Fac</th><th>Def</th><th>Res/yr</th><th>Starbase</th></tr></thead>
      <tbody>${body || `<tr><td colspan="8" class="muted">No colonized planets</td></tr>`}</tbody>
    </table></div>`;
  }

  renderAllEmpiresFleetsTable(gs) {
    const omni = gs.omniscient || {};
    const empById = new Map((gs.spectator_empires || []).map((e) => [e.id, e]));
    const rows = [...(omni.fleets || [])]
      .map((fl) => {
        const ships = Object.values(fl.ships || {}).reduce((a, b) => a + Number(b || 0), 0);
        const dStats =
          omni.design_stats_by_empire?.[String(fl.owner)] ||
          omni.design_stats_by_empire?.[fl.owner] ||
          {};
        let mass = 0;
        for (const [did, cnt] of Object.entries(fl.ships || {})) {
          mass += (dStats[String(did)]?.mass || dStats[Number(did)]?.mass || 0) * Number(cnt || 0);
        }
        return { fl, ships, mass };
      })
      .sort((a, b) => b.mass - a.mass || b.ships - a.ships || a.fl.id - b.fl.id);
    const body = rows
      .map(({ fl, ships, mass }) => {
        const empSum = empById.get(fl.owner);
        const wp0 = (fl.waypoints || [])[0];
        const dest = wp0
          ? wp0.planet_id != null
            ? (omni.planets || []).find((p) => p.id === wp0.planet_id)?.name || `#${wp0.planet_id}`
            : wp0.target_fleet_id != null
              ? `Int #${wp0.target_fleet_id}`
              : `(${Math.round(wp0.x)}, ${Math.round(wp0.y)})`
          : "Idle";
        return `<tr class="clickable" data-jump-fleet="${fl.id}">
          <td><strong>${escHtml(fl.name)}</strong></td>
          <td><span class="victory-emp-dot" style="background:${empireColor(fl.owner)};display:inline-block;margin-right:4px;"></span>${escHtml(empSum?.name || `Empire #${fl.owner}`)}</td>
          <td class="mono">${ships}</td>
          <td class="mono">${fmtCompactKt(mass)} kT</td>
          <td class="mono muted">${escHtml(resolveFleetLocationLabel(gs, fl.x, fl.y))}</td>
          <td>${escHtml(dest)}</td>
          <td class="mono">${(fl.fuel || 0).toLocaleString()} mg</td>
        </tr>`;
      })
      .join("");
    return `<div class="report-table-wrap"><table class="report-table">
      <thead><tr><th>Fleet</th><th>Owner</th><th>Ships</th><th>Mass</th><th>Location</th><th>Destination</th><th>Fuel</th></tr></thead>
      <tbody>${body || `<tr><td colspan="7" class="muted">No active fleets</td></tr>`}</tbody>
    </table></div>`;
  }

  renderPlanetsTable(gs) {
    const designs = new Map(gs.view.empire.designs.map((d) => [d.id, d.name]));
    const reportsById = new Map(gs.view.planet_reports.map((pr) => [pr.id, pr]));
    const rows = gs.view.owned_planets.map((p) => {
      const rep = reportsById.get(p.id);
      const habNow = rep?.hab_now ?? 100;
      const habAfter = rep?.hab_after_terraform ?? habNow;
      const maxPop = rep?.max_pop ?? (habNow > 0 ? Math.max(1000, Math.floor((habNow / 100) * 1_000_000)) : 0);
      const capPct = maxPop > 0 ? (p.population / maxPop) * 100 : habNow <= 0 ? 999 : 0;
      const race = gs.view.empire?.race;
      const isArOrbital = race?.prt === "Ar" && Boolean(p.is_orbital_colony);
      const maxMineOps = isArOrbital ? 0 : Math.max(1, Math.floor((p.population * (race?.mine_operable ?? 10)) / 10_000));
      const maxFacOps = isArOrbital ? 0 : Math.max(1, Math.floor((p.population * (race?.factory_operable ?? 10)) / 10_000));
      const opM = isArOrbital ? 0 : Math.min(p.mines, maxMineOps);
      const opF = isArOrbital ? 0 : Math.min(p.factories, maxFacOps);
      const res = colonyGrossRes(p, gs.view.empire, rep);
      const mining = planetMiningRate(gs, p);
      const q = effectivePlanetQueue(gs, p);
      const firstQ = q[0]
        ? `${q[0].count}x ${parseQueueKind(q[0].kind).label || designs.get(parseQueueKind(q[0].kind).designId) || "Item"}`
        : "Idle (Tech)";
      const routeId = effectivePlanetRoute(gs, p);
      const drvW = p.starbase ? gs.design_stats?.[String(p.starbase)]?.driver_warp || 0 : 0;
      const [pktDest, pktWarp] = effectivePlanetPacketOrder(gs, p);
      const sbHasScan = p.starbase && (gs.design_stats?.[String(p.starbase)]?.scanner_range > 0 || gs.design_stats?.[String(p.starbase)]?.pen_scanner_range > 0);
      return {
        p,
        habNow,
        habAfter,
        idle: isPlanetIdle(gs, p),
        capPct,
        opM,
        opF,
        res,
        mining,
        mineYr: mining.total,
        sbName: p.starbase ? designs.get(p.starbase) || "Yes" : "—",
        scanTxt: p.has_scanner ? (sbHasScan ? "Yes+SB" : "Yes") : sbHasScan ? "SB" : "—",
        routeTxt: routeId ? reportsById.get(routeId)?.name || `#${routeId}` : "—",
        pktTxt: pktDest ? `${reportsById.get(pktDest)?.name || `#${pktDest}`} (W${pktWarp > 0 ? pktWarp : drvW})` : "—",
        firstQ,
      };
    });

    let filteredRows = this.idlePlanetsOnly ? rows.filter((r) => r.idle) : rows;
    const { key, dir } = this.planetSort;
    filteredRows.sort((a, b) => {
      const va = key === "name" ? a.p.name : key === "pop" ? a.p.population : key === "res" ? a.res : a[key];
      const vb = key === "name" ? b.p.name : key === "pop" ? b.p.population : key === "res" ? b.res : b[key];
      if (typeof va === "string") return va.localeCompare(vb) * dir;
      return ((va || 0) - (vb || 0)) * dir;
    });

    const body = filteredRows
      .map((r) => {
        const capCls = r.capPct >= 25 && r.capPct <= 40 ? "accent" : r.capPct > 100 ? "" : r.capPct > 95 ? "germ-color" : "";
        const capStyle = r.capPct > 100 ? ' style="color:var(--danger-text);font-weight:700;"' : "";
        const mineTitle = `Total: +${r.mineYr} kT/yr${r.mining.remote.fleetCount > 0 ? ` (${r.mining.remote.fleetCount} remote miner${r.mining.remote.fleetCount > 1 ? "s" : ""})` : ""}`;
        const surfTitle = `Surface I:${r.p.surface.ironium.toLocaleString()} / B:${r.p.surface.boranium.toLocaleString()} / G:${r.p.surface.germanium.toLocaleString()} kT`;
        return `<tr class="clickable" data-jump-planet="${r.p.id}">
          <td class="cell-ellipsis" title="${escHtml(r.p.name)}"><strong>${escHtml(r.p.name)}</strong></td>
          <td class="mono">${r.habNow}%${r.habAfter > r.habNow ? `→${r.habAfter}%` : ""}</td>
          <td class="mono ${capCls}"${capStyle}>${r.capPct.toFixed(1)}%</td>
          <td class="mono" title="${r.p.population.toLocaleString()} colonists">${escHtml(formatCompactPop(r.p.population))}</td>
          <td class="mono">${r.opM}/${r.p.mines}</td>
          <td class="mono">${r.opF}/${r.p.factories}</td>
          <td class="mono">${r.p.defenses || 0}</td>
          <td class="mono">${fmtCompactKt(r.res)}</td>
          <td class="mono" title="${escHtml(surfTitle)}"><span class="iron-color">${fmtCompactKt(r.p.surface.ironium)}</span>/<span class="bor-color">${fmtCompactKt(r.p.surface.boranium)}</span>/<span class="germ-color">${fmtCompactKt(r.p.surface.germanium)}</span></td>
          <td class="mono" title="${escHtml(mineTitle)}"><span class="${r.mining.ironium > 0 ? "iron-color" : "muted"}">+${r.mining.ironium}</span>/<span class="${r.mining.boranium > 0 ? "bor-color" : "muted"}">+${r.mining.boranium}</span>/<span class="${r.mining.germanium > 0 ? "germ-color" : "muted"}">+${r.mining.germanium}</span></td>
          <td class="cell-ellipsis" title="${escHtml(r.sbName)}">${escHtml(r.sbName)}</td>
          <td class="mono">${escHtml(r.scanTxt)}</td>
          <td class="muted cell-ellipsis" title="${escHtml(r.routeTxt)}">${escHtml(r.routeTxt)}</td>
          <td class="muted cell-ellipsis" title="${escHtml(r.pktTxt)}">${escHtml(r.pktTxt)}</td>
          <td class="muted cell-ellipsis" title="${escHtml(r.firstQ)}">${escHtml(r.firstQ)}</td>
        </tr>`;
      })
      .join("");

    return `<div class="muted mobile-only swipe-hint" style="font-size:calc(12px * var(--fs-scale));margin-bottom:4px;">Swipe table horizontally to view all columns &rarr;</div>
    <div class="report-table-wrap">
      <table class="report-table">
        <thead><tr>
          <th data-psort="name">Planet${sortArrow(this.planetSort, "name")}</th>
          <th data-psort="habNow" title="Current % (Max Terraformed %)">Hab${sortArrow(this.planetSort, "habNow")}</th>
          <th data-psort="capPct" title="25–40% = peak colony breeder efficiency">% Cap${sortArrow(this.planetSort, "capPct")}</th>
          <th data-psort="pop" title="Colony Population">Pop${sortArrow(this.planetSort, "pop")}</th>
          <th data-psort="opM" title="Operating / Built Mines">Mines${sortArrow(this.planetSort, "opM")}</th>
          <th data-psort="opF" title="Operating / Built Factories">Fac${sortArrow(this.planetSort, "opF")}</th>
          <th title="Planetary Defenses">Def</th>
          <th data-psort="res">Res/yr${sortArrow(this.planetSort, "res")}</th>
          <th title="Surface Ironium / Boranium / Germanium (kT)">I/B/G</th>
          <th data-psort="mineYr" title="Annual Mining Rate: +Ironium / +Boranium / +Germanium (kT/yr) — click to sort by total kT/yr">Mine/yr${sortArrow(this.planetSort, "mineYr")}</th>
          <th>Starbase</th>
          <th>Scan</th>
          <th>Route</th>
          <th>Packet</th>
          <th>Top Queue</th>
        </tr></thead>
        <tbody>${body}</tbody>
      </table>
    </div>`;
  }

  renderFleetsTable(gs) {
    const reportsById = new Map(gs.view.planet_reports.map((p) => [p.id, p]));
    const ownedFleetIds = new Set(gs.view.owned_fleets.map((f) => f.id));
    let rows = gs.view.owned_fleets.map((fl) => {
      const ships = Object.values(fl.ships || {}).reduce((a, b) => a + b, 0);
      const wps = effectiveFleetWaypoints(gs, fl);
      const wpIdx = Math.max(
        0,
        wps.findIndex(
          (w) =>
            Math.hypot(w.x - fl.x, w.y - fl.y) >= 0.5 ||
            (w.task && w.task !== "None") ||
            w.target_fleet_id != null
        )
      );
      const wpActive = wps[wpIdx];
      const idle = isFleetIdle(gs, fl);
      const guarding = !idle && isFleetGuarding(gs, fl);
      const status = idle ? "idle" : guarding ? "guard" : "active";
      const mapStatus = describeFleetMapStatus(gs, fl);
      const bp = effectiveFleetBattlePlan(gs, fl);
      let dest = "Idle";
      let eta = "—";
      if (guarding) {
        dest = "Guard / Hold";
        eta = "Holding";
      } else if (!idle && wpActive) {
        const routeSim = simulateFleetRouteFuel(gs, fl, wps);
        const legSim = routeSim.legs[wpIdx];
        const gateDest = legSim?.gate?.destPlanet;
        const pr = gateDest || (wpActive.planet_id != null ? reportsById.get(wpActive.planet_id) : null);
        dest = wpActive.target_fleet_id
          ? `${ownedFleetIds.has(wpActive.target_fleet_id) ? "Rendezvous" : "Intercept"} #${wpActive.target_fleet_id}`
          : pr
            ? pr.name
            : `(${Math.round(wpActive.x)}, ${Math.round(wpActive.y)})`;
        if (legSim?.isStargate) {
          eta = `${legSim.etaYr} yr (Gate${legSim.gate?.ok === false ? " ERR" : ""})`;
        } else {
          const dist = Math.hypot(wpActive.x - fl.x, wpActive.y - fl.y);
          const w = Math.max(1, wpActive.warp || 5);
          const yr = legSim?.etaYr ?? Math.ceil(Math.max(0, dist - 0.05) / (w * w));
          eta = `${yr} yr (W${w}${legSim?.runsDry ? " DRY" : ""})`;
        }
      }
      return {
        fl,
        ships,
        dest,
        eta,
        bp,
        fuelCap: fleetFuelCapacity(gs, fl),
        cloakPct: fleetCloakPct(gs, fl),
        cargoKt: fleetUsedCargo(fl),
        status,
        statusTitle: mapStatus.label,
      };
    });

    if (this.fleetStatusFilter !== "all") {
      rows = rows.filter((r) => r.status === this.fleetStatusFilter);
    }

    const STATUS_RANK = { idle: 0, guard: 1, active: 2 };
    const { key, dir } = this.fleetSort;
    rows.sort((a, b) => {
      const va =
        key === "name"
          ? a.fl.name
          : key === "cargoKt"
            ? a.cargoKt
            : key === "status"
              ? STATUS_RANK[a.status]
              : a.ships;
      const vb =
        key === "name"
          ? b.fl.name
          : key === "cargoKt"
            ? b.cargoKt
            : key === "status"
              ? STATUS_RANK[b.status]
              : b.ships;
      if (typeof va === "string") return va.localeCompare(vb) * dir;
      if (va !== vb) return (va - vb) * dir;
      return a.fl.name.localeCompare(b.fl.name);
    });

    const isReadOnly = Boolean(gs.spectator);
    this._visibleFleetIds = rows.map((r) => r.fl.id);
    const allChecked = rows.length > 0 && rows.every((r) => this.selectedFleetIds.has(r.fl.id));
    const selectedRows = rows.filter((r) => this.selectedFleetIds.has(r.fl.id));
    const canGuardCount = selectedRows.filter((r) => r.status !== "guard").length;
    const canReleaseCount = selectedRows.filter((r) => r.status === "guard").length;

    const bulkBarHtml = isReadOnly
      ? ""
      : `<div class="fleet-report-bulk-bar ${selectedRows.length ? "" : "none-selected"}">
          <span class="muted">Selected: <strong>${selectedRows.length}</strong> / ${rows.length}</span>
          <div class="row-actions" style="gap:6px;flex-wrap:wrap;">
            <button type="button" id="rep-fleets-bulk-guard" class="btn btn-sm" ${canGuardCount === 0 ? "disabled" : ""}>Set Guard (${canGuardCount})</button>
            <button type="button" id="rep-fleets-bulk-release" class="btn btn-sm" ${canReleaseCount === 0 ? "disabled" : ""}>Release Guard (${canReleaseCount})</button>
            <button type="button" id="rep-fleets-clear-sel" class="btn btn-sm" ${selectedRows.length === 0 ? "disabled" : ""}>Clear</button>
          </div>
        </div>`;

    const body = rows
      .map((r) => {
        const badgeCls =
          r.status === "guard" ? "badge-ok" : r.status === "idle" ? "badge-warn" : "badge-info";
        const badgeLbl = r.status === "guard" ? "Guard" : r.status === "idle" ? "Idle" : "Active";
        const isChecked = this.selectedFleetIds.has(r.fl.id);
        const fleetCell = isReadOnly
          ? `<strong>${escHtml(r.fl.name)}</strong>`
          : `<span class="fleet-name-cell"><input type="checkbox" data-rep-fleet-select="${r.fl.id}" ${isChecked ? "checked" : ""} aria-label="Select ${escHtml(r.fl.name)}" /><strong>${escHtml(r.fl.name)}</strong></span>`;
        const actionCell = isReadOnly
          ? ""
          : `<td><button type="button" class="btn btn-sm" data-rep-fleet-hold="${r.fl.id}">${r.status === "guard" ? "Release" : "Guard"}</button></td>`;
        return `<tr class="clickable" data-jump-fleet="${r.fl.id}">
          <td>${fleetCell}</td>
          <td><span class="badge ${badgeCls}" title="${escHtml(r.statusTitle)}">${badgeLbl}</span></td>
          <td class="mono">${r.ships}</td>
          <td class="mono muted">${escHtml(resolveFleetLocationLabel(gs, r.fl.x, r.fl.y))}</td>
          <td>${escHtml(r.dest)}</td>
          <td class="mono">${escHtml(r.eta)}</td>
          <td class="mono">${r.fl.fuel ?? 0}/${r.fuelCap} mg</td>
          <td class="mono">${r.cloakPct > 0 ? `${r.cloakPct}%` : "—"}</td>
          <td class="mono">${r.fl.cargo_colonists ? `${r.fl.cargo_colonists} col ` : ""}${r.cargoKt} kT</td>
          <td class="muted">${escHtml(r.bp?.tactic || "MaximizeDamage")}</td>
          ${actionCell}
        </tr>`;
      })
      .join("");

    const fleetThContent = isReadOnly
      ? `Fleet${sortArrow(this.fleetSort, "name")}`
      : `<span class="fleet-name-cell"><input type="checkbox" id="rep-fleet-select-all" ${allChecked ? "checked" : ""} ${rows.length === 0 ? "disabled" : ""} aria-label="Select all visible fleets" /><span>Fleet${sortArrow(this.fleetSort, "name")}</span></span>`;
    const colSpan = isReadOnly ? 10 : 11;

    return `${bulkBarHtml}<div class="muted mobile-only swipe-hint" style="font-size:calc(12px * var(--fs-scale));margin-bottom:4px;">Swipe table horizontally to view all columns &rarr;</div>
    <div class="report-table-wrap">
      <table class="report-table">
        <thead><tr>
          <th data-fsort="name">${fleetThContent}</th>
          <th data-fsort="status">Status${sortArrow(this.fleetSort, "status")}</th>
          <th data-fsort="ships">Ships${sortArrow(this.fleetSort, "ships")}</th>
          <th>Location</th>
          <th>Destination</th>
          <th>ETA</th>
          <th>Fuel</th>
          <th>Cloak</th>
          <th data-fsort="cargoKt">Cargo${sortArrow(this.fleetSort, "cargoKt")}</th>
          <th>Tactic</th>
          ${isReadOnly ? "" : "<th>Order</th>"}
        </tr></thead>
        <tbody>${body || `<tr><td colspan="${colSpan}" class="muted">No matching fleets.</td></tr>`}</tbody>
      </table>
    </div>`;
  }

  renderMinefieldsTable(gs) {
    const mines = gs.view.visible_minefields || [];
    const isSd = gs.view.empire?.race?.prt === "Sd";
    const detSet = new Set(gs.staged_orders?.detonate_minefields || []);
    const body = mines
      .map((m) => {
        const radius = Math.sqrt(Math.max(0, m.mines || 0)).toFixed(1);
        const ownerTxt =
          m.owner === gs.human_empire_id
            ? "Yours"
            : isTeammate(gs, m.owner)
              ? `Ally (#${m.owner})`
              : `Empire #${m.owner}`;
        const canDet = isSd && m.owner === gs.human_empire_id && m.mine_type === "Standard";
        const isArmed = detSet.has(m.id);
        return `<tr class="clickable" data-jump-coords="${m.x},${m.y}">
          <td>#${m.id}</td>
          <td>${escHtml(ownerTxt)}</td>
          <td>${escHtml(m.mine_type)}</td>
          <td class="mono muted">(${Math.round(m.x)}, ${Math.round(m.y)})</td>
          <td class="mono">${(m.mines || 0).toLocaleString()}</td>
          <td class="mono">${radius} ly</td>
          ${isSd ? `<td>${canDet ? `<button class="btn btn-sm ${isArmed ? "btn-danger" : ""}" data-detonate-mf="${m.id}">${isArmed ? "Cancel Detonate" : "Detonate"}</button>` : "—"}</td>` : ""}
        </tr>`;
      })
      .join("");
    return `<div class="report-table-wrap">
      <table class="report-table">
        <thead><tr>
          <th>ID</th><th>Owner</th><th>Type</th><th>Center</th><th>Mines</th><th>Radius</th>${isSd ? "<th>SD Action</th>" : ""}
        </tr></thead>
        <tbody>${body || `<tr><td colspan="${isSd ? 7 : 6}" class="muted">No minefields in scanner range.</td></tr>`}</tbody>
      </table>
    </div>`;
  }

  renderPacketsTable(gs) {
    const packets = gs.view.visible_packets || [];
    const reportsById = new Map(gs.view.planet_reports.map((p) => [p.id, p]));
    const body = packets
      .map((p) => {
        const dest = reportsById.get(p.dest_planet_id);
        const dist = dest ? Math.hypot(dest.x - p.x, dest.y - p.y) : 0;
        const spd = Math.max(1, p.warp * p.warp);
        const eta = dest ? `${Math.ceil(dist / spd)} yr` : "—";
        const mins = p.minerals || {};
        const over = p.warp > p.safe_warp ? ` (decay +${p.warp - p.safe_warp})` : "";
        return `<tr class="clickable" data-jump-coords="${p.x},${p.y}">
          <td>#${p.id}</td>
          <td>${p.owner === gs.human_empire_id ? "Yours" : isTeammate(gs, p.owner) ? `Ally (#${p.owner})` : `Empire #${p.owner}`}</td>
          <td>${escHtml(dest?.name || `Planet #${p.dest_planet_id}`)}</td>
          <td class="mono muted">(${Math.round(p.x)}, ${Math.round(p.y)})</td>
          <td class="mono">W${p.warp}${escHtml(over)}</td>
          <td class="mono">${eta}</td>
          <td class="mono"><span class="iron-color">${mins.ironium || 0}</span>/<span class="bor-color">${mins.boranium || 0}</span>/<span class="germ-color">${mins.germanium || 0}</span> kT</td>
        </tr>`;
      })
      .join("");
    return `<div class="report-table-wrap">
      <table class="report-table">
        <thead><tr>
          <th>ID</th><th>Owner</th><th>Destination</th><th>Position</th><th>Warp</th><th>ETA</th><th>Minerals I/B/G</th>
        </tr></thead>
        <tbody>${body || '<tr><td colspan="7" class="muted">No mineral packets detected.</td></tr>'}</tbody>
      </table>
    </div>`;
  }

  renderEnemyDesigns(gs) {
    const entries = Object.entries(gs.view.empire.seen_designs || {});
    if (!entries.length) {
      return `<div class="panel-box muted">No enemy blueprints captured yet. Combat encounters in the 10×10 battle board record enemy component loadouts here!</div>`;
    }
    const compMap = new Map((this.catalog?.components || []).map((c) => [c.id, c]));
    return `<div class="tech-grid">${entries
      .map(([key, d]) => {
        const [empId] = key.split(":");
        const slots = (d.slots || [])
          .filter((s) => s.count > 0)
          .map((s) => {
            const spec = compMap.get(s.component);
            return `<div class="mono" style="font-size:calc(12.5px * var(--fs-scale));">${s.count}x ${escHtml(spec?.name || s.component)} <span class="muted">(${escHtml(componentStatsSummary(spec))})</span></div>`;
          })
          .join("");
        return `<div class="tech-card">
          <div class="row-between"><strong>${escHtml(d.name)}</strong><span class="badge badge-danger">Emp #${escHtml(empId)}</span></div>
          <div class="muted" style="font-size:calc(12.5px * var(--fs-scale));">Hull: ${escHtml(d.hull)}</div>
          ${slots}
        </div>`;
      })
      .join("")}</div>`;
  }

  renderSurveyedTable(gs, ownSet) {
    const raw = (gs.view.planet_reports || []).filter((pr) => !ownSet.has(pr.id) && pr.intel);
    const classify = (pr) => {
      const h = pr.hab_now ?? -100;
      const ha = pr.hab_after_terraform ?? h;
      if (h > 0) return "green";
      if (ha > 0) return "yellow";
      return "red";
    };
    let rows = raw.filter((pr) => {
      const band = classify(pr);
      if (this.surveyedFilter !== "all" && band !== this.surveyedFilter) return false;
      const h = pr.hab_now ?? -100;
      return h >= this.surveyedMinHab;
    });
    const { key, dir } = this.surveyedSort;
    rows.sort((a, b) => {
      const concA = (a.intel?.concentrations?.ironium || 0) + (a.intel?.concentrations?.boranium || 0) + (a.intel?.concentrations?.germanium || 0);
      const concB = (b.intel?.concentrations?.ironium || 0) + (b.intel?.concentrations?.boranium || 0) + (b.intel?.concentrations?.germanium || 0);
      const va =
        key === "name" ? a.name
          : key === "hab" ? (a.hab_now ?? -999)
          : key === "terra" ? (a.hab_after_terraform ?? a.hab_now ?? -999)
          : key === "conc" ? concA
          : (a.intel?.last_seen_year || 0);
      const vb =
        key === "name" ? b.name
          : key === "hab" ? (b.hab_now ?? -999)
          : key === "terra" ? (b.hab_after_terraform ?? b.hab_now ?? -999)
          : key === "conc" ? concB
          : (b.intel?.last_seen_year || 0);
      if (typeof va === "string") return va.localeCompare(vb) * dir;
      return ((va || 0) - (vb || 0)) * dir;
    });

    const toolbar = `
      <div class="row-between reports-filter" style="flex-wrap:wrap;gap:8px;margin:8px 0;">
        <div class="quick-list">
          <button class="quick-chip ${this.surveyedFilter === "all" ? "active" : ""}" data-survey-filter="all">All (${raw.length})</button>
          <button class="quick-chip ${this.surveyedFilter === "green" ? "active" : ""}" data-survey-filter="green">Green</button>
          <button class="quick-chip ${this.surveyedFilter === "yellow" ? "active" : ""}" data-survey-filter="yellow">Yellow (Terra)</button>
          <button class="quick-chip ${this.surveyedFilter === "red" ? "active" : ""}" data-survey-filter="red">Red (Hostile)</button>
        </div>
        <label class="row-actions muted" style="font-size:calc(12.5px * var(--fs-scale));">
          Min Hab %
          <input id="rep-surveyed-min-hab" type="number" min="-100" max="100" value="${this.surveyedMinHab}" style="width:68px;" />
        </label>
      </div>
    `;

    const body = rows
      .map((pr) => {
        const intel = pr.intel;
        const isAllyPlanet = Boolean(intel.owner && isTeammate(gs, intel.owner));
        const sbTag =
          intel.owner && intel.has_starbase
            ? ` <span class="badge ${isAllyPlanet ? "badge-info" : "badge-danger"}">SB</span>`
            : "";
        const ownerTxt = intel.owner
          ? isAllyPlanet
            ? `Ally (#${intel.owner})`
            : `Emp #${intel.owner}`
          : "Unowned";
        const hab = pr.hab_now ?? "—";
        const terra = pr.hab_after_terraform != null && pr.hab_after_terraform > (pr.hab_now ?? -999) ? `→${pr.hab_after_terraform}%` : "";
        const c = intel.concentrations || { ironium: 0, boranium: 0, germanium: 0 };
        const rm = intel.concentrations ? planetMiningRate(gs, pr) : null;
        const rmTxt =
          rm && rm.remote.fleetCount > 0
            ? ` <span class="muted" title="Active Remote Mining (${rm.remote.fleetCount} fleet${rm.remote.fleetCount > 1 ? "s" : ""})">(+${rm.ironium}/+${rm.boranium}/+${rm.germanium}/yr)</span>`
            : "";
        const band = classify(pr);
        const dotColor =
          band === "green"
            ? "var(--dot-unowned)"
            : band === "yellow"
              ? "var(--dot-terra)"
              : "var(--dot-hostile)";
        return `<tr class="clickable" data-jump-planet="${pr.id}">
          <td><span style="display:inline-block;width:9px;height:9px;border-radius:50%;background:${dotColor};margin-right:6px;"></span><strong>${escHtml(pr.name)}</strong></td>
          <td>${escHtml(ownerTxt)}${sbTag}</td>
          <td class="mono">${hab}%${terra}</td>
          <td class="mono"><span class="iron-color">${c.ironium}%</span> / <span class="bor-color">${c.boranium}%</span> / <span class="germ-color">${c.germanium}%</span>${rmTxt}</td>
          <td class="mono muted">Yr ${intel.last_seen_year}</td>
        </tr>`;
      })
      .join("");

    return `${toolbar}<div class="report-table-wrap">
      <table class="report-table">
        <thead><tr>
          <th class="sortable" data-ssort="name">World${sortArrow(this.surveyedSort, "name")}</th>
          <th>Owner</th>
          <th class="sortable" data-ssort="hab">Hab% (Terra)${sortArrow(this.surveyedSort, "hab")}</th>
          <th class="sortable" data-ssort="conc">Conc I/B/G${sortArrow(this.surveyedSort, "conc")}</th>
          <th class="sortable" data-ssort="seen">Last Scan${sortArrow(this.surveyedSort, "seen")}</th>
        </tr></thead>
        <tbody>${body || '<tr><td colspan="5" class="muted">No surveyed worlds match current filters.</td></tr>'}</tbody>
      </table>
    </div>`;
  }
}
