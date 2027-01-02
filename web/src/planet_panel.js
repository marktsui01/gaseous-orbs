import {
  adjustQueueItemCount,
  appendQueueItem,
  armTwoClickConfirm,
  colonyGrossRes,
  computeDesignMergeGroups,
  computeOrbitalCargoPlan,
  computeProportionalCargoSplit,
  defenseCoveragePct,
  effectiveFleetBattlePlan,
  effectiveFleetRepeatOrders,
  effectiveFleetWaypoints,
  effectiveNextResearch,
  effectivePlanetPacketOrder,
  effectivePlanetQueue,
  effectivePlanetRoute,
  escHtml,
  estimatedResearchRpYr,
  estimateLegFuel,
  estimatePacketLaunchTurns,
  estimatePlanetPopDelta,
  findStargatePlanetAt,
  fleetCanColonize,
  fleetCargoCapacity,
  fleetCloakPct,
  fleetFreeWarp,
  fleetFuelCapacity,
  fleetHasBombs,
  fleetHasRadiatingEngine,
  fleetMaxWarp,
  fleetUsedCargo,
  formatGravTick,
  formatRadTick,
  formatScannedFleetMotion,
  formatTempTick,
  hasQueuePartialProgress,
  isFleetGuarding,
  isFleetIdle,
  isInvasionSuccessLog,
  isOrderWarningLog,
  isPatrolWaypoint,
  isPlanetIdle,
  isTeammate,
  listStargatePlanets,
  moveWaypoint,
  parseQueueKind,
  planetMiningRate,
  planetScannerCombinedRanges,
  raceQueueUnitCost,
  resolveBattleLocationTarget,
  resolveFleetLocationLabel,
  resolveLogEntryTarget,
  resolveWaypointTarget,
  sanitizeQueueTemplate,
  simulateFleetRouteFuel,
  starbaseUpgradeCost,
  toggleFleetHoldWaypoints,
  zeroCost,
} from "./api.js";
import { sameQueue, templateForPlanet, templateItemsFrom } from "./colony_template.js";
import { empireColor, formatCompactMass, formatCompactPop } from "./starmap.js";

const BATTLE_PRIORITIES = [
  "ArmedShips",
  "Starbases",
  "BombersFreighters",
  "CapitalShips",
  "Any",
];
const BATTLE_TACTICS = ["MaximizeDamage", "Kite", "MinimizeSelfDamage", "Disengage"];
const WAYPOINT_TASKS = [
  "None",
  "Hold",
  "Colonize",
  "Bombard",
  "Scrap",
  "UnloadAll",
  "Route",
  "RemoteMine",
  "Stargate",
  "Wormhole",
  "StealCargo",
  "LayMines",
  "Patrol",
  "Transport",
];
const PACKET_KINDS = [
  { kind: "PacketIronium", label: "+100kT Iron" },
  { kind: "PacketBoranium", label: "+100kT Bor" },
  { kind: "PacketGermanium", label: "+100kT Germ" },
  { kind: "PacketMixed", label: "+120kT Mix" },
];
const AUTO_PACKET_KINDS = [
  { kind: "AutoPacketIronium", label: "+Auto Iron" },
  { kind: "AutoPacketBoranium", label: "+Auto Bor" },
  { kind: "AutoPacketGermanium", label: "+Auto Germ" },
  { kind: "AutoPacketMixed", label: "+Auto Mix" },
];
const CARGO_CHANNELS = [
  { key: "ironium", label: "Ironium (kT)" },
  { key: "boranium", label: "Boranium (kT)" },
  { key: "germanium", label: "Germanium (kT)" },
  { key: "colonists", label: "Colonists (#)" },
  { key: "fuel", label: "Fuel (mg)" },
];
const CARGO_UNIT_MODES = new Set([
  "NoAction",
  "UnloadAll",
  "LoadAll",
  "LoadOptimal",
  "LoadDunnage",
]);
const CARGO_MODES = [
  { value: "NoAction", label: "No Action" },
  { value: "LoadAll", label: "Load All" },
  { value: "UnloadAll", label: "Unload All" },
  { value: "LoadAmount", label: "Load Amount" },
  { value: "UnloadAmount", label: "Unload Amount" },
  { value: "SetAmountTo", label: "Set Hold To" },
  { value: "SetWaypointTo", label: "Set Planet To (Leave N)" },
  { value: "FillPct", label: "Fill Hold %" },
  { value: "WaitForPct", label: "Wait Until Hold %" },
  { value: "LoadOptimal", label: "Load Optimal" },
  { value: "LoadDunnage", label: "Load Dunnage (Spare)" },
];

function allowedCargoModesForChannel(chKey) {
  if (chKey === "fuel") {
    return CARGO_MODES.filter((m) => m.value !== "LoadDunnage" && m.value !== "SetWaypointTo");
  }
  return CARGO_MODES.filter((m) => m.value !== "LoadOptimal");
}

function cargoUnitSuffix(chKey, mode) {
  if (mode === "FillPct" || mode === "WaitForPct") return "%";
  if (chKey === "colonists") return "col";
  if (chKey === "fuel") return "mg";
  return "kT";
}
const TRANSPORT_PRESETS = {
  mineral: {
    ironium: "LoadAll",
    boranium: "LoadAll",
    germanium: "LoadAll",
    colonists: "NoAction",
    fuel: "NoAction",
  },
  passenger: {
    ironium: "NoAction",
    boranium: "NoAction",
    germanium: "NoAction",
    colonists: "LoadAll",
    fuel: "NoAction",
  },
  unload: {
    ironium: "UnloadAll",
    boranium: "UnloadAll",
    germanium: "UnloadAll",
    colonists: "UnloadAll",
    fuel: "NoAction",
  },
};

function decodeCargoAction(act) {
  if (!act || typeof act === "string") return { mode: act || "NoAction", amount: 0 };
  const [mode, val] = Object.entries(act)[0] || ["NoAction", 0];
  return { mode, amount: Number(val || 0) };
}

function encodeCargoAction(mode, amount) {
  if (CARGO_UNIT_MODES.has(mode)) return mode;
  return { [mode]: Math.max(0, Math.round(Number(amount || 0))) };
}

function taskMode(task) {
  if (typeof task === "string") return task;
  if (task && typeof task === "object") {
    if ("LayMines" in task) return "LayMines";
    if ("Patrol" in task) return "Patrol";
    if ("Stargate" in task) return "Stargate";
    if ("Transport" in task) return "Transport";
    if ("LoadMinerals" in task) return "__STRUCTURED__";
    if ("CargoTransfer" in task) return "__STRUCTURED__";
    if ("InterceptTrader" in task) return "__STRUCTURED__";
  }
  return "None";
}

function defaultTaskFor(mode, maxWarp) {
  if (mode === "LayMines") return { LayMines: { pct: 100 } };
  if (mode === "Patrol") {
    const w = Math.max(1, Math.min(10, maxWarp || 6));
    return { Patrol: { radius: 100, warp: w } };
  }
  if (mode === "Transport") {
    return {
      Transport: {
        ironium: "NoAction",
        boranium: "NoAction",
        germanium: "NoAction",
        colonists: "NoAction",
        fuel: "NoAction",
      },
    };
  }
  return mode;
}

function costString(cost) {
  if (!cost) return "—";
  const m = cost.minerals || {};
  return `R:${cost.resources} I:${m.ironium ?? 0} B:${m.boranium ?? 0} G:${m.germanium ?? 0}`;
}

export function renderInspector(container, ctx) {
  const { gameState, activeTab, selection, scannedFleet } = ctx;
  if (!gameState?.view) {
    container.innerHTML = `<div class="panel-box muted">Create or load a sector to begin.</div>`;
    return;
  }

  if (gameState.spectator_omniscient) {
    if (activeTab === "tech") {
      renderOmniscientTechAndLogTab(container, ctx);
      return;
    }
    if (activeTab === "fleet") {
      renderOmniscientFleetTab(container, ctx, scannedFleet);
      return;
    }
    renderOmniscientPlanetTab(container, ctx, selection);
    return;
  }

  if (activeTab === "tech") {
    renderTechAndLogTab(container, ctx);
  } else if (activeTab === "fleet") {
    renderFleetTab(container, ctx, scannedFleet);
  } else {
    renderPlanetTab(container, ctx, selection);
  }

  if (gameState.spectator) {
    applySpectatorReadOnlyGuard(container);
  }
}

/** Save this queue for new colonies, or fill an empty one from what was saved. */
function colonyTemplateRowHtml(ctx, queue, owned) {
  const { gameState, colonyTemplate = [] } = ctx;
  if (gameState.spectator) return "";
  const emp = gameState.view.empire;
  const saveable = templateItemsFrom(queue, emp?.designs, emp?.race?.prt === "Ar");
  const isTemplate = saveable.length > 0 && sameQueue(saveable, colonyTemplate);
  const buttons = [];
  if (isTemplate) buttons.push(`<span class="muted">Used for new colonies</span>`);
  else if (saveable.length) {
    buttons.push(`<button id="btn-colony-template-save" type="button" class="btn btn-sm" title="Offer this queue whenever you found a colony">Use for new colonies</button>`);
  } else if (!queue.length && templateForPlanet(gameState, colonyTemplate, owned).length) {
    buttons.push(`<button id="btn-colony-template-use" type="button" class="btn btn-sm btn-primary" title="Fill this queue from your new colony template">Use my template</button>`);
  }
  if (colonyTemplate.length) {
    buttons.push(`<button id="btn-colony-template-show" type="button" class="btn btn-sm">Show template</button>`);
  }
  return buttons.length ? `<div class="row-actions colony-template-row">${buttons.join("")}</div>` : "";
}

function renderPlanetTab(container, ctx, selection) {
  const { gameState, catalog } = ctx;
  const view = gameState.view;

  const idlePlanets = view.owned_planets.filter((p) => isPlanetIdle(gameState, p));
  const planetFilter = ctx.planetFilter || "all";
  const planetQuery = String(ctx.planetSearchQuery || "").trim().toLowerCase();
  const visiblePlanets = view.owned_planets.filter((p) => {
    if (planetFilter === "idle" && !isPlanetIdle(gameState, p)) return false;
    if (planetQuery && !p.name.toLowerCase().includes(planetQuery)) return false;
    return true;
  });

  const planetChips = visiblePlanets
    .map((p) => {
      const act = selection.type === "planet" && selection.id === p.id ? "active" : "";
      return `<button class="quick-chip ${act}" data-pick-planet="${p.id}">${escHtml(p.name)}</button>`;
    })
    .join("");
  const planetSearchHtml =
    view.owned_planets.length > 8
      ? `<input id="planet-quick-search" type="search" class="input-sm" value="${escHtml(ctx.planetSearchQuery || "")}" placeholder="Filter colonies..." style="width:100%;margin-bottom:6px;" aria-label="Filter owned colonies" />`
      : "";

  const pickerHtml = `
    <div class="panel-box">
      <div class="row-between" style="margin-bottom:5px;gap:6px;flex-wrap:wrap;">
        <span class="lbl">Owned Colonies (${visiblePlanets.length}/${view.owned_planets.length})</span>
        <div class="row-actions" style="gap:4px;">
          <button class="quick-chip ${planetFilter === "all" ? "active" : ""}" data-planet-filter="all">All</button>
          <button class="quick-chip ${planetFilter === "idle" ? "active" : ""}" data-planet-filter="idle">Idle (${idlePlanets.length})</button>
          <button id="btn-next-idle-planet" class="quick-chip" ${idlePlanets.length === 0 ? "disabled" : ""} title="Jump to next colony with an empty build queue">Next Idle</button>
        </div>
      </div>
      ${planetSearchHtml}
      <div class="quick-list${view.owned_planets.length > 8 ? " selector-chip-scroll" : ""}">${planetChips || `<span class="muted">${planetFilter === "idle" && !planetQuery ? "No idle colonies — all planets are building!" : "No matching colonies"}</span>`}</div>
    </div>
  `;
  // Phones fold the list into the sheet header, so what you opened comes first
  let bodyHtml = ctx.hidePicker ? "" : pickerHtml;

  const pid = selection.type === "planet" ? selection.id : view.owned_planets[0]?.id;
  const owned = view.owned_planets.find((p) => p.id === pid);
  const report = view.planet_reports.find((r) => r.id === pid);

  if (!owned && !report) {
    container.innerHTML = bodyHtml + `<div class="panel-box muted">Select a star on the starmap.</div>`;
    wirePlanetQuickPick(container, ctx);
    return;
  }

  if (!owned && report) {
    const intel = report.intel;
    const habNow = report.hab_now;
    const habAfter = report.hab_after_terraform;
    const habStr =
      habNow != null
        ? `${habNow}%${habAfter != null && habAfter > habNow ? ` <span class="muted">(→ ${habAfter}%)</span>` : ""}`
        : "?";
    const remoteMining = intel?.concentrations ? planetMiningRate(gameState, report) : null;
    bodyHtml += `<div class="panel-box">
      <div class="row-between">
        <h3>${escHtml(report.name)}</h3>
        <span class="mono muted">(${Math.round(report.x)}, ${Math.round(report.y)})</span>
      </div>
      ${
        !intel
          ? `<p class="muted">Unexplored star. Orbit with a scanner-equipped ship or cover with a penetrating scanner to survey minerals and environment.</p>`
          : (() => {
              const isAlly = Boolean(intel.owner && isTeammate(gameState, intel.owner));
              const allyGate = isAlly
                ? view.ally_stargates?.[String(report.id)] ?? view.ally_stargates?.[report.id]
                : null;
              const ownerLabel = intel.owner
                ? isAlly
                  ? `Ally (#${intel.owner})`
                  : `Empire #${intel.owner}`
                : "Unowned";
              const gateInfo =
                Array.isArray(allyGate) && allyGate.length >= 2 && allyGate[0] > 0 && allyGate[1] > 0
                  ? ` • Gate ${allyGate[0] >= 100_000 ? "∞" : `${allyGate[0]}kT`} / ${allyGate[1] >= 100_000 ? "∞" : `${allyGate[1]}ly`}`
                  : "";
              return `
            <div class="stat-grid">
              <div class="stat-cell"><div class="lbl">Owner</div><div class="val">${ownerLabel}${isAlly ? ` <span class="badge badge-info">Ally</span>` : ""}${intel.is_orbital_colony ? ` <span class="badge badge-info">Orbital</span>` : ""}</div></div>
              <div class="stat-cell"><div class="lbl">Habitability</div><div class="val ${habNow != null && habNow > 0 ? "accent" : habAfter > 0 ? "germ-color" : ""}">${habStr}</div></div>
              <div class="stat-cell"><div class="lbl">Intel Age</div><div class="val">${report.in_scanner_range ? "Live Scan" : `Yr ${intel.last_seen_year}`}</div></div>
              <div class="stat-cell"><div class="lbl">Est. Pop</div><div class="val">${intel.is_orbital_colony && intel.estimated_pop == null ? "???" : intel.estimated_pop != null ? intel.estimated_pop.toLocaleString() : "0"}</div></div>
              ${
                intel.owner
                  ? `<div class="stat-cell"><div class="lbl">Starbase</div><div class="val">${intel.has_starbase ? `<span class="badge ${isAlly ? "badge-info" : "badge-danger"}">Starbase Present</span>${escHtml(gateInfo)}` : `<span class="muted">None</span>`}</div></div>
                     <div class="stat-cell"><div class="lbl">Defenses</div><div class="val">${intel.defenses != null ? `${intel.defenses} / 100` : "?"}</div></div>`
                  : ""
              }
            </div>`;
            })() +
            `
            ${intel.env ? `<div style="margin-top:8px;">${renderEnvBars(intel.env, report.terraformed_env, view.empire.race)}</div>` : ""}
            ${
              intel.concentrations
                ? `<div style="margin-top:8px;" class="mono">Concentrations: <span class="iron-color">I:${intel.concentrations.ironium}%</span> <span class="bor-color">B:${intel.concentrations.boranium}%</span> <span class="germ-color">G:${intel.concentrations.germanium}%</span></div>${
                    remoteMining && remoteMining.remote.fleetCount > 0
                      ? `<div style="margin-top:4px;" class="mono">Remote Mining (${remoteMining.remote.fleetCount} fleet${remoteMining.remote.fleetCount > 1 ? "s" : ""}): <span class="iron-color">+${remoteMining.ironium}</span> / <span class="bor-color">+${remoteMining.boranium}</span> / <span class="germ-color">+${remoteMining.germanium}</span> kT/yr <span class="muted">(+${remoteMining.total}/yr)</span></div>`
                      : ""
                  }`
                : `<div style="margin-top:8px;" class="muted">Orbit planet with a ship for mineral survey.</div>`
            }
            ${
              intel.surface
                ? `<div style="margin-top:6px;" class="mono">Surface Ore: <span class="iron-color">I:${intel.surface.ironium}</span> <span class="bor-color">B:${intel.surface.boranium}</span> <span class="germ-color">G:${intel.surface.germanium}</span> kT</div>`
                : ""
            }
          `
      }
    </div>`;
    container.innerHTML = bodyHtml;
    wirePlanetQuickPick(container, ctx);
    return;
  }

  const race = view.empire.race;
  const maxMineOps = Math.max(1, Math.floor((owned.population * (race?.mine_operable ?? 10)) / 10_000));
  const maxFacOps = Math.max(1, Math.floor((owned.population * (race?.factory_operable ?? 10)) / 10_000));
  const opMines = Math.min(owned.mines, maxMineOps);
  const opFactories = Math.min(owned.factories, maxFacOps);
  const habNow = report?.hab_now ?? 100;
  const habAfter = report?.hab_after_terraform ?? habNow;
  const terraEnv = report?.terraformed_env ?? owned.env;
  const canTerraform =
    habAfter > habNow ||
    (terraEnv &&
      owned.env &&
      (terraEnv.grav !== owned.env.grav ||
        terraEnv.temp !== owned.env.temp ||
        terraEnv.rad !== owned.env.rad));
  const maxPop = report?.max_pop ?? (habNow > 0 ? Math.floor((habNow / 100) * 1_000_000) : 0);
  const isArOrbital = race?.prt === "Ar" && owned.is_orbital_colony;
  const capPct = maxPop > 0 ? Math.round((owned.population / maxPop) * 100) : habNow <= 0 ? 999 : 0;
  const popBadge =
    habNow <= 0
      ? `<span class="badge badge-danger" title="Hostile environment causes annual colony deaths">Hostile ${habNow}%</span>`
      : capPct >= 25 && capPct <= 40
        ? `<span class="badge badge-ok" title="Peak breeder band (25-40% cap)">${capPct}% Breeder</span>`
        : capPct > 100
          ? `<span class="badge badge-danger" title="Overcrowded (>100% cap causes die-off)">${capPct}% Crowded</span>`
          : `<span class="badge">${capPct}% Cap</span>`;

  const defenses = owned.defenses || 0;
  const defCov = defenseCoveragePct(defenses, race, view.empire.tech);
  const grossRes = colonyGrossRes(owned, view.empire, report);
  const mining = planetMiningRate(gameState, owned);
  const hwFloorActive =
    Boolean(owned.is_homeworld) &&
    ((owned.concentrations?.ironium ?? 100) <= 30 ||
      (owned.concentrations?.boranium ?? 100) <= 30 ||
      (owned.concentrations?.germanium ?? 100) <= 30);
  const miningSummaryTitle = isArOrbital
    ? `AR Orbital Mining (+I:${mining.ironium} +B:${mining.boranium} +G:${mining.germanium} kT/yr; innate orbital mines${mining.remote.fleetCount > 0 ? ` + ${mining.remote.fleetCount} remote fleet${mining.remote.fleetCount > 1 ? "s" : ""}` : " — station Robo-Miners for extra yield"})${hwFloorActive ? " • Homeworld 30% conc floor active" : ""}`
    : `Annual extraction (+I:${mining.ironium} +B:${mining.boranium} +G:${mining.germanium} kT/yr)${hwFloorActive ? " • Homeworld 30% conc floor active" : ""}`;
  const resPct =
    gameState.staged_orders?.research_pct ?? view.empire.research_pct;
  const planetRes = Math.max(0, grossRes - Math.floor((grossRes * resPct) / 100));

  const sbDesign = owned.starbase
    ? view.empire.designs.find((d) => d.id === owned.starbase)
    : null;
  const sbHull = sbDesign ? catalog?.hulls?.find((h) => h.id === sbDesign.hull) : null;
  const sbDockNote = sbHull?.dock_capacity === 0
    ? " (No Dock)"
    : sbHull?.dock_capacity != null
      ? ` (${sbHull.dock_capacity}kT Dock)`
      : "";

  const x10Active = Boolean(ctx.isMobileQueue && ctx.mobileQueueX10);
  const queue = effectivePlanetQueue(gameState, owned);
  const statsMap = gameState.design_stats || {};
  const shipDesigns = view.empire.designs.filter((d) => !statsMap[String(d.id)]?.is_starbase);
  const starbaseDesigns = view.empire.designs.filter((d) => statsMap[String(d.id)]?.is_starbase);
  const driverWarp = owned.starbase && statsMap[String(owned.starbase)]?.driver_warp
    ? statsMap[String(owned.starbase)].driver_warp
    : 0;
  const routeTarget = effectivePlanetRoute(gameState, owned);
  const [pktDest, pktWarp] = effectivePlanetPacketOrder(gameState, owned);
  const minDriverWarp = driverWarp > 0 ? Math.min(driverWarp, 5) : 0;
  const maxDriverWarp = driverWarp > 0 ? driverWarp + 3 : 0;
  const effectivePktWarp = driverWarp > 0
    ? pktWarp > 0
      ? Math.max(minDriverWarp, Math.min(maxDriverWarp, pktWarp))
      : driverWarp
    : 0;

  const unitCostFor = (kind) => {
    const raceCost = raceQueueUnitCost(kind, catalog, view.empire);
    if (raceCost) return raceCost;
    const parsed = parseQueueKind(kind);
    if (parsed.designId && statsMap[String(parsed.designId)]) {
      return statsMap[String(parsed.designId)].cost;
    }
    return null;
  };

  const labelFor = (kind) => {
    const parsed = parseQueueKind(kind);
    if (parsed.type !== "Ship" && parsed.type !== "Starbase") {
      return parsed.label;
    }
    const d = view.empire.designs.find((x) => x.id === parsed.designId);
    return d ? `${parsed.type === "Starbase" ? "SB" : "Ship"}: ${d.name}` : `Design #${parsed.designId}`;
  };

  let cumResNeed = 0;
  let starbaseScheduled = Boolean(owned.starbase);
  let activeSbId = owned.starbase || null;
  let effectiveDriverWarp = driverWarp;
  let effectiveDockCap = sbDesign ? (sbHull?.dock_capacity ?? null) : undefined;
  let availI = owned.surface.ironium || 0;
  let availB = owned.surface.boranium || 0;
  let availG = owned.surface.germanium || 0;
  const firstAutoIdx = queue.findIndex((q) => parseQueueKind(q.kind).isAuto);
  const queueHtml = queue.length
    ? queue
        .map((item, idx) => {
          const parsed = parseQueueKind(item.kind);
          let uc = unitCostFor(item.kind);
          if (parsed.type === "Starbase" && uc) {
            uc = starbaseUpgradeCost(gameState, activeSbId, parsed.designId);
          }
          const paid = item.partial_paid || zeroCost();
          const unitRes = uc?.resources ?? 0;
          const unitI = uc?.minerals?.ironium ?? 0;
          const unitB = uc?.minerals?.boranium ?? 0;
          const unitG = uc?.minerals?.germanium ?? 0;
          let etaYr = null;
          if (!parsed.isAuto) {
            const remainingResForStack = Math.max(0, unitRes - (paid.resources || 0)) + Math.max(0, item.count - 1) * unitRes;
            cumResNeed += remainingResForStack;
            etaYr =
              cumResNeed === 0
                ? 1
                : planetRes > 0
                  ? Math.max(1, Math.ceil(cumResNeed / planetRes))
                  : null;
          }

          if (parsed.type === "Starbase") {
            starbaseScheduled = true;
            activeSbId = parsed.designId;
            const qSbD = view.empire.designs.find((x) => x.id === parsed.designId);
            const qSbH = qSbD ? catalog?.hulls?.find((h) => h.id === qSbD.hull) : null;
            effectiveDockCap = qSbH?.dock_capacity ?? null;
            effectiveDriverWarp = statsMap[String(parsed.designId)]?.driver_warp || 0;
          }
          let needsSbWarn = "";
          if (parsed.type === "Ship") {
            const shipMass = statsMap[String(parsed.designId)]?.mass ?? 0;
            if (!starbaseScheduled) {
              needsSbWarn = `<span class="badge badge-danger">Needs Starbase</span>`;
            } else if (effectiveDockCap === 0) {
              needsSbWarn = `<span class="badge badge-danger">Orbital Fort: No Dock</span>`;
            } else if (effectiveDockCap != null && shipMass > effectiveDockCap) {
              needsSbWarn = `<span class="badge badge-danger">Exceeds ${effectiveDockCap}kT Dock</span>`;
            }
          }
          let pktWarn = "";
          if (parsed.isPacket) {
            if (effectiveDriverWarp <= 0) {
              pktWarn = `<span class="badge badge-danger">Needs Mass Driver</span>`;
            } else if (!pktDest) {
              pktWarn = `<span class="badge badge-danger">Needs Packet Dest</span>`;
            }
          }

          const paidI = paid.minerals?.ironium || 0;
          const paidB = paid.minerals?.boranium || 0;
          const paidG = paid.minerals?.germanium || 0;
          const needI = Math.max(0, unitI - paidI);
          const needB = Math.max(0, unitB - paidB);
          const needG = Math.max(0, unitG - paidG);

          const dimPcts = [];
          if (unitRes > 0) dimPcts.push(Math.min(100, Math.round(((paid.resources || 0) / unitRes) * 100)));
          if (unitI > 0) dimPcts.push(Math.min(100, Math.round((paidI / unitI) * 100)));
          if (unitB > 0) dimPcts.push(Math.min(100, Math.round((paidB / unitB) * 100)));
          if (unitG > 0) dimPcts.push(Math.min(100, Math.round((paidG / unitG) * 100)));
          const pctRes = dimPcts.length ? Math.min(...dimPcts) : uc ? 100 : 0;

          const germWarn = !parsed.isAuto && needG > availG
            ? `<span class="badge badge-warn">Germ short (${availG}/${needG})</span>`
            : "";
          const ironWarn = !parsed.isAuto && needI > availI
            ? `<span class="badge badge-warn">Iron short (${availI}/${needI})</span>`
            : "";
          const borWarn = !parsed.isAuto && needB > availB
            ? `<span class="badge badge-warn">Bor short (${availB}/${needB})</span>`
            : "";

          if (!parsed.isAuto) {
            const stackNeedI = needI + Math.max(0, item.count - 1) * unitI;
            const stackNeedB = needB + Math.max(0, item.count - 1) * unitB;
            const stackNeedG = needG + Math.max(0, item.count - 1) * unitG;
            availI = Math.max(0, availI - stackNeedI);
            availB = Math.max(0, availB - stackNeedB);
            availG = Math.max(0, availG - stackNeedG);
          }

          const isSingleton = parsed.type === "Scanner" || parsed.type === "Starbase";
          const inProg = hasQueuePartialProgress(item);
          const autoBadge = parsed.isAuto
            ? `<span class="badge badge-auto" title="Standing order after manual items complete (kept each turn)">AUTO</span>`
            : "";
          const inProgBadge = inProg
            ? `<span class="badge badge-info" title="1 unit has partial progress paid">In Progress</span>`
            : "";
          const paidDetail =
            paidI > 0 || paidB > 0 || paidG > 0
              ? `R:${paid.resources || 0}/${unitRes} I:${paidI}/${unitI} B:${paidB}/${unitB} G:${paidG}/${unitG}`
              : `${paid.resources || 0}/${unitRes} res`;
          const stepBtns = isSingleton
            ? ""
            : `<button class="btn-icon" data-q-step="${idx}:-5" title="Remove ${x10Active ? "50" : "5"} (Shift+Click: -50; stops at 1 if in progress)">${x10Active ? "-50" : "-5"}</button>
               <button class="btn-icon" data-q-step="${idx}:-1" title="Remove ${x10Active ? "10" : "1"} (Shift+Click: -10)">${x10Active ? "-10" : "-1"}</button>
               <button class="btn-icon" data-q-step="${idx}:1" title="Add ${x10Active ? "10" : "1"} (Shift+Click: +10)">${x10Active ? "+10" : "+1"}</button>
               <button class="btn-icon" data-q-step="${idx}:5" title="Add ${x10Active ? "50" : "5"} (Shift+Click: +50)">${x10Active ? "+50" : "+5"}</button>`;
          const upBlocked = idx === 0 || (parsed.isAuto && idx === firstAutoIdx);
          const dnBlocked =
            idx === queue.length - 1 || (!parsed.isAuto && firstAutoIdx !== -1 && idx + 1 === firstAutoIdx);
          return `<div class="queue-item">
            <div class="row-between">
              <strong>${item.count}x ${escHtml(labelFor(item.kind))} ${autoBadge}</strong>
              <span class="mono muted" style="font-size:calc(12.5px * var(--fs-scale));white-space:nowrap;">${parsed.isAuto ? "standing/yr" : etaYr ? `~${etaYr} yr` : "paused"}</span>
            </div>
            <div class="row-between queue-item-controls" style="margin-top:4px;">
              <div class="row-actions" style="gap:4px;">${stepBtns}</div>
              <div class="row-actions" style="gap:4px;">
                <button class="btn-icon" data-q-up="${idx}" ${upBlocked ? "disabled" : ""} title="${upBlocked ? "Auto* items run after manual items" : "Move Up"}">↑</button>
                <button class="btn-icon" data-q-dn="${idx}" ${dnBlocked ? "disabled" : ""} title="${dnBlocked ? "Manual items stay ahead of Auto* items" : "Move Down"}">↓</button>
                <button class="btn-icon" data-q-del="${idx}" title="Remove">✕</button>
              </div>
            </div>
            <div class="mono muted" style="font-size:calc(12.5px * var(--fs-scale));margin:3px 0;">
              Unit: ${costString(uc)} | Paid: ${paidDetail} (${pctRes}%)
            </div>
            <div class="bar-track" style="margin-bottom:4px;"><div class="bar-fill" style="width:${pctRes}%;background:var(--accent);"></div></div>
            <div class="row-actions">${inProgBadge}${needsSbWarn}${pktWarn}${germWarn}${ironWarn}${borWarn}</div>
          </div>`;
        })
        .join("")
    : `<div class="muted">Build queue empty — add Mines, Factories, Defenses, or Ships below.</div>`;

  const shipOpts = shipDesigns
    .map((d) => {
      const st = statsMap[String(d.id)];
      return `<option value="Ship:${d.id}">${escHtml(d.name)} (${costString(st?.cost)})</option>`;
    })
    .join("");
  const sbOpts = starbaseDesigns
    .map((d) => {
      const upCost = starbaseUpgradeCost(gameState, activeSbId, d.id);
      return `<option value="Starbase:${d.id}">[Starbase] ${escHtml(d.name)} (${costString(upCost)})</option>`;
    })
    .join("");

  const scanRanges = planetScannerCombinedRanges(gameState, owned);
  const scannerQueued = queue.some((q) => q.kind === "Scanner");
  const queuedDefenses = queue.filter((q) => q.kind === "Defense").reduce((s, q) => s + q.count, 0);
  const defsMaxed = defenses + queuedDefenses >= 100;
  const routeOpts = buildGroupedPlanetOptions(view, owned, routeTarget, "None (Disabled)", {
    gameState,
  });
  const pktDestOpts = buildGroupedPlanetOptions(view, owned, pktDest, "None (No Launch)", {
    gameState,
    annotateReceiverDrivers: true,
    statsMap,
  });
  const pktDestOwned = pktDest != null ? view.owned_planets.find((p) => p.id === pktDest) : null;
  const pktDestReport = pktDest != null ? view.planet_reports.find((p) => p.id === pktDest) : null;
  const pktDist = pktDestReport ? Math.hypot(pktDestReport.x - owned.x, pktDestReport.y - owned.y) : 0;
  const pktWarpOpts = driverWarp > 0
    ? Array.from({ length: maxDriverWarp - minDriverWarp + 1 }, (_, i) => minDriverWarp + i)
        .map(
          (w) =>
            `<option value="${w}" ${effectivePktWarp === w ? "selected" : ""}>W${w}${w > driverWarp ? ` (decay +${w - driverWarp})` : " (safe)"}</option>`
        )
        .join("")
    : "";
  const pktRcvDriver = pktDestOwned?.starbase
    ? statsMap[String(pktDestOwned.starbase)]?.driver_warp || 0
    : 0;
  const pktEtaYr = pktDestReport && effectivePktWarp > 0
    ? estimatePacketLaunchTurns(pktDist, effectivePktWarp)
    : 0;
  const pktSafetyHtml =
    driverWarp > 0 && pktDest != null && pktDestReport
      ? `<div class="row-actions" style="margin-bottom:6px;gap:6px;">
          <span class="mono muted small-note">${Math.round(pktDist)} ly (${pktEtaYr === 1 ? "1 yr / same turn" : `~${pktEtaYr} yr`} at W${effectivePktWarp})</span>
          ${
            pktDestOwned
              ? effectivePktWarp > pktRcvDriver
                ? `<span class="badge badge-danger" title="Launch warp exceeds destination Mass Driver safe catch speed — excess kinetic energy kills colonists and destroys planetary defenses!">${pktRcvDriver > 0 ? `Impact! Dest Catch W${pktRcvDriver}` : "NO DRIVER — KINETIC IMPACT!"}</span>`
                : `<span class="badge badge-ok">Safe Catch (Driver W${pktRcvDriver})</span>`
              : `<span class="badge badge-warn">Enemy/Unowned Target (Fog limits driver intel)</span>`
          }
        </div>`
      : "";

  const orbitingFleets = view.owned_fleets.filter(
    (fl) => Math.hypot(fl.x - owned.x, fl.y - owned.y) < 1.5
  );
  const idleOrbitFleets = orbitingFleets.filter((fl) => isFleetIdle(gameState, fl));
  const selectedOrbitSet = ctx.orbitSelectedFleetIds || new Set();
  const selectedHere = orbitingFleets.filter((fl) => selectedOrbitSet.has(fl.id));
  const designGroups = computeDesignMergeGroups(idleOrbitFleets);
  const mergeableCount = designGroups.reduce((s, g) => s + g.length, 0);
  const orbitDesignLookup = new Map(view.empire.designs.map((d) => [String(d.id), d]));
      const orbitFleetsHtml = orbitingFleets.length
    ? `<div class="orbit-fleet-list">${orbitingFleets
        .map((fl) => {
          const idle = isFleetIdle(gameState, fl);
          const guarding = isFleetGuarding(gameState, fl);
          const wps = effectiveFleetWaypoints(gameState, fl);
          const hasMovement = wps.some(
            (wp) => Math.hypot(wp.x - fl.x, wp.y - fl.y) >= 0.5 || wp.target_fleet_id != null
          );
          const statusLabel = guarding ? "Guard" : idle ? "Idle" : hasMovement ? "Moving" : "Orders";
          const statusBadgeCls = guarding ? "badge-ok" : idle ? "badge-warn" : "badge-info";
          const isChecked = selectedOrbitSet.has(fl.id);
          const designSummary = Object.entries(fl.ships || {})
            .filter(([, cnt]) => cnt > 0)
            .map(([did, cnt]) => `${cnt}x ${orbitDesignLookup.get(did)?.name || `#${did}`}`)
            .join(" + ");
          return `<div class="orbit-fleet-row ${isChecked ? "selected" : ""}">
            <input type="checkbox" data-orbit-select="${fl.id}" ${isChecked ? "checked" : ""} aria-label="Select ${escHtml(fl.name)}" />
            <button class="orbit-fleet-btn" data-orbit-fleet="${fl.id}" title="Inspect or command in Fleet tab">
              <span class="orbit-fleet-name">${escHtml(fl.name)}</span>
              <span class="muted mono" style="font-size:calc(12.5px * var(--fs-scale));">${escHtml(designSummary || `${fleetShipCount(fl)} ships`)}</span>
            </button>
            <span class="badge ${statusBadgeCls}">${statusLabel}</span>
          </div>`;
        })
        .join("")}</div>`
    : `<span class="muted">No friendly fleets in orbit.</span>`;

  const popDelta = estimatePlanetPopDelta(gameState, owned, report);
  const popDeltaTag =
    popDelta !== 0
      ? `<span class="mono ${popDelta > 0 ? "accent" : ""}" style="font-size:max(var(--fs-min), calc(11.5px * var(--fs-scale)));${popDelta < 0 ? "color:var(--danger-text);" : ""}" title="Estimated next-turn population change">${popDelta > 0 ? `+${popDelta.toLocaleString()}` : popDelta.toLocaleString()}/yr</span>`
      : "";

  bodyHtml += `
    <div class="panel-box">
      <div class="row-between" style="margin-bottom:6px;flex-wrap:wrap;gap:6px;">
        <h3 style="min-width:0;"><span class="sheet-repeats">${escHtml(owned.name)} </span><span class="muted mono">(${Math.round(owned.x)}, ${Math.round(owned.y)})</span>${isArOrbital ? ` <span class="badge badge-info">AR Orbital</span>` : ""}</h3>
        ${sbDesign ? `<span class="badge badge-ok" title="${escHtml(sbDesign.name + sbDockNote)}">SB: ${escHtml(sbDesign.name)}${escHtml(sbDockNote)}</span>` : `<span class="badge badge-warn">No Starbase</span>`}
      </div>
      <div class="stat-grid">
        <div class="stat-cell"><div class="lbl">Population ${popBadge}</div><div class="val">${owned.population.toLocaleString()} <span class="muted">/ ${(maxPop/1000).toFixed(0)}k</span> ${popDeltaTag}</div></div>
        <div class="stat-cell"><div class="lbl">Habitability</div><div class="val ${habNow > 0 ? "accent" : "badge-danger"}" style="border:none;background:none;padding:0;">${habNow}%${habAfter > habNow ? ` <span class="muted">(→ ${habAfter}%)</span>` : ""}</div></div>
        <div class="stat-cell"><div class="lbl">Mines (Op / Built)</div><div class="val">${opMines} / ${owned.mines} <span class="muted">(cap ${maxMineOps})</span></div></div>
        <div class="stat-cell"><div class="lbl">Factories (Op / Built)</div><div class="val">${opFactories} / ${owned.factories} <span class="muted">(cap ${maxFacOps})</span></div></div>
        <div class="stat-cell"><div class="lbl">Planetary Defenses</div><div class="val">${defenses} / 100 <span class="muted">(${defCov}%)</span></div></div>
        <div class="stat-cell"><div class="lbl">Scanner (Norm / Pen)</div><div class="val">${scanRanges.normal > 0 || scanRanges.pen > 0 ? `${Math.round(scanRanges.normal)} / ${Math.round(scanRanges.pen)} ly` : "None"}</div></div>
      </div>
      <div class="row-between" style="margin-top:8px;flex-wrap:wrap;gap:4px;">
        <span class="muted" style="white-space:nowrap;">Colony Budget:</span>
        <span class="mono res-color" style="white-space:nowrap;">${planetRes} res/yr <span class="muted">(of ${grossRes} gross)</span></span>
      </div>
    </div>

    ${
      owned.env
        ? `<div class="panel-box">
            <h3>Environment &amp; Tolerance Bands</h3>
            ${renderEnvBars(owned.env, terraEnv, view.empire.race)}
          </div>`
        : ""
    }

    <div class="panel-box">
      <div class="row-between" style="margin-bottom:6px;flex-wrap:wrap;gap:6px;">
        <h3 style="margin:0;">Minerals (Surface, Rate &amp; Conc)</h3>
        <span class="mono muted" style="font-size:calc(12.5px * var(--fs-scale));" title="${escHtml(miningSummaryTitle)}">+${mining.total} kT/yr${mining.remote.fleetCount > 0 ? ` (${mining.remote.fleetCount} remote)` : ""}</span>
      </div>
      <div class="mineral-grid">
        ${mineralBar("Ironium", owned.surface.ironium, mining.ironium, owned.concentrations.ironium, "var(--ironium)", "iron-color", Boolean(owned.is_homeworld) && owned.concentrations.ironium <= 30)}
        ${mineralBar("Boranium", owned.surface.boranium, mining.boranium, owned.concentrations.boranium, "var(--boranium)", "bor-color", Boolean(owned.is_homeworld) && owned.concentrations.boranium <= 30)}
        ${mineralBar("Germanium", owned.surface.germanium, mining.germanium, owned.concentrations.germanium, "var(--germanium)", "germ-color", Boolean(owned.is_homeworld) && owned.concentrations.germanium <= 30)}
      </div>
      ${
        isArOrbital && mining.remote.fleetCount === 0
          ? `<div class="muted" style="font-size:calc(12px * var(--fs-scale));margin-top:5px;">AR orbital colonies extract minerals via orbiting Robo-Miner fleets (RemoteMine).</div>`
          : ""
      }
    </div>

    <div class="panel-box">
      <div class="row-between" style="margin-bottom:6px;flex-wrap:wrap;gap:6px;">
        <h3 style="margin:0;">In Orbit (${orbitingFleets.length})</h3>
        <div class="row-actions" style="gap:4px;">
          ${orbitingFleets.length >= 2 ? `<button id="btn-orbit-merge-selected" class="btn btn-sm btn-primary" ${selectedHere.length < 2 ? "disabled" : ""} title="Merge checked fleets in orbit">Merge Selected (${selectedHere.length})</button>` : ""}
          ${idleOrbitFleets.length >= 2 ? `<button id="btn-planet-group-design" class="btn btn-sm" ${designGroups.length === 0 ? "disabled" : ""} title="${designGroups.length > 0 ? `Merge ${mergeableCount} idle fleets into ${designGroups.length} same-design fleet(s)` : "No idle fleets share identical ship designs"}">Group Idle by Design${designGroups.length > 0 ? ` (${mergeableCount})` : ""}</button>` : ""}
        </div>
      </div>
      ${orbitFleetsHtml}
    </div>

    <div class="panel-box second-col">
      <div class="row-between" style="margin-bottom:6px;flex-wrap:wrap;gap:6px;">
        <h3 style="margin:0;">Build Queue</h3>
        <div class="row-actions" style="gap:4px;">
          <button id="btn-queue-x10" type="button" class="btn btn-sm mobile-queue-x10 ${x10Active ? "btn-primary active" : ""}" aria-pressed="${x10Active ? "true" : "false"}" title="Toggle ×10 build quantities">×10</button>
          <button id="btn-copy-queue" class="btn btn-sm" ${queue.length === 0 ? "disabled" : ""} title="Copy this colony queue as template">Copy</button>
          <button id="btn-paste-queue" class="btn btn-sm" ${!ctx.queueTemplate?.length ? "disabled" : ""} title="Replace queue from copied template">Paste (${ctx.queueTemplate?.length || 0})</button>
          ${queue.length > 0 ? `<button id="btn-planet-clear-queue" class="btn btn-sm" title="Clear build queue">Clear</button>` : ""}
        </div>
      </div>
      ${colonyTemplateRowHtml(ctx, queue, owned)}
      <div class="row-actions queue-quick" style="flex-wrap:wrap;">
        <button class="btn btn-sm" data-add-q="Mine:1" ${isArOrbital ? "disabled" : ""} title="Shift+Click for &times;10 (+10)">${x10Active ? "+10 Mines" : "+1 Mine"}</button>
        <button class="btn btn-sm" data-add-q="Mine:5" ${isArOrbital ? "disabled" : ""} title="Shift+Click for &times;10 (+50)">${x10Active ? "+50 Mines" : "+5 Mines"}</button>
        <button class="btn btn-sm" data-add-q="Factory:1" ${isArOrbital ? "disabled" : ""} title="Shift+Click for &times;10 (+10)">${x10Active ? "+10 Factories" : "+1 Factory"}</button>
        <button class="btn btn-sm" data-add-q="Factory:5" ${isArOrbital ? "disabled" : ""} title="Shift+Click for &times;10 (+50)">${x10Active ? "+50 Factories" : "+5 Factories"}</button>
        <button class="btn btn-sm" data-add-q="Defense:1" ${defsMaxed || isArOrbital ? "disabled" : ""} title="${defsMaxed ? "Planetary Defenses capped at 100" : "Shift+Click for ×10 (+10)"}">${defsMaxed ? "Def Max (100)" : x10Active ? "+10 Defs" : "+1 Def"}</button>
        <button class="btn btn-sm" data-add-q="Defense:5" ${defsMaxed || isArOrbital ? "disabled" : ""} title="${defsMaxed ? "Planetary Defenses capped at 100" : "Shift+Click for ×10 (+50)"}">${x10Active ? "+50 Defs" : "+5 Defs"}</button>
        <button class="btn btn-sm" data-add-q="Scanner:1" ${owned.has_scanner || scannerQueued || isArOrbital ? "disabled" : ""} title="${escHtml(costString(catalog?.planet_scanner_cost))}">${owned.has_scanner ? "Scanner Built" : "+1 Scanner"}</button>
        <button class="btn btn-sm" data-add-q="Terraform:1" ${!canTerraform ? "disabled" : ""} title="${canTerraform ? "Terraform +1% toward ideal (100 Res)" : "Already optimal or at current terraforming tech cap"}">${canTerraform ? (x10Active ? "+10 Terra" : "+1 Terra") : "Terra Max"}</button>
        <button class="btn btn-sm" data-add-q="Terraform:5" ${!canTerraform ? "disabled" : ""} title="${canTerraform ? "Terraform +5 steps (Shift+Click ×10)" : "Already at terraforming tech cap"}">${x10Active ? "+50 Terra" : "+5 Terra"}</button>
        <button class="btn btn-sm" data-add-q="MineralAlchemy:1" title="${escHtml(costString(catalog?.alchemy_cost || { resources: 100, minerals: { ironium: 0, boranium: 0, germanium: 0 } }))}">${x10Active ? "+10 Alchemy" : "+1 Alchemy"}</button>
      </div>
      <div class="row-actions queue-quick queue-quick-pairs" style="flex-wrap:wrap;margin-top:5px;">
        <button class="btn btn-sm" data-add-q="AutoMine:10" ${isArOrbital ? "disabled" : ""} title="Standing rule: build up to quota mines/yr with leftover resources">+Auto Mine</button>
        <button class="btn btn-sm" data-add-q="AutoFactory:10" ${isArOrbital ? "disabled" : ""} title="Standing rule: build up to quota factories/yr with leftover resources">+Auto Factory</button>
        <button class="btn btn-sm" data-add-q="AutoDefense:5" ${isArOrbital ? "disabled" : ""} title="Standing rule: build up to quota defenses/yr with leftover resources">+Auto Def</button>
        <button class="btn btn-sm" data-add-q="AutoTerraform:5" title="Standing rule: terraform automatically each turn with leftover resources">+Auto Terra</button>
      </div>
      <div class="row-actions" style="margin-top:8px;">
        <select id="planet-design-select" style="flex:1;">
          ${shipOpts}${sbOpts}
        </select>
        <input id="planet-design-qty" type="number" min="1" max="999" value="1" style="width:60px;" />
        <button id="btn-queue-design" class="btn btn-primary btn-sm">Queue</button>
      </div>
      ${
        !owned.starbase
          ? `<div class="muted" style="font-size:calc(12.5px * var(--fs-scale));margin-top:5px;">Building a Ship requires a Starbase in orbit (upgrade discount applies once built).</div>`
          : `<div class="muted" style="font-size:calc(12.5px * var(--fs-scale));margin-top:5px;">Same-hull Starbase refits reuse matching slots free (70–80% swap credit); changing hulls credits 50% trade-in.</div>`
      }
      <div style="margin-top:8px;">
        ${queueHtml}
      </div>
    </div>

    <div class="panel-box">
      <h3>Logistics: Auto-Route &amp; Mass Driver</h3>
      <div class="form-grid" style="margin-bottom:6px;">
        <label>Fleet Auto-Route Target
          <select id="planet-route-select">${routeOpts}</select>
        </label>
        ${
          driverWarp > 0
            ? `<label>Packet Destination
                <select id="packet-dest-select">${pktDestOpts}</select>
              </label>
              <label>Launch Warp (Safe W${driverWarp})
                <select id="packet-warp-select">${pktWarpOpts}</select>
              </label>`
            : `<div class="muted" style="font-size:calc(12.5px * var(--fs-scale));align-self:end;">Mass Driver packets require a Starbase with a Mass Driver orbital module.</div>`
        }
      </div>
      ${pktSafetyHtml}
      ${
        driverWarp > 0
          ? `<div class="row-actions queue-quick queue-quick-pairs" style="flex-wrap:wrap;">
              ${PACKET_KINDS.map((pk) => `<button class="btn btn-sm" data-add-q="${pk.kind}:1" title="${escHtml(costString(raceQueueUnitCost(pk.kind, catalog, view.empire)))}">${pk.label}</button>`).join("")}
            </div>
            <div class="row-actions queue-quick queue-quick-pairs" style="flex-wrap:wrap;margin-top:5px;">
              ${AUTO_PACKET_KINDS.map((pk) => `<button class="btn btn-sm" data-add-q="${pk.kind}:5" title="Standing rule: auto-build &amp; fling up to quota/yr after manual items (${escHtml(costString(raceQueueUnitCost(pk.kind, catalog, view.empire)))}; Shift+Click ×10)">${pk.label}</button>`).join("")}
            </div>`
          : ""
      }
    </div>
  `;

  container.innerHTML = bodyHtml;
  wirePlanetQuickPick(
    container,
    ctx,
    selectedHere.map((f) => f.id),
    designGroups.map((g) => g.map((f) => f.id)),
    owned.id
  );

  const commitQueue = (nextQueue) => {
    const manual = nextQueue.filter((it) => !parseQueueKind(it.kind).isAuto);
    const auto = nextQueue.filter((it) => parseQueueKind(it.kind).isAuto);
    ctx.updateOrders((orders) => {
      orders.planet_queues = { ...(orders.planet_queues || {}), [String(owned.id)]: [...manual, ...auto] };
    });
  };

  container.querySelector("#btn-queue-x10")?.addEventListener("click", () => {
    ctx.onToggleMobileQueueX10?.();
  });

  container.querySelectorAll("[data-q-step]").forEach((btn) =>
    btn.addEventListener("click", (ev) => {
      const [idxStr, baseStr] = btn.dataset.qStep.split(":");
      const idx = Number(idxStr);
      const base = Number(baseStr);
      const delta = ev.shiftKey || x10Active ? base * 10 : base;
      commitQueue(adjustQueueItemCount(queue, idx, delta));
    })
  );
  container.querySelectorAll("[data-q-up]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const idx = Number(btn.dataset.qUp);
      if (idx <= 0) return;
      const curAuto = parseQueueKind(queue[idx]?.kind).isAuto;
      const prevAuto = parseQueueKind(queue[idx - 1]?.kind).isAuto;
      if (curAuto !== prevAuto) return;
      const copy = [...queue];
      [copy[idx - 1], copy[idx]] = [copy[idx], copy[idx - 1]];
      commitQueue(copy);
    })
  );
  container.querySelectorAll("[data-q-dn]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const idx = Number(btn.dataset.qDn);
      if (idx >= queue.length - 1) return;
      const curAuto = parseQueueKind(queue[idx]?.kind).isAuto;
      const nextAuto = parseQueueKind(queue[idx + 1]?.kind).isAuto;
      if (curAuto !== nextAuto) return;
      const copy = [...queue];
      [copy[idx], copy[idx + 1]] = [copy[idx + 1], copy[idx]];
      commitQueue(copy);
    })
  );
  container.querySelectorAll("[data-q-del]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const idx = Number(btn.dataset.qDel);
      if (hasQueuePartialProgress(queue[idx]) && !armTwoClickConfirm(btn, "Lose Paid?")) {
        return;
      }
      commitQueue(queue.filter((_, i) => i !== idx));
    })
  );
  container.querySelector("#btn-planet-clear-queue")?.addEventListener("click", (ev) => {
    const btn = ev.currentTarget;
    if (
      (queue.length >= 2 || queue.some(hasQueuePartialProgress)) &&
      !armTwoClickConfirm(btn, "Confirm Clear?")
    ) {
      return;
    }
    commitQueue([]);
  });
  container.querySelector("#btn-colony-template-save")?.addEventListener("click", () => {
    ctx.onSaveColonyTemplate?.(queue);
  });
  container.querySelector("#btn-colony-template-use")?.addEventListener("click", () => {
    ctx.onUseColonyTemplate?.([owned.id]);
  });
  container.querySelector("#btn-colony-template-show")?.addEventListener("click", () => {
    ctx.onShowColonyTemplate?.();
  });
  container.querySelector("#btn-copy-queue")?.addEventListener("click", () => {
    ctx.onCopyQueueTemplate?.(queue);
  });
  container.querySelector("#btn-paste-queue")?.addEventListener("click", () => {
    if (!ctx.queueTemplate?.length) return;
    const validDesignIds = new Set((view.empire?.designs || []).map((d) => d.id));
    const pasted = sanitizeQueueTemplate(ctx.queueTemplate, validDesignIds, race?.prt === "Ar", owned.has_scanner);
    commitQueue(pasted);
    ctx.onToast?.(`Applied queue template (${pasted.length} item(s)) to ${owned.name}.`);
  });

  container.querySelectorAll("[data-add-q]").forEach((btn) =>
    btn.addEventListener("click", (ev) => {
      const [kind, cntStr] = btn.dataset.addQ.split(":");
      if (kind === "Scanner") {
        if (owned.has_scanner || queue.some((x) => x.kind === "Scanner")) return;
        commitQueue(appendQueueItem(queue, "Scanner", 1));
        return;
      }
      const base = Number(cntStr);
      const scalable = [
        "Mine",
        "Factory",
        "Defense",
        "Terraform",
        "MineralAlchemy",
        "PacketIronium",
        "PacketBoranium",
        "PacketGermanium",
        "PacketMixed",
        "AutoPacketIronium",
        "AutoPacketBoranium",
        "AutoPacketGermanium",
        "AutoPacketMixed",
      ].includes(kind);
      const count = ev.shiftKey || (x10Active && scalable) ? base * 10 : base;
      commitQueue(appendQueueItem(queue, kind, count));
    })
  );

  container.querySelector("#planet-route-select")?.addEventListener("change", (ev) => {
    const val = ev.target.value ? Number(ev.target.value) : null;
    ctx.updateOrders((orders) => {
      orders.planet_routes = { ...(orders.planet_routes || {}), [String(owned.id)]: val };
    });
  });

  const commitPacketOrder = (autoCapToReceiver = false) => {
    const dVal = container.querySelector("#packet-dest-select")?.value;
    const destId = dVal ? Number(dVal) : null;
    let wVal = Number(container.querySelector("#packet-warp-select")?.value || driverWarp || 0);
    if (autoCapToReceiver && destId && driverWarp > 0) {
      const destOwned = view.owned_planets.find((p) => p.id === destId);
      const rcvDrv = destOwned?.starbase ? statsMap[String(destOwned.starbase)]?.driver_warp || 0 : 0;
      if (rcvDrv >= minDriverWarp && wVal > rcvDrv) {
        wVal = Math.min(driverWarp, rcvDrv);
      }
    }
    ctx.updateOrders((orders) => {
      orders.planet_packet_orders = {
        ...(orders.planet_packet_orders || {}),
        [String(owned.id)]: [destId, destId ? wVal : 0],
      };
    });
  };
  container.querySelector("#packet-dest-select")?.addEventListener("change", () => commitPacketOrder(true));
  container.querySelector("#packet-warp-select")?.addEventListener("change", () => commitPacketOrder(false));

  container.querySelector("#btn-queue-design")?.addEventListener("click", () => {
    const sel = container.querySelector("#planet-design-select")?.value;
    const rawQty = Math.max(1, Math.min(999, Number(container.querySelector("#planet-design-qty")?.value || 1)));
    if (!sel) return;
    const [kindTag, idStr] = sel.split(":");
    const did = Number(idStr);
    const qty = kindTag === "Starbase" ? 1 : rawQty;
    const kindObj = kindTag === "Starbase" ? { Starbase: did } : { Ship: did };
    commitQueue(appendQueueItem(queue, kindObj, qty));
  });
}

function buildGroupedPlanetOptions(view, currentPlanet, selectedId, emptyLabel, opts = {}) {
  const ownedMap = new Map((view.owned_planets || []).map((p) => [p.id, p]));
  const statsMap = opts.statsMap || {};
  const gs = opts.gameState || null;
  const annotateDrivers = Boolean(opts.annotateReceiverDrivers);
  const groups = {
    owned: [],
    ally: [],
    enemy: [],
    surveyed: [],
    unexplored: [],
  };

  for (const pr of view.planet_reports || []) {
    if (pr.id === currentPlanet.id) continue;
    const dist = Math.hypot(pr.x - currentPlanet.x, pr.y - currentPlanet.y);
    const entry = { pr, dist };
    if (ownedMap.has(pr.id)) {
      groups.owned.push(entry);
    } else if (pr.intel?.owner) {
      if (gs && isTeammate(gs, pr.intel.owner)) {
        groups.ally.push(entry);
      } else {
        groups.enemy.push(entry);
      }
    } else if (pr.intel) {
      groups.surveyed.push(entry);
    } else {
      groups.unexplored.push(entry);
    }
  }

  const byDist = (a, b) => a.dist - b.dist || a.pr.name.localeCompare(b.pr.name);
  Object.values(groups).forEach((arr) => arr.sort(byDist));

  const renderGroup = (label, arr, formatter) => {
    if (!arr.length) return "";
    const opts = arr
      .map(
        (e) =>
          `<option value="${e.pr.id}" ${selectedId === e.pr.id ? "selected" : ""}>${escHtml(formatter(e))}</option>`
      )
      .join("");
    return `<optgroup label="${escHtml(label)} (${arr.length})">${opts}</optgroup>`;
  };

  return (
    `<option value="">${escHtml(emptyLabel)}</option>` +
    renderGroup("Owned Colonies", groups.owned, (e) => {
      if (!annotateDrivers) return `${e.pr.name} (${Math.round(e.dist)} ly)`;
      const op = ownedMap.get(e.pr.id);
      const drvW = op?.starbase ? statsMap[String(op.starbase)]?.driver_warp || 0 : 0;
      const drvTag = drvW > 0 ? `[Driver W${drvW}]` : "[NO DRIVER — IMPACT!]";
      return `${e.pr.name} (${Math.round(e.dist)} ly) ${drvTag}`;
    }) +
    renderGroup(
      "Teammate Worlds",
      groups.ally,
      (e) => `${e.pr.name} [Ally #${e.pr.intel.owner}] (${Math.round(e.dist)} ly)`
    ) +
    renderGroup("Surveyed Unowned", groups.surveyed, (e) => {
      const hab = e.pr.hab_now != null ? ` [${e.pr.hab_now}%${e.pr.hab_after_terraform != null && e.pr.hab_after_terraform > e.pr.hab_now ? `→${e.pr.hab_after_terraform}%` : ""}]` : "";
      return `${e.pr.name}${hab} (${Math.round(e.dist)} ly)`;
    }) +
    renderGroup(
      "Enemy Worlds",
      groups.enemy,
      (e) => `${e.pr.name} [Emp #${e.pr.intel.owner}] (${Math.round(e.dist)} ly)`
    ) +
    renderGroup("Unexplored Stars", groups.unexplored, (e) => `${e.pr.name} (${Math.round(e.dist)} ly)`)
  );
}

function mineralBar(label, surface, rate, conc, color, colorCls, isHwFloor = false) {
  const rateCls = rate > 0 ? colorCls : "muted";
  const trackTitle = `Underground concentration: ${conc}%${isHwFloor ? " (30% Homeworld floor active)" : ""}`;
  return `<div class="mineral-row">
    <span>${label}</span>
    <div class="bar-track" title="${escHtml(trackTitle)}"><div class="bar-fill" style="width:${Math.min(100, conc)}%;background:${color};"></div></div>
    <span class="mono mineral-stock">${surface}kT</span>
    <span class="mono mineral-rate"><span class="${rateCls}">+${rate}/yr</span> <span class="muted">(${conc}%)</span></span>
  </div>`;
}

function renderEnvBars(env, terraEnv, race) {
  if (!env) return "";
  const axes = [
    { key: "grav", label: "Gravity", fmt: formatGravTick, range: race?.grav },
    { key: "temp", label: "Temp", fmt: formatTempTick, range: race?.temp },
    { key: "rad", label: "Radiation", fmt: formatRadTick, range: race?.rad },
  ];
  const rows = axes
    .map((ax) => {
      const val = Math.max(0, Math.min(100, Number(env[ax.key] ?? 50)));
      const tVal = Math.max(0, Math.min(100, Number(terraEnv?.[ax.key] ?? val)));
      const r = ax.range || { min: 15, max: 85, immune: false };
      const bandLeft = r.immune ? 0 : Math.max(0, Math.min(100, r.min));
      const bandW = r.immune ? 100 : Math.max(1, Math.min(100 - bandLeft, r.max - bandLeft));
      const terraMark =
        tVal !== val
          ? `<div class="env-terra-marker" style="left:${tVal}%;" title="Max terraformed: ${ax.fmt(tVal)}"></div>`
          : "";
      return `<div class="env-row">
        <span>${ax.label}</span>
        <div class="env-track" title="${r.immune ? "Immune" : `Tolerance: ${ax.fmt(r.min)} to ${ax.fmt(r.max)}`}">
          <div class="env-band${r.immune ? " immune" : ""}" style="left:${bandLeft}%;width:${bandW}%;"></div>
          ${terraMark}
          <div class="env-marker" style="left:${val}%;" title="Current: ${ax.fmt(val)}"></div>
        </div>
        <span class="mono" style="text-align:right;white-space:nowrap;">${ax.fmt(val)}</span>
      </div>`;
    })
    .join("");
  return `<div class="env-bars">${rows}</div>`;
}

function fleetShipCount(fl) {
  return fl.total_ships ?? Object.values(fl.ships || {}).reduce((a, b) => a + b, 0);
}

function wirePlanetQuickPick(
  container,
  ctx,
  selectedFleetIds = [],
  designGroupIds = [],
  planetId = null
) {
  container.querySelectorAll("[data-pick-planet]").forEach((btn) =>
    btn.addEventListener("click", () => ctx.onSelectPlanet(Number(btn.dataset.pickPlanet)))
  );
  container.querySelector("#planet-quick-search")?.addEventListener("input", (e) => {
    ctx.onSetPlanetSearch?.(e.target.value);
  });
  container.querySelectorAll("[data-planet-filter]").forEach((btn) =>
    btn.addEventListener("click", () => ctx.onSetPlanetFilter?.(btn.dataset.planetFilter))
  );
  container.querySelector("#btn-next-idle-planet")?.addEventListener("click", () => {
    ctx.onCycleIdlePlanet?.();
  });
  container.querySelectorAll("[data-orbit-select]").forEach((cb) =>
    cb.addEventListener("change", () =>
      ctx.onToggleOrbitSelect?.(Number(cb.dataset.orbitSelect), cb.checked)
    )
  );
  container.querySelectorAll("[data-orbit-fleet]").forEach((btn) =>
    btn.addEventListener("click", () => ctx.onJumpToFleet?.(Number(btn.dataset.orbitFleet)))
  );
  container.querySelector("#btn-orbit-merge-selected")?.addEventListener("click", () => {
    if (planetId != null && selectedFleetIds.length >= 2) {
      ctx.onMergeSelectedAtPlanet?.(planetId, selectedFleetIds);
    }
  });
  container.querySelector("#btn-planet-group-design")?.addEventListener("click", () => {
    if (planetId != null && designGroupIds.length > 0) {
      ctx.onGroupIdleByDesignAtPlanet?.(planetId, designGroupIds);
    }
  });
}

function renderFleetTab(container, ctx, scannedFleet) {
  const { gameState, selection } = ctx;
  const view = gameState.view;

  if (scannedFleet) {
    const shipRows = (scannedFleet.ships_by_design || [])
      .map(([d, cnt]) => {
        const seenKey = `${scannedFleet.owner}:${d.id}`;
        const hasIntel = Boolean(view.empire?.seen_designs?.[seenKey]);
        if (hasIntel) {
          return `<button type="button" class="saved-game-row clickable" data-inspect-seen-design="${escHtml(seenKey)}" style="width:100%;padding:6px 8px;margin-top:5px;text-align:left;justify-content:space-between;" title="Click to inspect enemy design in Ship Designer"><span><strong>${cnt}x ${escHtml(d.name)}</strong> <span class="muted">(${escHtml(d.hull)})</span></span><span class="accent" style="font-size:calc(12px * var(--fs-scale));white-space:nowrap;">Inspect →</span></button>`;
        }
        return `<div class="muted" style="margin-top:4px;">${cnt}x ${escHtml(d.name)} (${escHtml(d.hull)})</div>`;
      })
      .join("");
    const shipsSection = shipRows
      ? `<div style="margin-top:8px;"><div class="lbl" style="margin-bottom:2px;">Observed Ship Designs</div>${shipRows}</div>`
      : `<div class="muted" style="margin-top:6px;font-size:calc(12.5px * var(--fs-scale));">Ship designs unknown (battle intel or WM scan required).</div>`;
    const motion = formatScannedFleetMotion(scannedFleet);
    container.innerHTML = `<div class="panel-box">
      <div class="row-between" style="gap:6px;flex-wrap:wrap;margin-bottom:6px;">
        <h3 style="margin:0;">Scanned Enemy Fleet</h3>
        <div class="row-actions" style="gap:6px;">
          <span class="badge badge-danger">Empire #${scannedFleet.owner}</span>
          <button type="button" id="btn-back-owned-fleets" class="btn btn-sm">← My Fleets</button>
        </div>
      </div>
      <div><strong>${escHtml(scannedFleet.name)}</strong> at <span class="mono">(${Math.round(scannedFleet.x)}, ${Math.round(scannedFleet.y)})</span></div>
      <div class="mono" style="margin-top:3px;">${escHtml(motion.detailText)}</div>
      <div class="muted">Est. mass: ${scannedFleet.estimated_mass} kT • ${scannedFleet.total_ships} ship(s)</div>
      ${shipsSection}
    </div>`;
    container.querySelector("#btn-back-owned-fleets")?.addEventListener("click", () => {
      ctx.onClearScannedFleet?.();
    });
    container.querySelectorAll("[data-inspect-seen-design]").forEach((btn) =>
      btn.addEventListener("click", () => {
        ctx.onInspectEnemyDesign?.(btn.dataset.inspectSeenDesign);
      })
    );
    return;
  }

  const focusPlanetId = selection.type === "planet" ? selection.id : ctx.lastPlanetId;
  const focusPlanet =
    view.owned_planets.find((p) => p.id === focusPlanetId) || view.owned_planets[0] || null;
  const fleetFilter = ctx.fleetFilter || "all";
  const selectedFleetId = selection.type === "fleet" ? selection.id : view.owned_fleets[0]?.id;
  const idleFleets = view.owned_fleets.filter((fl) => isFleetIdle(gameState, fl));
  const guardFleets = view.owned_fleets.filter((fl) => isFleetGuarding(gameState, fl));

  const fleetQuery = String(ctx.fleetSearchQuery || "").trim().toLowerCase();
  const filteredFleets = view.owned_fleets.filter((fl) => {
    if (fleetFilter === "planet" && focusPlanet) {
      if (!(Math.hypot(fl.x - focusPlanet.x, fl.y - focusPlanet.y) < 1.5 || fl.id === selectedFleetId)) {
        return false;
      }
    }
    if (fleetFilter === "idle" && !isFleetIdle(gameState, fl)) {
      return false;
    }
    if (fleetFilter === "guard" && !isFleetGuarding(gameState, fl)) {
      return false;
    }
    if (
      fleetQuery &&
      !fl.name.toLowerCase().includes(fleetQuery) &&
      !String(fl.id).includes(fleetQuery)
    ) {
      return false;
    }
    return true;
  });

  const fleetChips = filteredFleets
    .map((fl) => {
      const act = selection.type === "fleet" && selection.id === fl.id ? "active" : "";
      return `<button class="quick-chip ${act}" data-pick-fleet="${fl.id}">${escHtml(fl.name)} (${fleetShipCount(fl)})</button>`;
    })
    .join("");
  const fleetSearchHtml =
    view.owned_fleets.length > 8
      ? `<input id="fleet-quick-search" type="search" class="input-sm" value="${escHtml(ctx.fleetSearchQuery || "")}" placeholder="Filter fleets (#id or name)..." style="width:100%;margin-bottom:6px;" aria-label="Filter owned fleets" />`
      : "";

  const pickerHtml = `
    <div class="panel-box">
      <div class="row-between" style="margin-bottom:5px;gap:6px;flex-wrap:wrap;">
        <span class="lbl">Owned Fleets (${filteredFleets.length}/${view.owned_fleets.length})</span>
        <div class="row-actions" style="gap:4px;">
          <button class="quick-chip ${fleetFilter === "all" ? "active" : ""}" data-fleet-filter="all">All</button>
          ${focusPlanet ? `<button class="quick-chip ${fleetFilter === "planet" ? "active" : ""}" data-fleet-filter="planet">At ${escHtml(focusPlanet.name)}</button>` : ""}
          <button class="quick-chip ${fleetFilter === "idle" ? "active" : ""}" data-fleet-filter="idle">Idle (${idleFleets.length})</button>
          <button class="quick-chip ${fleetFilter === "guard" ? "active" : ""}" data-fleet-filter="guard">Guard (${guardFleets.length})</button>
          <button id="btn-next-idle-fleet" class="quick-chip" ${idleFleets.length === 0 ? "disabled" : ""} title="Jump to next idle fleet">Next Idle</button>
        </div>
      </div>
      ${fleetSearchHtml}
      <div class="quick-list${view.owned_fleets.length > 8 ? " selector-chip-scroll" : ""}">${fleetChips || `<span class="muted">${fleetFilter === "idle" && !fleetQuery ? "No idle fleets — all fleets have orders." : fleetFilter === "guard" && !fleetQuery ? "No fleets on Guard / Hold." : "No matching fleets"}</span>`}</div>
    </div>
  `;
  let html = ctx.hidePicker ? "" : pickerHtml;

  const fid = selection.type === "fleet" ? selection.id : view.owned_fleets[0]?.id;
  const fleet = view.owned_fleets.find((f) => f.id === fid);
  if (!fleet) {
    container.innerHTML = html + `<div class="panel-box muted">Select or build a fleet.</div>`;
    wireFleetQuickPick(container, ctx);
    return;
  }

  const maxWarp = fleetMaxWarp(gameState, fleet);
  const wps = effectiveFleetWaypoints(gameState, fleet);
  const bp = effectiveFleetBattlePlan(gameState, fleet);
  const designLookup = new Map(view.empire.designs.map((d) => [String(d.id), d]));
  const shipEntries = Object.entries(fleet.ships || {}).filter(([, cnt]) => cnt > 0);
  const totalShips = shipEntries.reduce((s, [, c]) => s + c, 0);

  const armorMap = fleet.armor_damage || {};
  const totalArmorDmg = Object.values(armorMap).reduce((s, v) => s + Number(v || 0), 0);
  const shipsHtml = shipEntries
    .map(([did, cnt]) => {
      const d = designLookup.get(did);
      const dmg = armorMap[did] || 0;
      const dmgTag = dmg > 0 ? ` <span class="badge badge-warn">-${dmg} arm</span>` : "";
      return `<div class="row-between"><span>${cnt}x ${escHtml(d?.name || `Design #${did}`)}${dmgTag}</span><span class="muted">${escHtml(d?.hull || "")}</span></div>`;
    })
    .join("");

  const cargoCap = fleetCargoCapacity(gameState, fleet);
  const usedCargo = fleetUsedCargo(fleet);
  const cargoPct = cargoCap > 0 ? Math.min(100, Math.round((usedCargo / cargoCap) * 100)) : 0;
  const fuelCap = fleetFuelCapacity(gameState, fleet);
  const fuelVal = fleet.fuel ?? 0;
  const fuelPct = fuelCap > 0 ? Math.min(100, Math.round((fuelVal / fuelCap) * 100)) : 0;
  const freeWarp = fleetFreeWarp(gameState, fleet);
  const cloakPct = fleetCloakPct(gameState, fleet);
  const repeatOrders = effectiveFleetRepeatOrders(gameState, fleet);

  const orbitOwned = view.owned_planets.find(
    (p) => Math.hypot(p.x - fleet.x, p.y - fleet.y) < 1.5
  );
  const orbitUnowned = !orbitOwned
    ? (view.planet_reports || []).find(
        (p) =>
          Math.hypot(p.x - fleet.x, p.y - fleet.y) < 1.5 &&
          p.intel &&
          p.intel.owner == null
      )
    : null;
  const orbitForeign = !orbitOwned && !orbitUnowned
    ? (view.planet_reports || []).find(
        (p) =>
          Math.hypot(p.x - fleet.x, p.y - fleet.y) < 1.5 &&
          p.intel &&
          p.intel.owner != null &&
          p.intel.owner !== view.empire.id
      )
    : null;
  const orbitCargoPlanet = orbitOwned
    ? orbitOwned
    : orbitUnowned
      ? {
          id: orbitUnowned.id,
          name: orbitUnowned.name,
          surface: orbitUnowned.intel?.surface || { ironium: 0, boranium: 0, germanium: 0 },
          population: 0,
          is_unowned: true,
          is_foreign: false,
          is_ally: false,
        }
      : orbitForeign
        ? {
            id: orbitForeign.id,
            name: orbitForeign.name,
            surface: orbitForeign.intel?.surface || { ironium: 0, boranium: 0, germanium: 0 },
            population: orbitForeign.intel?.estimated_pop || 0,
            is_unowned: false,
            is_foreign: true,
            is_ally: isTeammate(gameState, orbitForeign.intel?.owner),
          }
        : null;
  const coLocatedFleets = view.owned_fleets.filter(
    (other) => other.id !== fleet.id && Math.hypot(other.x - fleet.x, other.y - fleet.y) < 1.5
  );

  const canColonize = fleetCanColonize(gameState, fleet);
  const hasRadiating = fleetHasRadiatingEngine(gameState, fleet);
  const hasBombs = fleetHasBombs(gameState, fleet);
  const routeSim = simulateFleetRouteFuel(gameState, fleet, wps);
  const isArPrt = view.empire?.race?.prt === "Ar";

  let prevX = fleet.x;
  let prevY = fleet.y;
  const wpHtml = wps.length
    ? wps
        .map((wp, idx) => {
          const originX = prevX;
          const originY = prevY;
          const originPlanet =
            findStargatePlanetAt(gameState, originX, originY) ||
            view.owned_planets.find((p) => Math.hypot(p.x - originX, p.y - originY) < 0.75) ||
            null;
          const curMode = taskMode(wp.task);
          const legSim = routeSim.legs[idx];
          const gate = legSim?.gate || null;
          const curGateDest = wp.task?.Stargate?.dest_planet_id ?? wp.planet_id;
          const allGated = listStargatePlanets(gameState);
          const gateDestPlanet =
            curMode === "Stargate" && curGateDest != null
              ? allGated.find((p) => p.id === curGateDest) ||
                view.owned_planets.find((p) => p.id === curGateDest) ||
                view.planet_reports.find((p) => p.id === curGateDest) ||
                null
              : null;
          const planet =
            gateDestPlanet ||
            (wp.planet_id != null ? view.planet_reports.find((p) => p.id === wp.planet_id) : null);
          let destLabel = planet
            ? `${planet.name}${planet?.isAlly || (planet?.intel?.owner != null && planet.intel.owner !== view.empire.id && isTeammate(gameState, planet.intel.owner)) ? " [Ally]" : ""}`
            : `Deep Space (${Math.round(wp.x)}, ${Math.round(wp.y)})`;
          let targetBadgeHtml = "";
          if (wp.target_fleet_id != null) {
            const ownTgt = view.owned_fleets.find((x) => x.id === wp.target_fleet_id);
            const enemyTgt = (view.scanned_fleets || []).find((x) => x.id === wp.target_fleet_id);
            const isAllyTgt = Boolean(enemyTgt && isTeammate(gameState, enemyTgt.owner));
            destLabel = ownTgt
              ? `Rendezvous: ${ownTgt.name}`
              : isAllyTgt
                ? `Escort Ally: ${enemyTgt.name}`
                : enemyTgt
                  ? `Intercept: ${enemyTgt.name}`
                  : `Intercept Fleet #${wp.target_fleet_id}`;
            targetBadgeHtml = ownTgt
              ? `<span class="badge badge-info">RDV #${wp.target_fleet_id}</span>`
              : isAllyTgt
                ? `<span class="badge badge-info">ALLY #${wp.target_fleet_id}</span>`
                : idx < wps.length - 1 && isPatrolWaypoint(wps[idx + 1])
                  ? `<span class="badge badge-danger">PATROL INT #${wp.target_fleet_id}</span>`
                  : `<span class="badge badge-danger">INT #${wp.target_fleet_id}</span>`;
          }
          const liveTgt = resolveWaypointTarget(gameState, wp);
          const legDist = legSim?.legDist ?? Math.hypot(liveTgt.x - originX, liveTgt.y - originY);
          const wVal = Math.max(1, wp.warp || 5);
          const etaYr =
            legSim?.etaYr ?? (legDist > 0.5 ? Math.ceil(Math.max(0, legDist - 0.05) / Math.max(1, wVal * wVal)) : 0);
          const legFuel = legSim?.legFuel ?? (curMode === "Stargate" ? 0 : estimateLegFuel(gameState, fleet, legDist, wVal));
          prevX = gate?.ok && !gate?.vanishes && gate?.destPlanet ? gate.destPlanet.x : liveTgt.x;
          prevY = gate?.ok && !gate?.vanishes && gate?.destPlanet ? gate.destPlanet.y : liveTgt.y;

          const warpOpts = Array.from({ length: 10 }, (_, i) => i + 1)
            .map((w) => {
              const tag = w <= freeWarp ? " (free)" : w > maxWarp ? "!" : "";
              return `<option value="${w}" ${wp.warp === w ? "selected" : ""}>W${w}${tag}</option>`;
            })
            .join("");
          const structuredLabel = curMode === "__STRUCTURED__"
            ? wp.task?.InterceptTrader
              ? `Intercept Trader #${wp.task.InterceptTrader.trader_id}`
              : wp.task?.LoadMinerals
                ? "LoadMinerals (legacy)"
                : "CargoTransfer (legacy)"
            : null;
          const visibleTasks = WAYPOINT_TASKS.filter(
            (t) => t !== "Wormhole" || view.enable_wormholes || curMode === "Wormhole"
          );
          const taskOpts = (curMode === "__STRUCTURED__"
            ? `<option value="__STRUCTURED__" selected>${structuredLabel}</option>`
            : "") +
            visibleTasks.map(
              (t) => `<option value="${t}" ${curMode === t ? "selected" : ""}>${t === "Hold" ? "Guard / Hold" : t}</option>`
            ).join("");

          let extraTaskHtml = "";
          if (curMode === "LayMines") {
            const pct = wp.task?.LayMines?.pct ?? 100;
            extraTaskHtml = `<div class="row-actions" style="margin-top:4px;font-size:calc(12.5px * var(--fs-scale));">
              <span class="muted">Lay Rate %:</span>
              <input class="input-sm" type="number" min="1" max="100" value="${pct}" data-wp-lay-pct="${idx}" style="width:62px;" />
            </div>`;
          } else if (curMode === "Stargate") {
            const gatedPlanets = allGated.filter((gp) => gp.id !== originPlanet?.id);
            const hasCurInOpts = gatedPlanets.some((gp) => gp.id === curGateDest);
            const fallbackOpt =
              !hasCurInOpts && curGateDest != null
                ? `<option value="${curGateDest}" selected>${escHtml(gateDestPlanet?.name || originPlanet?.name || `Planet #${curGateDest}`)} (${curGateDest === originPlanet?.id ? "Self — Pick Dest" : "No Gate!"})</option>`
                : "";
            const gateOpts =
              fallbackOpt +
              (gatedPlanets.length
                ? gatedPlanets
                    .map(
                      (gp) =>
                        `<option value="${gp.id}" ${gp.id === curGateDest ? "selected" : ""}>${escHtml(gp.name)}${gp.isAlly ? " [Ally]" : ""} (${Math.round(Math.hypot(gp.x - originX, gp.y - originY))} ly)</option>`
                    )
                    .join("")
                : `<option value="${curGateDest ?? ""}">No other gated Starbases</option>`);
            const gateInfoTxt =
              gate && gate.ok
                ? `<span class="muted mono small-note">Max ${gate.safeMass >= 100_000 ? "∞" : `${gate.safeMass}kT`} • ${gate.safeRange >= 100_000 ? "∞" : `${gate.safeRange}ly`}</span>`
                : "";
            extraTaskHtml = `<div class="row-actions" style="margin-top:4px;font-size:calc(12.5px * var(--fs-scale));flex-wrap:wrap;">
              <span class="muted">Gate Dest:</span>
              <select class="input-sm" data-wp-gate-dest="${idx}" style="flex:1;">${gateOpts}</select>
              ${gateInfoTxt}
            </div>`;
          } else if (curMode === "Patrol") {
            const pat = wp.task?.Patrol || { radius: 100, warp: maxWarp || 6 };
            const patWarpOpts = Array.from({ length: 10 }, (_, i) => i + 1)
              .map((w) => {
                const tag = w <= freeWarp ? " (free)" : w > maxWarp ? "!" : "";
                return `<option value="${w}" ${pat.warp === w ? "selected" : ""}>W${w}${tag}</option>`;
              })
              .join("");
            extraTaskHtml = `<div class="row-actions" style="margin-top:4px;font-size:calc(12.5px * var(--fs-scale));flex-wrap:wrap;">
              <span class="muted">Range (ly):</span>
              <input class="input-sm" type="number" min="50" max="500" step="25" value="${pat.radius}" data-wp-patrol-rad="${idx}" style="width:66px;" />
              <span class="muted">Intercept:</span>
              <select class="input-sm" data-wp-patrol-warp="${idx}">${patWarpOpts}</select>
            </div>`;
          } else if (curMode === "Transport") {
            const tr = wp.task?.Transport || {};
            extraTaskHtml = `<div style="margin-top:6px;display:flex;flex-direction:column;gap:4px;font-size:calc(12.5px * var(--fs-scale));">
              <div class="row-actions cargo-presets" style="margin-bottom:2px;gap:4px;">
                <span class="muted">Presets:</span>
                <button class="btn btn-sm" data-wp-tr-preset="${idx}:mineral" title="Load all Ironium, Boranium, and Germanium">Mineral Haul</button>
                <button class="btn btn-sm" data-wp-tr-preset="${idx}:passenger" title="Load all Colonists">Passenger Haul</button>
                <button class="btn btn-sm" data-wp-tr-preset="${idx}:unload" title="Unload all Minerals and Colonists (keeps Fuel)">Unload All</button>
              </div>
              ${CARGO_CHANNELS.map((ch) => {
                const { mode, amount } = decodeCargoAction(tr[ch.key]);
                const needAmt = !CARGO_UNIT_MODES.has(mode);
                const isPct = mode === "FillPct" || mode === "WaitForPct";
                const showSlider =
                  needAmt &&
                  ["FillPct", "WaitForPct", "LoadAmount", "UnloadAmount", "SetAmountTo"].includes(mode);
                const sliderMax = isPct
                  ? 100
                  : ch.key === "colonists"
                    ? cargoCap * 100
                    : ch.key === "fuel"
                      ? fuelCap
                      : cargoCap;
                const sliderStep = isPct ? 1 : ch.key === "colonists" ? 100 : ch.key === "fuel" ? 10 : 1;
                const allowedModes = allowedCargoModesForChannel(ch.key);
                const modeOptions = (allowedModes.some((m) => m.value === mode)
                  ? allowedModes
                  : [{ value: mode, label: mode }, ...allowedModes]
                )
                  .map((m) => `<option value="${m.value}" ${mode === m.value ? "selected" : ""}>${escHtml(m.label)}</option>`)
                  .join("");
                return `<div style="display:flex;flex-direction:column;gap:3px;">
                  <div class="row-actions cargo-row" style="justify-content:space-between;">
                    <span class="muted">${ch.label}</span>
                    <div class="row-actions">
                      <select class="input-sm" data-wp-tr-mode="${idx}:${ch.key}">
                        ${modeOptions}
                      </select>
                      ${
                        needAmt
                          ? `<input class="input-sm" type="number" min="0" ${isPct ? 'max="100"' : ""} value="${amount}" data-wp-tr-amt="${idx}:${ch.key}" style="width:68px;" /><span class="muted">${cargoUnitSuffix(ch.key, mode)}</span>`
                          : ""
                      }
                    </div>
                  </div>
                  ${
                    showSlider && sliderMax > 0
                      ? `<input class="cargo-range wp-tr-range" type="range" min="0" max="${Math.max(sliderMax, amount)}" step="${sliderStep}" value="${amount}" data-wp-tr-slider="${idx}:${ch.key}" aria-label="${escHtml(ch.label)} transport slider" />`
                      : ""
                  }
                </div>`;
              }).join("")}
            </div>`;
          }

          const gateBadges =
            curMode === "Stargate" && gate
              ? [
                  gate.heBlocked ? `<span class="badge badge-danger" title="Hyper-Expansionist race cannot use Stargates">HE Cannot Gate!</span>` : "",
                  gate.allyColonistsBlocked ? `<span class="badge badge-danger" title="Non-IT fleets cannot gate from a teammate starbase while carrying colonists">Ally Gate: Unload Colonists First!</span>` : "",
                  gate.missingOriginGate ? `<span class="badge badge-danger" title="Fleet must arrive at a friendly Starbase with a Stargate before jumping">No Origin Gate!</span>` : "",
                  gate.missingDestGate ? `<span class="badge badge-danger" title="Destination planet needs a friendly Starbase with a Stargate">Dest Missing Gate!</span>` : "",
                  gate.selfGate ? `<span class="badge badge-warn" title="Pick a different gated destination Starbase">Self-Gate (No Move)</span>` : "",
                  gate.vanishes ? `<span class="badge badge-danger" title="Jump exceeds 5× safe Stargate range — entire fleet will vanish!">>5× Range — Vanishes!</span>` : "",
                  gate.anyDesignCrushed ? `<span class="badge badge-danger" title="Ship hull mass exceeds 5× Stargate safe limit — heavy ships destroyed!">>5× Mass — Crushed!</span>` : "",
                  gate.maxOverloadPct > 0 ? `<span class="badge badge-warn" title="Overloading gate range/mass causes hull armor damage (~${gate.maxOverloadPct}%)">Overload ${gate.maxOverloadPct}%!</span>` : "",
                  gate.dumpsCargo ? `<span class="badge badge-warn" title="Only Interstellar Traveler (IT) races preserve cargo across Stargate jumps">Non-IT Dumps Cargo!</span>` : "",
                ]
                  .filter(Boolean)
                  .join("")
              : "";

          return `<div class="waypoint-row">
            <div style="flex:1;">
              <div class="row-between">
                <strong>#${idx + 1}: ${escHtml(destLabel)}</strong>
                <span class="mono muted" style="font-size:calc(12.5px * var(--fs-scale));white-space:nowrap;flex-shrink:0;">${etaYr} yr • ${curMode === "Stargate" ? "0 mg (Gate)" : `${legFuel} mg`}</span>
              </div>
              <div class="row-actions" style="margin-top:4px;">
                ${targetBadgeHtml}
                ${gateBadges}
                ${legSim?.runsDry ? `<span class="badge badge-danger" title="Fuel runs dry mid-flight and slows fleet to free Warp ${freeWarp}">Out of Fuel! (W${freeWarp})</span>` : ""}
                ${curMode === "Colonize" && !canColonize ? `<span class="badge badge-danger" title="Fleet lacks a Colony Module (or Orbital Construction Module for AR)">No Colony Pod!</span>` : ""}
                ${curMode === "Colonize" && (fleet.cargo_colonists || 0) < 100 ? `<span class="badge badge-warn" title="Requires at least 100 colonists aboard to colonize">Needs &ge;100 col!</span>` : ""}
                ${curMode === "Colonize" && !isArPrt && planet?.hab_now != null && planet.hab_now <= 0 ? `<span class="badge badge-danger" title="Negative surface habitability causes annual colonist die-off">Hostile (${planet.hab_now}% Hab)!</span>` : ""}
                ${curMode === "Bombard" && planet?.intel?.owner && isTeammate(gameState, planet.intel.owner) ? `<span class="badge badge-danger" title="Bombardment is blocked on teammate planets">Ally Planet (Bomb Blocked!)</span>` : ""}
                ${curMode === "Bombard" && planet?.intel?.has_starbase && planet.intel.owner && !isTeammate(gameState, planet.intel.owner) ? `<span class="badge badge-warn" title="Destroy the orbiting enemy Starbase first">Starbase Blocks Bombing!</span>` : ""}
                ${curMode === "Bombard" && !hasBombs ? `<span class="badge badge-warn" title="Fleet carries no bombing ordnance">No Bombs!</span>` : ""}
                ${(curMode === "Transport" || curMode === "UnloadAll") && planet?.intel?.owner && planet.intel.owner !== view.empire.id && isTeammate(gameState, planet.intel.owner) ? `<span class="badge badge-info" title="Teammate world: mineral unloads (gifts) work; colonist drops and cargo loading are blocked">Ally: Minerals Only</span>` : ""}
                ${curMode === "Transport" && cargoCap === 0 ? `<span class="badge badge-warn" title="Fleet has 0 kT cargo hold capacity">0 kT Cargo Hold!</span>` : ""}
                <select class="input-sm" data-wp-warp="${idx}" ${curMode === "Stargate" ? "disabled title=\"Stargate jumps are instant (0 fuel)\"" : ""}>${warpOpts}</select>
                <select class="input-sm" data-wp-task="${idx}">${taskOpts}</select>
              </div>
              ${extraTaskHtml}
            </div>
            <div class="wp-row-controls">
              ${wps.length > 1 ? `<button class="btn-icon" data-wp-up="${idx}" ${idx === 0 ? "disabled" : ""} title="Move Waypoint Up">↑</button><button class="btn-icon" data-wp-dn="${idx}" ${idx === wps.length - 1 ? "disabled" : ""} title="Move Waypoint Down">↓</button>` : ""}
              <button class="btn-icon" data-wp-del="${idx}" title="Remove Waypoint">✕</button>
            </div>
          </div>`;
        })
        .join("")
    : `<div class="muted">No waypoints plotted. Toggle <strong>Plot Route</strong> or Shift+Click on starmap (click friendly fleet to Rendezvous, enemy fleet to Intercept).</div>`;

  const armorBadge = totalArmorDmg > 0
    ? `<span class="badge badge-warn">Armor Dmg: ${totalArmorDmg}</span>`
    : "";
  const radBadge =
    hasRadiating && (fleet.cargo_colonists || 0) > 0
      ? `<span class="badge badge-danger" title="Hydro-Ram Scoop radiation kills 50% of loaded colonists each year!">Radiating: -50% col/yr!</span>`
      : "";
  const isPrt = view.empire?.race?.prt === "Is";
  const orbitStatusBadge = orbitOwned
    ? orbitOwned.starbase
      ? `<span class="badge badge-ok" title="Docked at friendly Starbase: 100% refuel & full armor repair each turn">Orbiting SB: 100% Refuel &amp; Repair</span>`
      : `<span class="badge badge-info" title="Colony without Starbase: no refuel, slow hull repair">Colony Orbit: ${isPrt ? "20%" : "10%"}/yr Repair, No Refuel</span>`
    : orbitCargoPlanet?.is_ally && orbitForeign?.intel?.has_starbase
      ? `<span class="badge badge-ok" title="Docked at teammate Starbase: refuel &amp; repair each turn">Orbiting Ally SB: Refuel &amp; Repair</span>`
      : "";

  const rdvOwn = view.owned_fleets
    .filter((f) => f.id !== fleet.id)
    .map((f) => ({ kind: "owned", fleet: f, dist: Math.hypot(f.x - fleet.x, f.y - fleet.y) }));
  const rdvEnemy = (view.scanned_fleets || [])
    .map((f) => ({ kind: "enemy", fleet: f, dist: Math.hypot(f.x - fleet.x, f.y - fleet.y) }));
  const rdvCandidates = [...rdvOwn, ...rdvEnemy].sort((a, b) => a.dist - b.dist);
  const rdvSpeed = Math.max(1, maxWarp * maxWarp);
  const rdvOpts = rdvCandidates.length
    ? rdvCandidates
        .map(({ kind, fleet: tf, dist }) => {
          const eta = Math.ceil(dist / rdvSpeed);
          const tag =
            kind === "owned"
              ? "Friendly"
              : isTeammate(gameState, tf.owner)
                ? `Ally #${tf.owner}`
                : `Emp #${tf.owner}`;
          return `<option value="${kind}:${tf.id}">[${tag}] ${escHtml(tf.name)} — ${dist.toFixed(0)} ly (~${eta} yr)</option>`;
        })
        .join("")
    : `<option value="">No other fleets in sight</option>`;

  const myFuelNeed = Math.max(0, fuelCap - fuelVal);
  const firstOtherFuel = coLocatedFleets.length ? (coLocatedFleets[0].fuel ?? 0) : 0;
  const firstFuelNeed = coLocatedFleets.length
    ? Math.max(0, fleetFuelCapacity(gameState, coLocatedFleets[0]) - firstOtherFuel)
    : 0;
  const defaultFuelAmt =
    fuelVal > 0
      ? Math.min(fuelVal, firstFuelNeed > 0 ? firstFuelNeed : Math.min(50, fuelVal))
      : Math.min(firstOtherFuel, myFuelNeed > 0 ? myFuelNeed : Math.min(50, firstOtherFuel));

  const mergeHtml = coLocatedFleets.length
    ? `<div class="row-actions" style="margin-top:6px;">
        <select id="fleet-merge-source" style="flex:1;">
          ${coLocatedFleets.map((f) => `<option value="${f.id}">${escHtml(f.name)} (${fleetShipCount(f)} ships)</option>`).join("")}
        </select>
        <button id="btn-fleet-merge" class="btn btn-sm">Merge Into Here</button>
      </div>
      <div style="margin-top:6px;display:flex;flex-direction:column;gap:4px;">
        <select id="fleet-fuel-target" style="width:100%;">
          ${coLocatedFleets
            .map((f) => {
              const cap = fleetFuelCapacity(gameState, f);
              const need = Math.max(0, cap - (f.fuel ?? 0));
              return `<option value="${f.id}" data-need="${need}" data-fuel="${f.fuel ?? 0}">${escHtml(f.name)} (${f.fuel ?? 0}/${cap} mg${need > 0 ? `, need ${need}` : ", full"})</option>`;
            })
            .join("")}
        </select>
        <div class="row-actions">
          <input id="fleet-fuel-amt" type="number" min="1" max="${Math.max(fuelVal, firstOtherFuel, 1)}" value="${defaultFuelAmt}" style="width:68px;" />
          <button id="btn-fleet-fuel" class="btn btn-sm" ${fuelVal <= 0 ? "disabled" : ""}>Send Fuel</button>
          <button id="btn-fleet-fuel-fill" class="btn btn-sm" ${fuelVal <= 0 || firstFuelNeed <= 0 ? "disabled" : ""} title="Top off target fleet tank">Fill Target</button>
          <button id="btn-fleet-fuel-take" class="btn btn-sm" ${myFuelNeed <= 0 ? "disabled" : ""} title="Refill this fleet from selected co-located fleet">Take Fuel</button>
        </div>
      </div>`
    : `<div class="muted no-phone" style="font-size:calc(12.5px * var(--fs-scale));margin-top:4px;">No other friendly fleets at this coordinate to merge or refuel.</div>`;

  const initSplitShips = {};
  for (const [did, cnt] of shipEntries) {
    initSplitShips[did] = cnt > 1 ? 1 : 0;
  }
  const initCargoSplit = computeProportionalCargoSplit(gameState, fleet, initSplitShips);
  const srcIron = fleet.cargo_minerals?.ironium || 0;
  const srcBor = fleet.cargo_minerals?.boranium || 0;
  const srcGerm = fleet.cargo_minerals?.germanium || 0;
  const srcCol = fleet.cargo_colonists || 0;
  const splitCargoHtml =
    usedCargo > 0
      ? `<div class="panel-box" style="padding:8px;margin-top:2px;">
          <div class="row-between" style="margin-bottom:4px;gap:6px;">
            <span style="font-size:calc(12.5px * var(--fs-scale));font-weight:600;">Cargo to Move</span>
            <div class="row-actions" style="gap:6px;">
              <span id="split-cargo-summary" class="mono muted" style="font-size:calc(12px * var(--fs-scale));">New ${initCargoSplit.newUsed}/${initCargoSplit.newCap} kT · Stay ${initCargoSplit.remUsed}/${initCargoSplit.remCap} kT</span>
              <button id="btn-split-cargo-auto" type="button" class="btn btn-sm" title="Split cargo proportionally by cargo capacity">Auto</button>
            </div>
          </div>
          <div class="form-grid" style="gap:4px;">
            ${srcIron > 0 ? `<label>Ironium (/${srcIron})<input id="split-cargo-iron" type="number" min="0" max="${srcIron}" value="${initCargoSplit.cargo_minerals.ironium}" /></label>` : ""}
            ${srcBor > 0 ? `<label>Boranium (/${srcBor})<input id="split-cargo-bor" type="number" min="0" max="${srcBor}" value="${initCargoSplit.cargo_minerals.boranium}" /></label>` : ""}
            ${srcGerm > 0 ? `<label>Germanium (/${srcGerm})<input id="split-cargo-germ" type="number" min="0" max="${srcGerm}" value="${initCargoSplit.cargo_minerals.germanium}" /></label>` : ""}
            ${srcCol > 0 ? `<label>Colonists (/${srcCol})<input id="split-cargo-col" type="number" min="0" max="${srcCol}" step="100" value="${initCargoSplit.cargo_colonists}" /></label>` : ""}
          </div>
        </div>`
      : "";

  const splitHtml = totalShips > 1
    ? `<details id="fleet-split-details" style="margin-top:6px;">
        <summary class="muted" style="cursor:pointer;font-size:calc(13.5px * var(--fs-scale));">Split Fleet...</summary>
        <div style="margin-top:6px;display:flex;flex-direction:column;gap:4px;">
          ${shipEntries
            .map(([did, cnt]) => {
              const d = designLookup.get(did);
              return `<div class="row-between">
                <span>${escHtml(d?.name || `Design #${did}`)} (max ${cnt})</span>
                <input type="number" class="split-ship-qty" data-did="${did}" min="0" max="${cnt}" value="${cnt > 1 ? 1 : 0}" style="width:58px;" />
              </div>`;
            })
            .join("")}
          ${splitCargoHtml}
          <div class="row-actions">
            <input id="split-new-name" type="text" placeholder="New fleet name (optional)" style="flex:1;" />
            <button id="btn-fleet-split" class="btn btn-sm btn-primary">Split Out</button>
          </div>
        </div>
      </details>`
    : "";

  const ORBITAL_CARGO_CHANNELS = [
    { key: "ironium", short: "iron", label: "Ironium", color: "var(--ironium)", cls: "cargo-range-iron" },
    { key: "boranium", short: "bor", label: "Boranium", color: "var(--boranium)", cls: "cargo-range-bor" },
    { key: "germanium", short: "germ", label: "Germanium", color: "var(--germanium)", cls: "cargo-range-germ" },
    { key: "colonists", short: "col", label: "Colonists", color: "var(--accent)", cls: "cargo-range-col" },
  ];
  const cargoSig = orbitCargoPlanet
    ? `${fleet.id}:${orbitCargoPlanet.id}:${fleet.cargo_minerals?.ironium || 0}:${fleet.cargo_minerals?.boranium || 0}:${fleet.cargo_minerals?.germanium || 0}:${fleet.cargo_colonists || 0}:${cargoCap}:${orbitCargoPlanet.surface?.ironium || 0}:${orbitCargoPlanet.surface?.boranium || 0}:${orbitCargoPlanet.surface?.germanium || 0}:${orbitCargoPlanet.population || 0}:${orbitCargoPlanet.is_unowned ? 1 : 0}:${orbitCargoPlanet.is_foreign ? 1 : 0}`
    : "";
  const initCargoDraft = orbitCargoPlanet && ctx.cargoDraft?.sig === cargoSig ? ctx.cargoDraft.targetKt : null;
  const initCargoPlan = orbitCargoPlanet && cargoCap > 0
    ? computeOrbitalCargoPlan(fleet, orbitCargoPlanet, cargoCap, initCargoDraft)
    : null;
  const noColCargo = Boolean(orbitCargoPlanet?.is_unowned || orbitCargoPlanet?.is_foreign);
  const visibleCargoChannels = noColCargo
    ? ORBITAL_CARGO_CHANNELS.filter((ch) => ch.key !== "colonists")
    : ORBITAL_CARGO_CHANNELS;
  const usedUnloadableCargo = noColCargo
    ? (fleet.cargo_minerals?.ironium || 0) +
      (fleet.cargo_minerals?.boranium || 0) +
      (fleet.cargo_minerals?.germanium || 0)
    : usedCargo;
  const formatCargoPlanetTxt = (plan, key) => {
    const pKey = key === "colonists" ? "population" : key;
    const before = plan.beforePlanet[pKey] ?? 0;
    const after = plan.afterPlanet[pKey] ?? 0;
    const delta = plan.deltas[key] ?? 0;
    const unit = key === "colonists" ? "" : " kT";
    const base = `${orbitCargoPlanet.name}: ${before.toLocaleString()}${unit}`;
    return delta !== 0 ? `${base} → ${after.toLocaleString()}${unit}` : base;
  };
  const formatCargoColDetail = (plan) => {
    const delta = plan.deltas.colonists;
    const deltaTxt =
      delta > 0
        ? ` (+${delta.toLocaleString()} load)`
        : delta < 0
          ? ` (${delta.toLocaleString()} unload)`
          : "";
    const floorTxt =
      plan.maxLoadableCol === 0 && plan.beforePlanet.population > 0
        ? " • 1,000 colony floor"
        : "";
    return `${plan.targetCol.toLocaleString()} col (1 kT = 100 col)${deltaTxt}${floorTxt}`;
  };
  const cargoScopeLabel = orbitCargoPlanet?.is_unowned
    ? " — Unowned"
    : orbitCargoPlanet?.is_foreign
      ? orbitCargoPlanet.is_ally
        ? " — Ally (Mineral Gifts)"
        : " — Foreign (Mineral Unload)"
      : "";
  const foreignCargoNote = orbitCargoPlanet?.is_foreign
    ? `<div class="muted small-note" style="margin-bottom:6px;">${
        orbitCargoPlanet.is_ally
          ? "Ally — mineral gifts allowed, colonists &amp; loading blocked."
          : "Foreign world — mineral unloads allowed; loading &amp; instant colonist drops blocked (use Waypoint Transport to invade)."
      }</div>`
    : "";
  const cargoTransferHtml = orbitCargoPlanet && cargoCap > 0 && initCargoPlan
    ? `<div class="panel-box" id="orbital-cargo-panel">
        <div class="row-between" style="margin-bottom:4px;gap:6px;">
          <h3>Orbital Cargo (${escHtml(orbitCargoPlanet.name)}${cargoScopeLabel})</h3>
          <span id="cargo-hold-summary" class="mono muted">${initCargoPlan.totalDraftKt}/${initCargoPlan.effectiveCap} kT · ${initCargoPlan.freeKt} free</span>
        </div>
        ${foreignCargoNote}
        <div class="bar-track cargo-seg-track" style="margin-bottom:8px;">${ORBITAL_CARGO_CHANNELS.map((ch) => {
          const segPct = initCargoPlan.effectiveCap > 0
            ? ((initCargoPlan.targetKt[ch.key] / initCargoPlan.effectiveCap) * 100).toFixed(2)
            : "0.00";
          return `<div class="cargo-seg" data-cargo-seg="${ch.key}" style="width:${segPct}%;background:${ch.color};"></div>`;
        }).join("")}</div>
        <div class="cargo-slider-list">
          ${visibleCargoChannels.map((ch) => {
            const valKt = initCargoPlan.targetKt[ch.key];
            const maxCh = initCargoPlan.maxKt[ch.key];
            const isDisabled = maxCh === 0 && valKt === 0;
            const changed = initCargoPlan.deltas[ch.key] !== 0;
            return `<div class="cargo-slider-row">
              <div class="cargo-row-head">
                <div class="cargo-row-info">
                  <strong>${ch.label}</strong>
                  <span class="mono cargo-planet-delta ${changed ? "accent" : "muted"}" data-cargo-planet="${ch.key}">${escHtml(formatCargoPlanetTxt(initCargoPlan, ch.key))}</span>
                </div>
                <div class="cargo-kt-box">
                  <input id="cargo-target-${ch.short}" data-cargo-num="${ch.key}" class="input-sm cargo-num-input" type="number" inputmode="numeric" min="0" max="${maxCh}" step="1" value="${valKt}" ${isDisabled ? "disabled" : ""} aria-label="${ch.label} hold kT" />
                  <span class="mono muted">kT</span>
                </div>
              </div>
              <input id="cargo-slider-${ch.short}" data-cargo-slider="${ch.key}" class="cargo-range ${ch.cls}" type="range" min="0" max="${Math.max(1, initCargoPlan.effectiveCap)}" step="1" value="${valKt}" ${isDisabled ? "disabled" : ""} aria-label="${ch.label} slider" />
              ${ch.key === "colonists" ? `<div id="cargo-col-detail" class="mono muted cargo-col-sub">${escHtml(formatCargoColDetail(initCargoPlan))}</div>` : ""}
            </div>`;
          }).join("")}
        </div>
        <div class="row-actions" style="flex-wrap:wrap;">
          <button id="btn-cargo-apply" type="button" class="btn btn-sm btn-primary" ${!initCargoPlan.hasChanges ? "disabled" : ""}>Apply Cargo</button>
          <button id="btn-cargo-reset" type="button" class="btn btn-sm" ${!initCargoPlan.hasChanges ? "disabled" : ""}>Reset</button>
          <button id="btn-cargo-unload-all" type="button" class="btn btn-sm" ${usedUnloadableCargo === 0 ? "disabled" : ""}>Unload All</button>
        </div>
        ${hasRadiating ? `<div class="muted small-note" style="color:var(--danger-text);margin-top:5px;">Warning: Radiating Hydro-Ram Scoop kills 50% of colonists carried each turn.</div>` : ""}
      </div>`
    : "";

  const colocatedSalvage =
    !orbitCargoPlanet && cargoCap > 0
      ? (gameState.view.visible_salvage || []).find(
          (s) => Math.hypot((s.x || 0) - fleet.x, (s.y || 0) - fleet.y) < 0.5
        )
      : null;
  const freeHoldKt = Math.max(0, cargoCap - usedCargo);
  const salvageTransferHtml = colocatedSalvage
    ? (() => {
        const m = colocatedSalvage.minerals || {};
        const si = m.ironium || 0;
        const sb = m.boranium || 0;
        const sg = m.germanium || 0;
        const canLoad = freeHoldKt > 0 && si + sb + sg > 0;
        return `<div class="panel-box" id="deep-space-salvage-panel">
          <div class="row-between" style="margin-bottom:4px;gap:6px;">
            <h3>Deep-Space Salvage (#${colocatedSalvage.id})</h3>
            <span class="mono muted">${freeHoldKt} kT free</span>
          </div>
          <div class="mono" style="margin-bottom:6px;font-size:calc(12.5px * var(--fs-scale));">
            <span class="iron-color">I:${si}</span> • <span class="bor-color">B:${sb}</span> • <span class="germ-color">G:${sg}</span> kT
          </div>
          <div class="row-actions" style="flex-wrap:wrap;">
            <button id="btn-salvage-load-all" type="button" class="btn btn-sm btn-primary" ${canLoad ? "" : "disabled"}>Load All Salvage</button>
            <button id="btn-salvage-load-i" type="button" class="btn btn-sm" ${canLoad && si > 0 ? "" : "disabled"}>Load I</button>
            <button id="btn-salvage-load-b" type="button" class="btn btn-sm" ${canLoad && sb > 0 ? "" : "disabled"}>Load B</button>
            <button id="btn-salvage-load-g" type="button" class="btn btn-sm" ${canLoad && sg > 0 ? "" : "disabled"}>Load G</button>
          </div>
        </div>`;
      })()
    : "";

  const isGuarding = isFleetGuarding(gameState, fleet);
  const isIdle = isFleetIdle(gameState, fleet);
  const stateBadge = isGuarding
    ? `<span class="badge badge-ok" title="Stationed on Guard / Hold (hidden from idle markers &amp; alerts)">On Guard</span>`
    : isIdle
      ? `<span class="badge badge-warn" title="Fleet has no active orders">Idle</span>`
      : "";
  const fleetStatusBadges = [
    stateBadge,
    armorBadge,
    radBadge,
    orbitStatusBadge,
    cloakPct > 0 ? `<span class="badge badge-ok">Cloak ${cloakPct}%</span>` : "",
  ]
    .filter(Boolean)
    .join("");
  const renameHtml = `<div class="row-actions" style="margin-bottom:6px;flex-wrap:nowrap;gap:6px;">
        <input id="fleet-rename-input" type="text" value="${escHtml(fleet.name)}" style="flex:1;min-width:0;" />
        <button id="btn-fleet-rename" class="btn btn-sm" style="flex-shrink:0;">Rename</button>
      </div>`;
  html += `
    <div class="panel-box">
      <div style="margin-bottom:6px;">
        <h3 class="sheet-repeats" style="margin:0 0 2px 0;">${escHtml(fleet.name)}</h3>
        <div class="mono muted" style="font-size:calc(12.5px * var(--fs-scale));">${escHtml(resolveFleetLocationLabel(gameState, fleet.x, fleet.y, { prefixOrbit: true }))} • Ideal W${maxWarp}${freeWarp > 0 ? ` • Free W${freeWarp}` : ""}</div>
      </div>
      ${fleetStatusBadges ? `<div class="row-actions" style="margin-bottom:6px;flex-wrap:wrap;">${fleetStatusBadges}</div>` : ""}
      ${ctx.isMobileQueue ? "" : renameHtml}
      ${shipsHtml}
      <div style="margin-top:6px;">
        <div class="row-between" style="font-size:calc(12.5px * var(--fs-scale));">
          <span class="muted">Fuel Tank</span>
          <span class="mono">${fuelVal} / ${fuelCap} mg (${fuelPct}%)</span>
        </div>
        <div class="bar-track" style="margin-top:2px;"><div class="bar-fill" style="width:${fuelPct}%;background:var(--armor);"></div></div>
      </div>
      <div class="muted" style="margin-top:6px;">
        Cargo (${usedCargo}/${cargoCap} kT): ${fleet.cargo_colonists.toLocaleString()} col | I:${fleet.cargo_minerals.ironium} B:${fleet.cargo_minerals.boranium} G:${fleet.cargo_minerals.germanium}
      </div>
      ${mergeHtml}
      ${splitHtml}
    </div>

    ${cargoTransferHtml}
    ${salvageTransferHtml}

    <div class="panel-box second-col">
      <div class="row-between" style="margin-bottom:6px;gap:6px;flex-wrap:wrap;">
        <div class="row-actions" style="gap:6px;flex-wrap:wrap;">
          <h3 style="margin:0;">Waypoints</h3>
          ${
            isGuarding
              ? `<span class="mono small-note muted">Holding position • 0 mg/yr${wps.length > 1 ? ` (${wps.length - 1} queued)` : ""}</span>`
              : wps.length
                ? `<span class="mono small-note ${routeSim.runsDry ? "danger-txt" : "muted"}">Route: ${routeSim.totalEtaYr} yr • ${routeSim.totalBurned} mg • End ${routeSim.endFuel}/${fuelCap} mg</span>`
                : ""
          }
          ${routeSim.runsDryOnRepeat ? `<span class="badge badge-warn" title="Repeating route will run out of fuel on cycle #2">Repeat Cycle 2 Dry!</span>` : ""}
        </div>
        <div class="row-actions" style="flex-wrap:wrap;">
          <label class="row-actions muted" style="font-size:calc(12.5px * var(--fs-scale));"><input id="fleet-repeat-orders" type="checkbox" ${repeatOrders ? "checked" : ""} /> Repeat</label>
          <button id="btn-fleet-hold-toggle" class="btn btn-sm ${isGuarding ? "btn-primary" : ""}" ${gameState.spectator ? "disabled" : ""} title="${isGuarding ? "Release Guard order" : "Station fleet on Guard (clears idle marker &amp; alerts)"}">${isGuarding ? "Release Guard" : "Guard"}</button>
          <button id="btn-fleet-patrol-here" class="btn btn-sm" title="Patrol current location (auto-intercept enemies inside range)">${ctx.isMobileQueue ? "Patrol" : "Patrol Here"}</button>
          <button id="btn-fleet-plot" class="btn btn-sm ${ctx.plotMode ? "btn-primary" : ""}">${ctx.plotMode ? "Plotting..." : ctx.isMobileQueue ? "Plot" : "Plot on Map"}</button>
          <button id="btn-fleet-clear-wps" class="btn btn-sm">Clear</button>
        </div>
      </div>
      ${wpHtml}
      <div class="row-actions" style="margin-top:8px;">
        <select id="fleet-rendezvous-target" style="flex:1;">${rdvOpts}</select>
        <button id="btn-fleet-rendezvous" class="btn btn-sm" ${rdvCandidates.length ? "" : "disabled"} title="Plot dynamic intercept/rendezvous waypoint onto selected fleet">${rdvCandidates[0]?.kind === "enemy" ? "Intercept" : "Rendezvous"}</button>
      </div>
    </div>

    <div class="panel-box">
      <h3>Battle Plan</h3>
      <div class="form-grid" style="margin-bottom:0;">
        <label>Primary Target
          <select id="bp-primary">${BATTLE_PRIORITIES.map((p) => `<option value="${p}" ${bp.primary === p ? "selected" : ""}>${p}</option>`).join("")}</select>
        </label>
        <label>Secondary Target
          <select id="bp-secondary">${BATTLE_PRIORITIES.map((p) => `<option value="${p}" ${bp.secondary === p ? "selected" : ""}>${p}</option>`).join("")}</select>
        </label>
        <label>Tactic
          <select id="bp-tactic">${BATTLE_TACTICS.map((t) => `<option value="${t}" ${bp.tactic === t ? "selected" : ""}>${t}</option>`).join("")}</select>
        </label>
        <label>Disengage After Round
          <input id="bp-disengage" type="number" min="1" max="16" value="${bp.disengage_round}" />
        </label>
        <label style="grid-column:1 / -1;display:flex;flex-direction:row;align-items:center;gap:6px;">
          <input id="bp-mine-sweep" type="checkbox" ${bp.allow_mine_sweep ? "checked" : ""} />
          <span>Allow Mine Sweeping</span>
        </label>
      </div>
    </div>
    ${ctx.isMobileQueue ? `<div class="panel-box">${renameHtml}</div>` : ""}
  `;

  container.innerHTML = html;
  wireFleetQuickPick(container, ctx);

  container.querySelector("#btn-fleet-rename")?.addEventListener("click", () => {
    const newName = container.querySelector("#fleet-rename-input")?.value?.trim();
    if (newName && newName !== fleet.name) {
      ctx.onRenameFleet?.(fleet.id, newName);
    }
  });

  container.querySelector("#btn-fleet-merge")?.addEventListener("click", () => {
    const srcId = Number(container.querySelector("#fleet-merge-source")?.value);
    if (srcId) {
      ctx.onMergeFleets?.({ source_fleet_id: srcId, target_fleet_id: fleet.id });
    }
  });

  container.querySelector("#fleet-fuel-target")?.addEventListener("change", (ev) => {
    const opt = ev.target.selectedOptions?.[0];
    const need = Number(opt?.dataset?.need || 0);
    const otherFuel = Number(opt?.dataset?.fuel || 0);
    const amtInp = container.querySelector("#fleet-fuel-amt");
    const fillBtn = container.querySelector("#btn-fleet-fuel-fill");
    if (fillBtn) fillBtn.disabled = fuelVal <= 0 || need <= 0;
    if (amtInp) {
      amtInp.max = String(Math.max(fuelVal, otherFuel, 1));
      amtInp.value = String(
        fuelVal > 0
          ? Math.min(fuelVal, need > 0 ? need : Math.min(50, fuelVal))
          : Math.min(otherFuel, myFuelNeed > 0 ? myFuelNeed : Math.min(50, otherFuel))
      );
    }
  });

  container.querySelector("#btn-fleet-fuel")?.addEventListener("click", () => {
    const tgtId = Number(container.querySelector("#fleet-fuel-target")?.value);
    const rawAmt = Math.round(Number(container.querySelector("#fleet-fuel-amt")?.value || 0));
    if (!tgtId) return;
    if (fuelVal <= 0) {
      ctx.onToast?.("This fleet has no fuel to send.", true);
      return;
    }
    if (!Number.isFinite(rawAmt) || rawAmt <= 0) {
      ctx.onToast?.("Enter a fuel amount greater than 0.", true);
      return;
    }
    const amt = Math.min(fuelVal, rawAmt);
    ctx.onTransferFuel?.({ source_fleet_id: fleet.id, target_fleet_id: tgtId, amount: amt });
  });

  container.querySelector("#btn-fleet-fuel-fill")?.addEventListener("click", () => {
    const sel = container.querySelector("#fleet-fuel-target");
    const tgtId = Number(sel?.value);
    const need = Number(sel?.selectedOptions?.[0]?.dataset?.need || 0);
    if (!tgtId) return;
    if (need <= 0) {
      ctx.onToast?.("Target fleet tank is already full.");
      return;
    }
    const amt = Math.min(fuelVal, need);
    if (amt <= 0) {
      ctx.onToast?.("Source fleet has no fuel to transfer.", true);
      return;
    }
    ctx.onTransferFuel?.({ source_fleet_id: fleet.id, target_fleet_id: tgtId, amount: amt });
  });

  container.querySelector("#btn-fleet-fuel-take")?.addEventListener("click", () => {
    const sel = container.querySelector("#fleet-fuel-target");
    const srcId = Number(sel?.value);
    const otherFuel = Number(sel?.selectedOptions?.[0]?.dataset?.fuel || 0);
    if (!srcId) return;
    if (myFuelNeed <= 0) {
      ctx.onToast?.("This fleet's tank is already full.");
      return;
    }
    if (otherFuel <= 0) {
      ctx.onToast?.("Selected fleet has no spare fuel.", true);
      return;
    }
    const amt = Math.min(myFuelNeed, otherFuel);
    ctx.onTransferFuel?.({ source_fleet_id: srcId, target_fleet_id: fleet.id, amount: amt });
  });

  const rdvSelect = container.querySelector("#fleet-rendezvous-target");
  const rdvBtn = container.querySelector("#btn-fleet-rendezvous");
  rdvSelect?.addEventListener("change", () => {
    if (rdvBtn) {
      rdvBtn.textContent = String(rdvSelect.value || "").startsWith("enemy:")
        ? "Intercept"
        : "Rendezvous";
    }
  });
  rdvBtn?.addEventListener("click", () => {
    const val = container.querySelector("#fleet-rendezvous-target")?.value;
    if (!val) return;
    const [kind, idStr] = val.split(":");
    const tid = Number(idStr);
    const target =
      kind === "owned"
        ? view.owned_fleets.find((f) => f.id === tid)
        : (view.scanned_fleets || []).find((f) => f.id === tid);
    if (!target) return;
    ctx.onPlotWaypoint?.(fleet.id, {
      x: target.x,
      y: target.y,
      planet_id: null,
      target_fleet_id: target.id,
    });
  });

  const readSplitShips = () => {
    const ships = {};
    let countSum = 0;
    container.querySelectorAll(".split-ship-qty").forEach((inp) => {
      const maxVal = Number(inp.max || 0);
      const val = Math.min(maxVal, Math.max(0, Math.floor(Number(inp.value || 0))));
      if (val > 0) {
        ships[Number(inp.dataset.did)] = val;
        countSum += val;
      }
    });
    return { ships, countSum };
  };

  const readSplitCargo = () => {
    const clampVal = (sel, maxVal) => {
      const el = container.querySelector(sel);
      if (!el) return 0;
      return Math.min(maxVal, Math.max(0, Math.floor(Number(el.value || 0))));
    };
    return {
      ironium: clampVal("#split-cargo-iron", srcIron),
      boranium: clampVal("#split-cargo-bor", srcBor),
      germanium: clampVal("#split-cargo-germ", srcGerm),
      colonists: clampVal("#split-cargo-col", srcCol),
    };
  };

  const updateSplitCargoSummary = () => {
    const summaryEl = container.querySelector("#split-cargo-summary");
    if (!summaryEl) return null;
    const { ships } = readSplitShips();
    const mv = readSplitCargo();
    const remShips = {};
    for (const [did, cnt] of shipEntries) {
      const left = Math.max(0, cnt - (ships[did] || 0));
      if (left > 0) remShips[did] = left;
    }
    const newCap = fleetCargoCapacity(gameState, { ships });
    const remCap = fleetCargoCapacity(gameState, { ships: remShips });
    const newUsed =
      mv.ironium + mv.boranium + mv.germanium + Math.ceil(mv.colonists / 100);
    const remUsed =
      (srcIron - mv.ironium) +
      (srcBor - mv.boranium) +
      (srcGerm - mv.germanium) +
      Math.ceil((srcCol - mv.colonists) / 100);
    summaryEl.textContent = `New ${newUsed}/${newCap} kT · Stay ${remUsed}/${remCap} kT`;
    summaryEl.style.color =
      newUsed > newCap || remUsed > remCap ? "var(--danger)" : "";
    return { mv, newCap, remCap, newUsed, remUsed };
  };

  const applyAutoCargoSplit = () => {
    const { ships } = readSplitShips();
    const auto = computeProportionalCargoSplit(gameState, fleet, ships);
    const setIf = (sel, val) => {
      const el = container.querySelector(sel);
      if (el) el.value = String(val);
    };
    setIf("#split-cargo-iron", auto.cargo_minerals.ironium);
    setIf("#split-cargo-bor", auto.cargo_minerals.boranium);
    setIf("#split-cargo-germ", auto.cargo_minerals.germanium);
    setIf("#split-cargo-col", auto.cargo_colonists);
    updateSplitCargoSummary();
  };

  if (usedCargo > 0) {
    container.querySelectorAll(".split-ship-qty").forEach((inp) => {
      inp.addEventListener("input", applyAutoCargoSplit);
      inp.addEventListener("change", applyAutoCargoSplit);
    });
    ["#split-cargo-iron", "#split-cargo-bor", "#split-cargo-germ", "#split-cargo-col"].forEach(
      (sel) => {
        const el = container.querySelector(sel);
        el?.addEventListener("input", updateSplitCargoSummary);
        el?.addEventListener("change", updateSplitCargoSummary);
      }
    );
    container.querySelector("#btn-split-cargo-auto")?.addEventListener("click", applyAutoCargoSplit);
  }

  container.querySelector("#btn-fleet-split")?.addEventListener("click", () => {
    const { ships, countSum } = readSplitShips();
    if (countSum <= 0) {
      ctx.onToast?.("Select at least 1 ship to split out.", true);
      return;
    }
    if (countSum >= totalShips) {
      ctx.onToast?.("Must leave at least 1 ship in the original fleet.", true);
      return;
    }
    const cargoCheck = usedCargo > 0 ? updateSplitCargoSummary() : null;
    if (cargoCheck) {
      if (cargoCheck.newUsed > cargoCheck.newCap) {
        ctx.onToast?.(
          `New fleet cargo (${cargoCheck.newUsed} kT) exceeds its capacity (${cargoCheck.newCap} kT). Click Auto to rebalance.`,
          true
        );
        return;
      }
      if (cargoCheck.remUsed > cargoCheck.remCap) {
        ctx.onToast?.(
          `Remaining cargo (${cargoCheck.remUsed} kT) exceeds staying fleet capacity (${cargoCheck.remCap} kT). Click Auto to rebalance.`,
          true
        );
        return;
      }
    }
    const mv = cargoCheck ? cargoCheck.mv : { ironium: 0, boranium: 0, germanium: 0, colonists: 0 };
    const newName = container.querySelector("#split-new-name")?.value?.trim() || null;
    ctx.onSplitFleet?.({
      source_fleet_id: fleet.id,
      ships,
      cargo_colonists: mv.colonists,
      cargo_minerals: {
        ironium: mv.ironium,
        boranium: mv.boranium,
        germanium: mv.germanium,
      },
      new_name: newName,
    });
  });

  if (orbitCargoPlanet && initCargoPlan) {
    let currentPlan = initCargoPlan;
    const syncCargoDom = (plan, opts = {}) => {
      currentPlan = plan;
      const summaryEl = container.querySelector("#cargo-hold-summary");
      if (summaryEl) {
        summaryEl.textContent = `${plan.totalDraftKt}/${plan.effectiveCap} kT · ${plan.freeKt} free`;
      }
      for (const ch of ORBITAL_CARGO_CHANNELS) {
        const valKt = plan.targetKt[ch.key];
        const maxCh = plan.maxKt[ch.key];
        const isDisabled = maxCh === 0 && valKt === 0;
        const segEl = container.querySelector(`[data-cargo-seg="${ch.key}"]`);
        if (segEl) {
          const segPct = plan.effectiveCap > 0 ? ((valKt / plan.effectiveCap) * 100).toFixed(2) : "0.00";
          segEl.style.width = `${segPct}%`;
        }
        const planetEl = container.querySelector(`[data-cargo-planet="${ch.key}"]`);
        if (planetEl) {
          const changed = plan.deltas[ch.key] !== 0;
          planetEl.textContent = formatCargoPlanetTxt(plan, ch.key);
          planetEl.classList.toggle("accent", changed);
          planetEl.classList.toggle("muted", !changed);
        }
        const sliderEl = container.querySelector(`[data-cargo-slider="${ch.key}"]`);
        if (sliderEl) {
          sliderEl.max = String(Math.max(1, plan.effectiveCap));
          sliderEl.value = String(valKt);
          sliderEl.disabled = isDisabled;
        }
        const numEl = container.querySelector(`[data-cargo-num="${ch.key}"]`);
        if (numEl) {
          numEl.max = String(maxCh);
          numEl.disabled = isDisabled;
          const keepBlank = !opts.commitActiveEmpty && document.activeElement === numEl && numEl.value === "";
          if (!keepBlank) numEl.value = String(valKt);
        }
      }
      const colDetailEl = container.querySelector("#cargo-col-detail");
      if (colDetailEl) {
        colDetailEl.textContent = formatCargoColDetail(plan);
      }
      const applyBtn = container.querySelector("#btn-cargo-apply");
      if (applyBtn) applyBtn.disabled = !plan.hasChanges;
      const resetBtn = container.querySelector("#btn-cargo-reset");
      if (resetBtn) resetBtn.disabled = !plan.hasChanges;
      ctx.onSetCargoDraft?.(plan.hasChanges ? { sig: cargoSig, targetKt: plan.targetKt } : null);
    };

    const applyChannelInput = (key, rawVal, commitActiveEmpty = false) => {
      const nextDraft = {
        ...currentPlan.targetKt,
        [key]: rawVal === "" ? 0 : Number(rawVal),
      };
      const nextPlan = computeOrbitalCargoPlan(fleet, orbitCargoPlanet, cargoCap, nextDraft, key);
      syncCargoDom(nextPlan, { commitActiveEmpty });
    };

    container.querySelectorAll("[data-cargo-slider]").forEach((slider) =>
      slider.addEventListener("input", () => {
        applyChannelInput(slider.dataset.cargoSlider, slider.value, true);
      })
    );

    container.querySelectorAll("[data-cargo-num]").forEach((inp) => {
      inp.addEventListener("input", () => {
        applyChannelInput(inp.dataset.cargoNum, inp.value, false);
      });
      inp.addEventListener("change", () => {
        applyChannelInput(inp.dataset.cargoNum, inp.value, true);
      });
      inp.addEventListener("keydown", (ev) => {
        if (ev.key === "Enter") {
          ev.preventDefault();
          applyChannelInput(inp.dataset.cargoNum, inp.value, true);
          if (currentPlan.hasChanges) {
            container.querySelector("#btn-cargo-apply")?.click();
          }
        }
      });
    });

    container.querySelector("#btn-cargo-reset")?.addEventListener("click", () => {
      const resetPlan = computeOrbitalCargoPlan(fleet, orbitCargoPlanet, cargoCap, currentPlan.curKt);
      syncCargoDom(resetPlan, { commitActiveEmpty: true });
    });

    container.querySelector("#btn-cargo-apply")?.addEventListener("click", () => {
      if (!currentPlan.hasChanges) return;
      const deltas = currentPlan.deltas;
      ctx.onSetCargoDraft?.(null);
      ctx.onTransferCargo?.({
        fleet_id: fleet.id,
        planet_id: orbitCargoPlanet.id,
        ironium: deltas.ironium,
        boranium: deltas.boranium,
        germanium: deltas.germanium,
        colonists: noColCargo ? 0 : deltas.colonists,
      });
    });

    container.querySelector("#btn-cargo-unload-all")?.addEventListener("click", () => {
      ctx.onSetCargoDraft?.(null);
      ctx.onTransferCargo?.({
        fleet_id: fleet.id,
        planet_id: orbitCargoPlanet.id,
        ironium: -(fleet.cargo_minerals?.ironium || 0),
        boranium: -(fleet.cargo_minerals?.boranium || 0),
        germanium: -(fleet.cargo_minerals?.germanium || 0),
        colonists: noColCargo ? 0 : -(fleet.cargo_colonists || 0),
      });
    });
  }

  if (colocatedSalvage) {
    const m = colocatedSalvage.minerals || {};
    const sendSalvageLoad = (i, b, g) =>
      ctx.onTransferSalvage?.({
        fleet_id: fleet.id,
        salvage_id: colocatedSalvage.id,
        ironium: i,
        boranium: b,
        germanium: g,
      });
    container.querySelector("#btn-salvage-load-all")?.addEventListener("click", () => {
      let rem = freeHoldKt;
      const takeI = Math.min(m.ironium || 0, rem);
      rem -= takeI;
      const takeB = Math.min(m.boranium || 0, rem);
      rem -= takeB;
      const takeG = Math.min(m.germanium || 0, rem);
      if (takeI + takeB + takeG > 0) sendSalvageLoad(takeI, takeB, takeG);
    });
    container.querySelector("#btn-salvage-load-i")?.addEventListener("click", () => {
      const take = Math.min(m.ironium || 0, freeHoldKt);
      if (take > 0) sendSalvageLoad(take, 0, 0);
    });
    container.querySelector("#btn-salvage-load-b")?.addEventListener("click", () => {
      const take = Math.min(m.boranium || 0, freeHoldKt);
      if (take > 0) sendSalvageLoad(0, take, 0);
    });
    container.querySelector("#btn-salvage-load-g")?.addEventListener("click", () => {
      const take = Math.min(m.germanium || 0, freeHoldKt);
      if (take > 0) sendSalvageLoad(0, 0, take);
    });
  }

  const commitWps = (next) =>
    ctx.updateOrders((orders) => {
      orders.fleet_waypoints = { ...(orders.fleet_waypoints || {}), [String(fleet.id)]: next };
    });

  container.querySelector("#btn-fleet-hold-toggle")?.addEventListener("click", () => {
    commitWps(toggleFleetHoldWaypoints(gameState, fleet));
  });

  container.querySelector("#btn-fleet-patrol-here")?.addEventListener("click", () => {
    const orbitPlanet =
      view.planet_reports.find((p) => Math.hypot(p.x - fleet.x, p.y - fleet.y) < 1.5) || null;
    const patWarp = Math.max(1, Math.min(10, maxWarp || 6));
    const patrolWp = {
      x: orbitPlanet ? orbitPlanet.x : fleet.x,
      y: orbitPlanet ? orbitPlanet.y : fleet.y,
      planet_id: orbitPlanet ? orbitPlanet.id : null,
      target_fleet_id: null,
      warp: patWarp,
      task: { Patrol: { radius: 100, warp: patWarp } },
    };
    const nextWps =
      wps.length === 0
        ? [patrolWp]
        : wps.length === 1 && Math.hypot(wps[0].x - fleet.x, wps[0].y - fleet.y) < 1.0
          ? [patrolWp]
          : [...wps, patrolWp];
    commitWps(nextWps);
  });
  container.querySelector("#btn-fleet-plot")?.addEventListener("click", () => {
    ctx.onTogglePlotMode(!ctx.plotMode, fleet.id);
  });
  container.querySelector("#btn-fleet-clear-wps")?.addEventListener("click", () => commitWps([]));

  container.querySelector("#fleet-repeat-orders")?.addEventListener("change", (ev) => {
    ctx.updateOrders((orders) => {
      orders.fleet_repeat_orders = {
        ...(orders.fleet_repeat_orders || {}),
        [String(fleet.id)]: Boolean(ev.target.checked),
      };
    });
  });

  container.querySelectorAll("[data-wp-warp]").forEach((sel) =>
    sel.addEventListener("change", () => {
      const idx = Number(sel.dataset.wpWarp);
      const copy = wps.map((w, i) => (i === idx ? { ...w, warp: Number(sel.value) } : w));
      commitWps(copy);
    })
  );
  container.querySelectorAll("[data-wp-task]").forEach((sel) =>
    sel.addEventListener("change", () => {
      if (sel.value === "__STRUCTURED__") return;
      const idx = Number(sel.dataset.wpTask);
      if (sel.value === "Stargate") {
        let ox = fleet.x;
        let oy = fleet.y;
        for (let i = 0; i < idx; i++) {
          const prevLeg = routeSim.legs[i];
          if (prevLeg?.gate?.ok && !prevLeg.gate.vanishes && prevLeg.gate.destPlanet) {
            ox = prevLeg.gate.destPlanet.x;
            oy = prevLeg.gate.destPlanet.y;
          } else if (wps[i]) {
            ox = wps[i].x;
            oy = wps[i].y;
          }
        }
        const originPlanet =
          findStargatePlanetAt(gameState, ox, oy) ||
          (view.owned_planets || []).find((p) => Math.hypot(p.x - ox, p.y - oy) < 0.75) ||
          null;
        const allGated = listStargatePlanets(gameState);
        const gatedSet = new Set(allGated.map((g) => g.id));
        const planetHasGate = (p) => Boolean(p && gatedSet.has(p.id));
        const gatedPlanets = allGated;
        const curWp = wps[idx];
        const wpPlanet =
          (curWp?.planet_id != null
            ? allGated.find((p) => p.id === curWp.planet_id) ||
              (view.owned_planets || []).find((p) => p.id === curWp.planet_id)
            : null) ||
          (curWp
            ? allGated.find((p) => Math.hypot(p.x - curWp.x, p.y - curWp.y) < 0.75) ||
              (view.owned_planets || []).find((p) => Math.hypot(p.x - curWp.x, p.y - curWp.y) < 0.75)
            : null);
        const legDist = curWp ? Math.hypot(curWp.x - ox, curWp.y - oy) : 0;

        // If flying from an un-gated origin into a gated hub, keep leg #idx as flight to hub & insert the Stargate leg next.
        if (curWp && legDist >= 0.5 && !planetHasGate(originPlanet) && planetHasGate(wpPlanet)) {
          const dest = gatedPlanets.find((p) => p.id !== wpPlanet.id) || wpPlanet;
          const copy = [];
          for (let i = 0; i < wps.length; i++) {
            if (i === idx) {
              copy.push({ ...curWp, task: "None" });
              copy.push({
                x: dest.x,
                y: dest.y,
                planet_id: dest.id,
                target_fleet_id: null,
                warp: curWp.warp,
                task: { Stargate: { dest_planet_id: dest.id } },
              });
            } else {
              copy.push(wps[i]);
            }
          }
          commitWps(copy);
          return;
        }

        const dest =
          (curWp?.planet_id != null &&
            curWp.planet_id !== originPlanet?.id &&
            gatedPlanets.find((p) => p.id === curWp.planet_id)) ||
          gatedPlanets.find((p) => p.id !== originPlanet?.id) ||
          wpPlanet ||
          originPlanet ||
          view.owned_planets[0];
        const destId = dest?.id ?? 0;
        const copy = wps.map((w, i) =>
          i === idx
            ? {
                ...w,
                planet_id: dest ? dest.id : w.planet_id,
                x: dest ? dest.x : w.x,
                y: dest ? dest.y : w.y,
                target_fleet_id: null,
                task: { Stargate: { dest_planet_id: destId } },
              }
            : w
        );
        commitWps(copy);
        return;
      }
      const nextTask = defaultTaskFor(sel.value, maxWarp);
      const copy = wps.map((w, i) => (i === idx ? { ...w, task: nextTask } : w));
      commitWps(copy);
    })
  );
  container.querySelectorAll("[data-wp-gate-dest]").forEach((sel) =>
    sel.addEventListener("change", () => {
      const idx = Number(sel.dataset.wpGateDest);
      const destId = Number(sel.value || 0);
      const gp =
        listStargatePlanets(gameState).find((p) => p.id === destId) ||
        (view.owned_planets || []).find((p) => p.id === destId);
      const copy = wps.map((w, i) =>
        i === idx
          ? {
              ...w,
              planet_id: destId || w.planet_id,
              x: gp ? gp.x : w.x,
              y: gp ? gp.y : w.y,
              task: { Stargate: { dest_planet_id: destId } },
            }
          : w
      );
      commitWps(copy);
    })
  );
  container.querySelectorAll("[data-wp-lay-pct]").forEach((inp) =>
    inp.addEventListener("change", () => {
      const idx = Number(inp.dataset.wpLayPct);
      const pct = Math.max(1, Math.min(100, Math.round(Number(inp.value || 100))));
      const copy = wps.map((w, i) => (i === idx ? { ...w, task: { LayMines: { pct } } } : w));
      commitWps(copy);
    })
  );
  const commitPatrol = (idx) => {
    const rad = Math.max(50, Math.min(500, Math.round(Number(container.querySelector(`[data-wp-patrol-rad="${idx}"]`)?.value || 100))));
    const pw = Math.max(1, Math.min(10, Math.round(Number(container.querySelector(`[data-wp-patrol-warp="${idx}"]`)?.value || maxWarp || 6))));
    const copy = wps.map((w, i) => (i === idx ? { ...w, task: { Patrol: { radius: rad, warp: pw } } } : w));
    commitWps(copy);
  };
  container.querySelectorAll("[data-wp-patrol-rad]").forEach((inp) =>
    inp.addEventListener("change", () => commitPatrol(Number(inp.dataset.wpPatrolRad)))
  );
  container.querySelectorAll("[data-wp-patrol-warp]").forEach((inp) =>
    inp.addEventListener("change", () => commitPatrol(Number(inp.dataset.wpPatrolWarp)))
  );
  const commitTransport = (idx, chKey) => {
    const modeSel = container.querySelector(`[data-wp-tr-mode="${idx}:${chKey}"]`);
    const amtInp = container.querySelector(`[data-wp-tr-amt="${idx}:${chKey}"]`);
    const mode = modeSel?.value || "NoAction";
    const amt = amtInp ? Number(amtInp.value || 0) : 0;
    const copy = wps.map((w, i) => {
      if (i !== idx) return w;
      const tr = { ...(w.task?.Transport || {}) };
      tr[chKey] = encodeCargoAction(mode, amt);
      return { ...w, task: { Transport: tr } };
    });
    commitWps(copy);
  };
  container.querySelectorAll("[data-wp-tr-preset]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const [idxStr, presetKey] = btn.dataset.wpTrPreset.split(":");
      const idx = Number(idxStr);
      const preset = TRANSPORT_PRESETS[presetKey];
      if (!preset) return;
      const copy = wps.map((w, i) => (i === idx ? { ...w, task: { Transport: { ...preset } } } : w));
      commitWps(copy);
    })
  );
  container.querySelectorAll("[data-wp-tr-mode]").forEach((sel) =>
    sel.addEventListener("change", () => {
      const [idxStr, chKey] = sel.dataset.wpTrMode.split(":");
      commitTransport(Number(idxStr), chKey);
    })
  );
  container.querySelectorAll("[data-wp-tr-amt]").forEach((inp) => {
    inp.addEventListener("input", () => {
      const [idxStr, chKey] = inp.dataset.wpTrAmt.split(":");
      const slider = container.querySelector(`[data-wp-tr-slider="${idxStr}:${chKey}"]`);
      if (slider && inp.value !== "") {
        const val = Math.max(0, Math.round(Number(inp.value) || 0));
        if (val > Number(slider.max || 0)) slider.max = String(val);
        slider.value = String(val);
      }
    });
    inp.addEventListener("change", () => {
      const [idxStr, chKey] = inp.dataset.wpTrAmt.split(":");
      commitTransport(Number(idxStr), chKey);
    });
  });
  container.querySelectorAll("[data-wp-tr-slider]").forEach((slider) => {
    slider.addEventListener("input", () => {
      const [idxStr, chKey] = slider.dataset.wpTrSlider.split(":");
      const amtInp = container.querySelector(`[data-wp-tr-amt="${idxStr}:${chKey}"]`);
      if (amtInp) amtInp.value = slider.value;
    });
    slider.addEventListener("change", () => {
      const [idxStr, chKey] = slider.dataset.wpTrSlider.split(":");
      const amtInp = container.querySelector(`[data-wp-tr-amt="${idxStr}:${chKey}"]`);
      if (amtInp) amtInp.value = slider.value;
      commitTransport(Number(idxStr), chKey);
    });
  });
  container.querySelectorAll("[data-wp-up]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const idx = Number(btn.dataset.wpUp);
      commitWps(moveWaypoint(wps, idx, idx - 1));
    })
  );
  container.querySelectorAll("[data-wp-dn]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const idx = Number(btn.dataset.wpDn);
      commitWps(moveWaypoint(wps, idx, idx + 1));
    })
  );
  container.querySelectorAll("[data-wp-del]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const idx = Number(btn.dataset.wpDel);
      commitWps(wps.filter((_, i) => i !== idx));
    })
  );

  const commitBp = () => {
    const nextBp = {
      primary: container.querySelector("#bp-primary").value,
      secondary: container.querySelector("#bp-secondary").value,
      tactic: container.querySelector("#bp-tactic").value,
      disengage_round: Math.max(
        1,
        Math.min(16, Number(container.querySelector("#bp-disengage").value || 4))
      ),
      allow_mine_sweep: Boolean(container.querySelector("#bp-mine-sweep")?.checked),
    };
    ctx.updateOrders((orders) => {
      orders.fleet_battle_plans = {
        ...(orders.fleet_battle_plans || {}),
        [String(fleet.id)]: nextBp,
      };
    });
  };
  ["#bp-primary", "#bp-secondary", "#bp-tactic", "#bp-disengage", "#bp-mine-sweep"].forEach((id) =>
    container.querySelector(id)?.addEventListener("change", commitBp)
  );
}

function wireFleetQuickPick(container, ctx) {
  container.querySelectorAll("[data-pick-fleet]").forEach((btn) =>
    btn.addEventListener("click", () => ctx.onSelectFleet(Number(btn.dataset.pickFleet)))
  );
  container.querySelector("#fleet-quick-search")?.addEventListener("input", (e) => {
    ctx.onSetFleetSearch?.(e.target.value);
  });
  container.querySelectorAll("[data-fleet-filter]").forEach((btn) =>
    btn.addEventListener("click", () => ctx.onSetFleetFilter?.(btn.dataset.fleetFilter))
  );
  container.querySelector("#btn-next-idle-fleet")?.addEventListener("click", () => {
    ctx.onCycleIdleFleet?.();
  });
}

function encodeNextResearch(nr) {
  if (!nr || nr === "LowestField") return "LowestField";
  if (nr === "SameField") return "SameField";
  if (typeof nr === "object" && nr.Field) return `Field:${nr.Field}`;
  return "LowestField";
}

function decodeNextResearch(val) {
  if (val === "SameField" || val === "LowestField") return val;
  if (val.startsWith("Field:")) return { Field: val.slice(6) };
  return "LowestField";
}

function renderTechAndLogTab(container, ctx) {
  const { gameState, catalog } = ctx;
  const emp = gameState.view.empire;
  const fields = catalog?.tech_fields || [
    "Energy",
    "Weapons",
    "Propulsion",
    "Construction",
    "Electronics",
    "Biotechnology",
  ];
  const fieldKey = (f) => f.toLowerCase();
  const activeField = gameState.staged_orders?.research_field || emp.research_field;
  const activePct = gameState.staged_orders?.research_pct ?? emp.research_pct;
  const nextRes = effectiveNextResearch(gameState);
  const nextResVal = encodeNextResearch(nextRes);
  const progMap = emp.research_progress || {};
  const hasProgMap = Object.keys(progMap).length > 0;
  const rpProgress =
    progMap[activeField] ?? (!hasProgMap && activeField === emp.research_field ? emp.research_invested ?? 0 : 0);
  const nextCost = gameState.tech_costs?.[activeField] || 1;
  const invPct = Math.min(100, Math.round((rpProgress / Math.max(1, nextCost)) * 100));
  const estRpYr = estimatedResearchRpYr(gameState);

  const fieldRows = fields
    .map((f) => {
      const lvl = emp.tech[fieldKey(f)] ?? 0;
      const cost = gameState.tech_costs?.[f] ?? 0;
      const prog = progMap[f] ?? (f === emp.research_field && !hasProgMap ? emp.research_invested ?? 0 : 0);
      const pct = cost > 0 ? Math.min(100, Math.round((prog / cost) * 100)) : 0;
      const isFocus = f === activeField;
      return `<div class="mineral-row tech-row">
        <span class="${isFocus ? "accent" : ""}" style="white-space:nowrap;">${f}${isFocus ? " ★" : ""}</span>
        <div class="bar-track" title="Level ${lvl} — ${prog}/${cost} RP">${`<div class="bar-fill" style="width:${pct}%;background:${isFocus ? "var(--accent)" : "var(--muted)"};"></div>`}</div>
        <span class="mono" style="text-align:right;font-size:calc(12.5px * var(--fs-scale));white-space:nowrap;">L${lvl} <span class="muted">${prog}/${cost}</span></span>
      </div>`;
    })
    .join("");

  const replays = gameState.view.recent_replays || [];
  const curYear = gameState.view.year;
  const rawHistory = gameState.view.log_history?.length
    ? gameState.view.log_history
    : (gameState.view.turn_log || []);

  // Group entries newest-year-first while preserving chronological order within each year.
  const byYear = new Map();
  for (const entry of rawHistory) {
    if (!byYear.has(entry.year)) byYear.set(entry.year, []);
    byYear.get(entry.year).push(entry);
  }
  const yearsDesc = [...byYear.keys()].sort((a, b) => b - a);
  let globalIdx = 0;
  const navTargets = [];
  const logsHtml = yearsDesc.length
    ? yearsDesc
        .flatMap((yr, yrIdx) => {
          const rows = byYear.get(yr).map((entry) => {
            const isCurrent = yr === curYear;
            const isBattle =
              isCurrent &&
              entry.category === "Battle" &&
              entry.replay_index != null &&
              entry.replay_index < replays.length;
            const isWin = !isBattle && isInvasionSuccessLog(entry);
            const isWarn = !isBattle && !isWin && isOrderWarningLog(entry);
            const rIdx = isBattle ? entry.replay_index : 0;
            const target = resolveLogEntryTarget(gameState, entry);
            const effectiveTarget = isBattle
              ? resolveBattleLocationTarget(gameState, replays[rIdx], target)
              : target;
            const navIdx = effectiveTarget ? navTargets.push(effectiveTarget) - 1 : -1;
            const isClickable = !isBattle && navIdx >= 0;
            const yearPrefix = isCurrent
              ? ""
              : `<span class="mono muted" style="margin-right:4px;">[${yr}]</span>`;
            const fadeStyle = isCurrent ? "" : ' style="opacity:0.88;"';
            const cls = `${isBattle ? "battle" : isWin ? "ok" : isWarn ? "warn" : ""}${isClickable ? " clickable" : ""}`.trim();
            const navAttrs =
              navIdx >= 0
                ? ` data-log-nav-idx="${navIdx}"${isClickable ? ` tabindex="0" role="button" title="${escHtml(`Jump to ${effectiveTarget.label}`)}"` : ""}`
                : "";
            const tail = isBattle
              ? `<div class="log-entry-actions"><button type="button" class="btn btn-sm btn-primary" data-battle-vcr="${rIdx}">Open VCR</button>${navIdx >= 0 ? `<button type="button" class="btn btn-sm" data-battle-loc="${navIdx}" title="${escHtml(`Jump to ${effectiveTarget.label}`)}">Go to Location (${escHtml(effectiveTarget.label)})</button>` : ""}</div>`
              : isClickable
                ? ` <span class="log-jump-hint accent">→ ${escHtml(effectiveTarget.label)}</span>`
                : "";
            return `<div class="log-entry${cls ? ` ${cls}` : ""}"${fadeStyle} data-log-idx="${globalIdx++}" data-replay-idx="${rIdx}"${navAttrs}>${yearPrefix}${escHtml(entry.message)}${tail}</div>`;
          });
          if (yrIdx === 1) {
            rows.unshift(
              `<div class="log-year-separator" role="separator" aria-label="Earlier years"><span>Earlier Years</span></div>`
            );
          }
          return rows;
        })
        .join("")
    : `<div class="muted">No events logged yet.</div>`;

  container.innerHTML = `
    <div class="panel-box">
      <div class="row-between" style="margin-bottom:6px;">
        <h3>6-Field Tech Research</h3>
        <button id="btn-open-tech-tree-tab" class="btn btn-sm btn-primary">Tech Tree (T)</button>
      </div>
      <div class="row-actions" style="margin-bottom:6px;">
        <select id="tech-tab-field" style="flex:1;">
          ${fields.map((f) => `<option value="${f}" ${f === activeField ? "selected" : ""}>${f}</option>`).join("")}
        </select>
        <input id="tech-tab-pct" type="number" min="0" max="100" step="5" value="${activePct}" style="width:62px;" title="% of colony resources allocated to Research" />
        <span class="muted" title="Colony tax % plus leftover unspent resources">%</span>
      </div>
      <div class="row-actions" style="margin-bottom:6px;">
        <span class="muted" style="font-size:calc(12.5px * var(--fs-scale));">After level:</span>
        <select id="tech-next-policy" style="flex:1;">
          <option value="SameField" ${nextResVal === "SameField" ? "selected" : ""}>Stay on Same Field</option>
          <option value="LowestField" ${nextResVal === "LowestField" ? "selected" : ""}>Lowest Tech Field</option>
          ${fields.map((f) => `<option value="Field:${f}" ${nextResVal === `Field:${f}` ? "selected" : ""}>Switch to ${f}</option>`).join("")}
        </select>
      </div>
      <div class="muted" style="margin-bottom:8px;font-size:calc(12.5px * var(--fs-scale));">
        ${activeField}: <span class="mono accent">${rpProgress}/${nextCost} RP</span> (${invPct}%) • Est <span class="mono">+${estRpYr} RP/yr</span> (+ unspent colony spillover)
      </div>
      ${fieldRows}
    </div>

    <div class="panel-box turn-log-panel second-col">
      <div class="row-between" style="margin-bottom:6px;">
        <h3>Turn Log (Year ${curYear})</h3>
        ${replays.length ? `<button id="btn-open-vcr-log" class="btn btn-sm btn-primary">Watch ${replays.length} Battle(s)</button>` : ""}
      </div>
      <div class="log-list">${logsHtml}</div>
    </div>
  `;

  container.querySelector("#btn-open-tech-tree-tab")?.addEventListener("click", () => {
    ctx.onOpenTechTree?.();
  });
  container.querySelector("#tech-tab-field")?.addEventListener("change", (e) => {
    ctx.updateOrders((orders) => {
      orders.research_field = e.target.value;
    });
  });
  container.querySelector("#tech-tab-pct")?.addEventListener("change", (e) => {
    const val = Math.max(0, Math.min(100, Number(e.target.value || 0)));
    ctx.updateOrders((orders) => {
      orders.research_pct = val;
    });
  });
  container.querySelector("#tech-next-policy")?.addEventListener("change", (e) => {
    ctx.updateOrders((orders) => {
      orders.next_research = decodeNextResearch(e.target.value);
    });
  });
  container.querySelector("#btn-open-vcr-log")?.addEventListener("click", () => ctx.onOpenVcr(0));
  container.querySelectorAll("[data-battle-vcr]").forEach((btn) =>
    btn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      const row = btn.closest(".log-entry.battle");
      const navIdx = Number(row?.dataset?.logNavIdx);
      const target = Number.isInteger(navIdx) && navIdx >= 0 ? navTargets[navIdx] : null;
      ctx.onOpenVcr(Number(btn.dataset.battleVcr || 0), target);
    })
  );
  container.querySelectorAll("[data-battle-loc]").forEach((btn) =>
    btn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      const target = navTargets[Number(btn.dataset.battleLoc)];
      if (target) ctx.onJumpLogTarget?.(target);
    })
  );
  container.querySelectorAll(".log-entry.battle").forEach((el) =>
    el.addEventListener("click", () => {
      const navIdx = Number(el.dataset.logNavIdx);
      const target = Number.isInteger(navIdx) && navIdx >= 0 ? navTargets[navIdx] : null;
      ctx.onOpenVcr(Number(el.dataset.replayIdx || 0), target);
    })
  );
  container.querySelectorAll(".log-entry.clickable[data-log-nav-idx]").forEach((el) => {
    const activate = () => {
      const target = navTargets[Number(el.dataset.logNavIdx)];
      if (target) ctx.onJumpLogTarget?.(target);
    };
    el.addEventListener("click", activate);
    el.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" || ev.key === " ") {
        ev.preventDefault();
        activate();
      }
    });
  });
}

function applySpectatorReadOnlyGuard(container) {
  const banner = document.createElement("div");
  banner.className = "panel-box small-note";
  banner.style.padding = "6px 10px";
  banner.style.borderColor = "rgba(167, 139, 250, 0.45)";
  banner.innerHTML = `<span class="badge badge-spectate">SPECTATING</span> <span class="muted">Read-only Empire POV — order controls disabled.</span>`;
  container.prepend(banner);

  const allowSel = new Set([
    "planet-quick-search",
    "fleet-quick-search",
  ]);
  const allowBtnIds = new Set([
    "btn-next-idle-planet",
    "btn-next-idle-fleet",
    "btn-open-tech-tree",
    "btn-open-vcr-from-log",
    "btn-fleet-center-map",
    "btn-planet-center-map",
  ]);
  const allowBtnAttrs = [
    "data-pick-planet",
    "data-planet-filter",
    "data-pick-fleet",
    "data-fleet-filter",
    "data-pick-orbit-fleet",
    "data-log-filter",
    "data-open-vcr",
    "data-battle-loc",
    "data-log-nav-idx",
    "data-select-scanned-fleet",
    "data-open-designer",
    "data-focus-coords",
  ];
  container.querySelectorAll("input, select, textarea").forEach((el) => {
    if (allowSel.has(el.id)) return;
    el.disabled = true;
  });
  container.querySelectorAll("button").forEach((btn) => {
    if (allowBtnIds.has(btn.id)) return;
    if (allowBtnAttrs.some((a) => btn.hasAttribute(a))) return;
    btn.disabled = true;
    btn.title = "Disabled in Spectator Mode";
  });
}

function spectatorEmpireLabel(gs, eid) {
  const sum = (gs.spectator_empires || []).find((e) => e.id === eid);
  if (sum) return `${sum.name} (${sum.prt_label})`;
  const emp = gs.omniscient?.empires?.[String(eid)] || gs.omniscient?.empires?.[eid];
  return emp ? emp.name || `Empire #${eid}` : `Empire #${eid}`;
}

function formatQueueKindShort(kind) {
  if (typeof kind === "string") return kind;
  if (kind && typeof kind === "object") {
    if ("Ship" in kind) return `Ship Design #${kind.Ship}`;
    if ("Starbase" in kind) return `Starbase #${kind.Starbase}`;
    return Object.keys(kind)[0] || "Item";
  }
  return "Item";
}

function renderSpectatorEmpChipBar(gs, focusEid, includeAll = false) {
  const emps = gs.spectator_empires || [];
  const allBtn = includeAll
    ? `<button type="button" class="quick-chip ${focusEid === "all" ? "active" : ""}" data-spec-focus-emp="all">All</button>`
    : "";
  const chips = emps
    .map((e) => {
      const col = empireColor(e.id);
      const act = focusEid === e.id ? "active" : "";
      return `<button type="button" class="quick-chip ${act}" data-spec-focus-emp="${e.id}" title="${escHtml(e.name)} (${escHtml(e.prt_label)})">
        <span class="victory-emp-dot" style="background:${col};display:inline-block;margin-right:4px;"></span>${escHtml(e.name)}
      </button>`;
    })
    .join("");
  return `<div class="quick-list">${allBtn}${chips}</div>`;
}

const spectatorListTest = (empFilter, query) => {
  const q = String(query || "").trim().toLowerCase();
  return (it) => (empFilter === "all" || it.owner === Number(empFilter)) && it.name.toLowerCase().includes(q);
};

const shipCount = (fleet) => Object.values(fleet.ships || {}).reduce((sum, n) => sum + Number(n || 0), 0);

/** Every empire's colonies as a spectator lists them, largest first. */
export function spectatorColonies(gs, empFilter = "all", query = "") {
  return (gs.omniscient?.planets || [])
    .filter((p) => p.owner != null)
    .filter(spectatorListTest(empFilter, query))
    .sort((a, b) => (b.population || 0) - (a.population || 0) || a.id - b.id);
}

/** Every empire's fleets as a spectator lists them, most ships first. */
export function spectatorFleets(gs, empFilter = "all", query = "") {
  return (gs.omniscient?.fleets || [])
    .filter(spectatorListTest(empFilter, query))
    .sort((a, b) => shipCount(b) - shipCount(a) || a.id - b.id);
}

function renderOmniscientPlanetTab(container, ctx, selection) {
  const { gameState } = ctx;
  const omni = gameState.omniscient || {};
  const allPlanets = omni.planets || [];
  const colonized = allPlanets.filter((p) => p.owner != null);
  const empFilter = ctx.spectatorListFilter ?? "all";
  const filtered = spectatorColonies(gameState, empFilter, ctx.planetSearchQuery);

  const planetChips = filtered
    .map((p) => {
      const act = selection.type === "planet" && selection.id === p.id ? "active" : "";
      const col = empireColor(p.owner);
      return `<button type="button" class="quick-chip ${act}" data-pick-planet="${p.id}">
        <span class="victory-emp-dot" style="background:${col};display:inline-block;margin-right:4px;"></span>${escHtml(p.name)}
      </button>`;
    })
    .join("");

  let html = ctx.hidePicker ? "" : `
    <div class="panel-box">
      <div class="row-between" style="gap:6px;flex-wrap:wrap;margin-bottom:6px;">
        <span class="lbl">Colonies (${filtered.length}/${colonized.length})</span>
        <span class="badge badge-spectate">OMNISCIENT</span>
      </div>
      ${renderSpectatorEmpChipBar(gameState, empFilter, true)}
      <input id="planet-quick-search" type="search" class="input-sm" value="${escHtml(ctx.planetSearchQuery || "")}" placeholder="Filter colonies..." style="width:100%;margin:6px 0;" aria-label="Filter colonies" />
      <div class="quick-list selector-chip-scroll">${planetChips || `<span class="muted">No matching colonies</span>`}</div>
    </div>
  `;

  const pid = selection.type === "planet" ? selection.id : filtered[0]?.id ?? allPlanets[0]?.id;
  const planet = allPlanets.find((p) => p.id === pid);
  const report = (gameState.view.planet_reports || []).find((r) => r.id === pid);

  if (!planet) {
    container.innerHTML = html + `<div class="panel-box muted">Select a star on the starmap to inspect it.</div>`;
    wireOmniscientPlanetEvents(container, ctx);
    return;
  }

  const ownerCol = planet.owner != null ? empireColor(planet.owner) : "#94a3b8";
  const ownerName =
    planet.owner != null ? spectatorEmpireLabel(gameState, planet.owner) : "Unowned";
  const ownerEmp =
    planet.owner != null
      ? omni.empires?.[String(planet.owner)] || omni.empires?.[planet.owner]
      : null;
  const sbDesign =
    planet.starbase != null && ownerEmp
      ? (ownerEmp.designs || []).find((d) => d.id === planet.starbase)
      : null;
  const maxPop = report?.max_pop ?? null;
  const habNow = report?.hab_now ?? null;
  const habAfter = report?.hab_after_terraform ?? null;
  const surf = planet.surface || {};
  const conc = planet.concentrations || {};
  const env = planet.env || {};
  const orbiting = (omni.fleets || []).filter(
    (f) => Math.hypot(f.x - planet.x, f.y - planet.y) < 0.75
  );
  const queueRows = (planet.queue || []).length
    ? planet.queue
        .map((q) => {
          const kindLabel =
            q.kind?.Ship != null && ownerEmp
              ? `Ship: ${(ownerEmp.designs || []).find((d) => d.id === q.kind.Ship)?.name || `#${q.kind.Ship}`}`
              : q.kind?.Starbase != null && ownerEmp
                ? `Starbase: ${(ownerEmp.designs || []).find((d) => d.id === q.kind.Starbase)?.name || `#${q.kind.Starbase}`}`
                : formatQueueKindShort(q.kind);
          return `<div class="row-between small-note" style="padding:3px 0;border-bottom:1px solid var(--border-subtle);">
            <span>${escHtml(kindLabel)}</span>
            <span class="mono">×${q.count}${q.auto ? " (auto)" : ""}</span>
          </div>`;
        })
        .join("")
    : `<div class="muted small-note">Queue empty</div>`;

  const orbitRows = orbiting.length
    ? orbiting
        .map((f) => {
          const fc = empireColor(f.owner);
          const ships = Object.values(f.ships || {}).reduce((a, b) => a + Number(b || 0), 0);
          return `<button type="button" class="quick-chip" data-pick-orbit-fleet="${f.id}">
            <span class="victory-emp-dot" style="background:${fc};display:inline-block;margin-right:4px;"></span>${escHtml(f.name)} (${ships})
          </button>`;
        })
        .join("")
    : `<span class="muted small-note">No fleets in orbit</span>`;

  const routeTarget =
    planet.route_target_planet_id != null
      ? allPlanets.find((x) => x.id === planet.route_target_planet_id)?.name ||
        `#${planet.route_target_planet_id}`
      : null;

  html += `
    <div class="panel-box">
      <div class="row-between" style="gap:8px;flex-wrap:wrap;">
        <h3 class="sheet-repeats" style="margin:0;">${escHtml(planet.name)}</h3>
        <span class="mono muted">(${Math.round(planet.x)}, ${Math.round(planet.y)})</span>
      </div>
      <div style="margin:6px 0 8px;">
        <span class="badge"><span class="victory-emp-dot" style="background:${ownerCol};display:inline-block;margin-right:4px;"></span>${escHtml(ownerName)}</span>
        ${planet.is_orbital_colony ? `<span class="badge badge-info" style="margin-left:4px;">AR Orbital</span>` : ""}
        ${sbDesign ? `<span class="badge badge-ok" style="margin-left:4px;">SB: ${escHtml(sbDesign.name)}</span>` : ""}
      </div>
      <div class="stat-grid">
        <div class="stat-cell"><div class="lbl">Population</div><div class="val mono">${formatCompactPop(planet.population || 0)}${maxPop ? ` <span class="muted small-note">/ ${formatCompactPop(maxPop)}</span>` : ""}</div></div>
        <div class="stat-cell"><div class="lbl">Habitability</div><div class="val mono">${habNow != null ? `${habNow}%` : "—"}${habAfter != null && habAfter > habNow ? ` <span class="muted small-note">(→${habAfter}%)</span>` : ""}</div></div>
        <div class="stat-cell"><div class="lbl">Mines / Fact</div><div class="val mono">${planet.mines || 0} / ${planet.factories || 0}</div></div>
        <div class="stat-cell"><div class="lbl">Defenses</div><div class="val mono">${planet.defenses || 0}</div></div>
      </div>
      <div class="mono small-note muted" style="margin-top:8px;">
        Env: G ${formatGravTick(env.grav)} • T ${formatTempTick(env.temp)} • R ${formatRadTick(env.rad)}
      </div>
      <div class="mono small-note" style="margin-top:4px;">
        Surface: I ${surf.ironium ?? 0} • B ${surf.boranium ?? 0} • G ${surf.germanium ?? 0} kT
      </div>
      <div class="mono small-note muted" style="margin-top:2px;">
        Conc: I ${conc.ironium ?? 0} • B ${conc.boranium ?? 0} • G ${conc.germanium ?? 0}
      </div>
      ${routeTarget ? `<div class="small-note muted" style="margin-top:4px;">Auto-route: → ${escHtml(routeTarget)}</div>` : ""}
    </div>
    ${
      planet.owner != null
        ? `<div class="panel-box"><h3 style="margin-bottom:6px;">Build Queue</h3>${queueRows}</div>`
        : ""
    }
    <div class="panel-box">
      <h3 style="margin-bottom:6px;">Orbiting Fleets (${orbiting.length})</h3>
      <div class="quick-list">${orbitRows}</div>
    </div>
  `;

  container.innerHTML = html;
  wireOmniscientPlanetEvents(container, ctx);
}

function wireOmniscientPlanetEvents(container, ctx) {
  container.querySelectorAll("[data-spec-focus-emp]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const val = btn.dataset.specFocusEmp;
      ctx.onSpectatorListFilter?.(val === "all" ? "all" : Number(val));
    })
  );
  container.querySelector("#planet-quick-search")?.addEventListener("input", (e) => {
    ctx.onSetPlanetSearch?.(e.target.value);
  });
  container.querySelectorAll("[data-pick-planet]").forEach((btn) =>
    btn.addEventListener("click", () => ctx.onSelectPlanet(Number(btn.dataset.pickPlanet)))
  );
  container.querySelectorAll("[data-pick-orbit-fleet]").forEach((btn) =>
    btn.addEventListener("click", () =>
      (ctx.onJumpToFleet || ctx.onSelectFleet)(Number(btn.dataset.pickOrbitFleet))
    )
  );
}

function renderOmniscientFleetTab(container, ctx, scannedFleet) {
  const { gameState, selection } = ctx;
  const omni = gameState.omniscient || {};
  const allFleets = omni.fleets || [];
  const empFilter = ctx.spectatorListFilter ?? "all";
  const filtered = spectatorFleets(gameState, empFilter, ctx.fleetSearchQuery);

  const fleetChips = filtered
    .slice(0, 60)
    .map((f) => {
      const activeId =
        scannedFleet?.id ?? (selection.type === "fleet" ? selection.id : null);
      const act = activeId === f.id ? "active" : "";
      const col = empireColor(f.owner);
      const cnt = shipCount(f);
      return `<button type="button" class="quick-chip ${act}" data-pick-fleet="${f.id}">
        <span class="victory-emp-dot" style="background:${col};display:inline-block;margin-right:4px;"></span>${escHtml(f.name)} (${cnt})
      </button>`;
    })
    .join("");

  let html = ctx.hidePicker ? "" : `
    <div class="panel-box">
      <div class="row-between" style="gap:6px;flex-wrap:wrap;margin-bottom:6px;">
        <span class="lbl">Fleets (${filtered.length}/${allFleets.length})</span>
        <span class="badge badge-spectate">OMNISCIENT</span>
      </div>
      ${renderSpectatorEmpChipBar(gameState, empFilter, true)}
      <input id="fleet-quick-search" type="search" class="input-sm" value="${escHtml(ctx.fleetSearchQuery || "")}" placeholder="Filter fleets..." style="width:100%;margin:6px 0;" aria-label="Filter fleets" />
      <div class="quick-list selector-chip-scroll">${fleetChips || `<span class="muted">No matching fleets</span>`}</div>
    </div>
  `;

  const fid = scannedFleet?.id ?? (selection.type === "fleet" ? selection.id : filtered[0]?.id);
  const fleet = allFleets.find((f) => f.id === fid);
  if (!fleet) {
    container.innerHTML = html + `<div class="panel-box muted">Select a fleet on the starmap to inspect it.</div>`;
    wireOmniscientFleetEvents(container, ctx);
    return;
  }

  const ownerCol = empireColor(fleet.owner);
  const ownerEmp =
    omni.empires?.[String(fleet.owner)] || omni.empires?.[fleet.owner];
  const dStats =
    omni.design_stats_by_empire?.[String(fleet.owner)] ||
    omni.design_stats_by_empire?.[fleet.owner] ||
    {};
  const shipEntries = Object.entries(fleet.ships || {}).filter(([, c]) => Number(c) > 0);
  const totalShips = shipEntries.reduce((s, [, c]) => s + Number(c), 0);
  let totalMass = 0;
  const shipRows = shipEntries
    .map(([did, cnt]) => {
      const d = (ownerEmp?.designs || []).find((x) => String(x.id) === String(did));
      const st = dStats[String(did)] || dStats[Number(did)];
      if (st?.mass) totalMass += st.mass * Number(cnt);
      return `<div class="row-between small-note" style="padding:3px 0;border-bottom:1px solid var(--border-subtle);">
        <span>${escHtml(d?.name || `Design #${did}`)}</span>
        <span class="mono">×${cnt}${st?.mass ? ` • ${formatCompactMass(st.mass * Number(cnt))}` : ""}</span>
      </div>`;
    })
    .join("");

  const cm = fleet.cargo_minerals || {};
  const wpRows = (fleet.waypoints || []).length
    ? fleet.waypoints
        .map((wp, i) => {
          const pName =
            wp.planet_id != null
              ? (omni.planets || []).find((p) => p.id === wp.planet_id)?.name || `Planet #${wp.planet_id}`
              : wp.target_fleet_id != null
                ? `Intercept Fleet #${wp.target_fleet_id}`
                : `(${Math.round(wp.x)}, ${Math.round(wp.y)})`;
          const task = typeof wp.task === "string" ? wp.task : Object.keys(wp.task || {})[0] || "None";
          return `<div class="row-between small-note mono" style="padding:2px 0;">
            <span>WP${i + 1}: ${escHtml(pName)}</span>
            <span class="muted">W${wp.warp}${task !== "None" ? ` • ${escHtml(task)}` : ""}</span>
          </div>`;
        })
        .join("")
    : `<div class="muted small-note">Orbiting / no waypoints</div>`;
  const bp = fleet.battle_plan || {};

  html += `
    <div class="panel-box">
      <div class="row-between" style="gap:8px;flex-wrap:wrap;">
        <h3 style="margin:0;">${escHtml(fleet.name)} <span class="muted mono">#${fleet.id}</span></h3>
        <span class="mono muted">(${Math.round(fleet.x)}, ${Math.round(fleet.y)})</span>
      </div>
      <div style="margin:6px 0 8px;">
        <span class="badge"><span class="victory-emp-dot" style="background:${ownerCol};display:inline-block;margin-right:4px;"></span>${escHtml(spectatorEmpireLabel(gameState, fleet.owner))}</span>
      </div>
      <div class="stat-grid">
        <div class="stat-cell"><div class="lbl">Ships</div><div class="val mono">${totalShips}</div></div>
        <div class="stat-cell"><div class="lbl">Mass</div><div class="val mono">${formatCompactMass(totalMass)}</div></div>
        <div class="stat-cell"><div class="lbl">Fuel</div><div class="val mono">${(fleet.fuel || 0).toLocaleString()} mg</div></div>
        <div class="stat-cell"><div class="lbl">Colonists</div><div class="val mono">${(fleet.cargo_colonists || 0).toLocaleString()}</div></div>
      </div>
      <div class="mono small-note muted" style="margin-top:6px;">
        Cargo: I ${cm.ironium ?? 0} • B ${cm.boranium ?? 0} • G ${cm.germanium ?? 0} kT
      </div>
      <div class="small-note muted" style="margin-top:3px;">
        Plan: ${escHtml(bp.primary || "ArmedShips")} / ${escHtml(bp.tactic || "MaximizeDamage")}${fleet.repeat_orders ? " • Repeat" : ""}
      </div>
    </div>
    <div class="panel-box">
      <h3 style="margin-bottom:6px;">Ship Composition</h3>
      ${shipRows || `<div class="muted small-note">No ships</div>`}
    </div>
    <div class="panel-box">
      <h3 style="margin-bottom:6px;">Waypoints</h3>
      ${wpRows}
    </div>
  `;

  container.innerHTML = html;
  wireOmniscientFleetEvents(container, ctx);
}

function wireOmniscientFleetEvents(container, ctx) {
  container.querySelectorAll("[data-spec-focus-emp]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const val = btn.dataset.specFocusEmp;
      ctx.onSpectatorListFilter?.(val === "all" ? "all" : Number(val));
    })
  );
  container.querySelector("#fleet-quick-search")?.addEventListener("input", (e) => {
    ctx.onSetFleetSearch?.(e.target.value);
  });
  container.querySelectorAll("[data-pick-fleet]").forEach((btn) =>
    btn.addEventListener("click", () => ctx.onSelectFleet(Number(btn.dataset.pickFleet)))
  );
}

function renderOmniscientTechAndLogTab(container, ctx) {
  const { gameState } = ctx;
  const omni = gameState.omniscient || {};
  const emps = gameState.spectator_empires || [];
  const focusEid =
    ctx.spectatorFocusEmpireId != null &&
    (omni.empires?.[String(ctx.spectatorFocusEmpireId)] ||
      omni.empires?.[ctx.spectatorFocusEmpireId])
      ? ctx.spectatorFocusEmpireId
      : emps[0]?.id ?? 1;
  const emp = omni.empires?.[String(focusEid)] || omni.empires?.[focusEid];
  const tCosts =
    omni.tech_costs_by_empire?.[String(focusEid)] ||
    omni.tech_costs_by_empire?.[focusEid] ||
    {};
  const logs =
    omni.turn_logs_by_empire?.[String(focusEid)] ||
    omni.turn_logs_by_empire?.[focusEid] ||
    [];
  const fields = ["Energy", "Weapons", "Propulsion", "Construction", "Electronics", "Biotechnology"];
  const techRows = emp
    ? fields
        .map((f) => {
          const lvl = emp.tech?.[f.toLowerCase()] ?? 0;
          const rp = emp.research_progress?.[f] ?? 0;
          const cost = tCosts[f] ?? 0;
          const isFocus = emp.research_field === f;
          return `<div class="row-between small-note mono" style="padding:3px 0;border-bottom:1px solid var(--border-subtle);">
            <span>${f}${isFocus ? ` <span class="badge badge-ok">Focus</span>` : ""}</span>
            <span>L${lvl} <span class="muted">(${cost === 0 ? "MAX" : `${rp}/${cost}`})</span></span>
          </div>`;
        })
        .join("")
    : "";

  const logRows = logs.length
    ? logs
        .map((entry) => {
          const isBattle = entry.replay_index != null;
          return `<div class="log-entry ${isBattle ? "battle" : ""}" ${isBattle ? `data-replay-idx="${entry.replay_index}"` : ""}>
            <div class="log-entry-msg">${escHtml(entry.message || "")}</div>
          </div>`;
        })
        .join("")
    : `<div class="muted small-note">No turn log events for Yr ${gameState.view.year}.</div>`;

  const battles = gameState.view.recent_replays || [];
  container.innerHTML = `
    <div class="panel-box">
      <div class="row-between" style="gap:6px;flex-wrap:wrap;margin-bottom:6px;">
        <span class="lbl">Inspect Empire</span>
        <span class="badge badge-spectate">OMNISCIENT</span>
      </div>
      ${renderSpectatorEmpChipBar(gameState, focusEid, false)}
    </div>
    <div class="panel-box">
      <div class="row-between" style="margin-bottom:6px;">
        <h3 style="margin:0;">Tech Levels (${escHtml(emp?.race?.prt || "")})</h3>
        <button id="btn-open-tech-tree" class="btn btn-sm" type="button">Full Tree</button>
      </div>
      ${emp ? `<div class="muted small-note" style="margin-bottom:6px;">Research Tax: <strong>${emp.research_pct ?? 0}%</strong></div>` : ""}
      ${techRows}
    </div>
    <div class="panel-box turn-log-panel second-col">
      <div class="row-between" style="margin-bottom:6px;">
        <h3 style="margin:0;">Turn Log — Yr ${gameState.view.year}</h3>
        ${battles.length > 0 ? `<button id="btn-open-vcr-from-log" class="btn btn-sm btn-primary" type="button">Battles (${battles.length})</button>` : ""}
      </div>
      <div class="log-list">${logRows}</div>
    </div>
  `;

  container.querySelectorAll("[data-spec-focus-emp]").forEach((btn) =>
    btn.addEventListener("click", () => {
      ctx.onSelectSpectatorFocusEmpire?.(Number(btn.dataset.specFocusEmp));
    })
  );
  container.querySelector("#btn-open-tech-tree")?.addEventListener("click", () => ctx.onOpenTechTree?.());
  container.querySelector("#btn-open-vcr-from-log")?.addEventListener("click", () => ctx.onOpenVcr?.(0));
  container.querySelectorAll(".log-entry.battle").forEach((el) =>
    el.addEventListener("click", () => ctx.onOpenVcr?.(Number(el.dataset.replayIdx || 0)))
  );
}
